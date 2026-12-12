//! Details and Overview share a bounded reader, independent of opening a diff.
use std::sync::{Arc, Mutex, MutexGuard};

use prmarmot_core::github::{rate_limit::rate_limited_wait_secs, GhError};
use prmarmot_core::reader::description::{self, Failure, Key, Loads, Pause, Shown, Step};

use super::markdown::{self, ReaderBlock};
use super::ReaderClient;

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct ReaderOverviewKey {
    pub account: String,
    pub host: String,
    pub repo: String,
    pub number: u64,
    pub updated_at: Option<String>,
}

impl From<ReaderOverviewKey> for Key {
    fn from(k: ReaderOverviewKey) -> Self {
        Self {
            account: k.account,
            host: k.host,
            repo: k.repo,
            number: k.number,
            updated_at: k.updated_at,
        }
    }
}

#[derive(Debug, PartialEq, Eq, uniffi::Enum)]
pub enum ReaderDescriptionStep {
    Nothing,
    Wait { generation: u64, after_ms: u64 },
    Fetch { key: ReaderOverviewKey },
}

impl From<Step> for ReaderDescriptionStep {
    fn from(step: Step) -> Self {
        match step {
            Step::Nothing => Self::Nothing,
            Step::Wait {
                generation,
                after_ms,
            } => Self::Wait {
                generation,
                after_ms,
            },
            Step::Fetch(k) => Self::Fetch {
                key: ReaderOverviewKey {
                    account: k.account,
                    host: k.host,
                    repo: k.repo,
                    number: k.number,
                    updated_at: k.updated_at,
                },
            },
        }
    }
}

#[derive(Debug, PartialEq, Eq, uniffi::Enum)]
pub enum ReaderDescriptionState {
    Idle,
    Loading,
    Loaded,
    Empty,
    Updating,
    Outdated,
    Failed,
    Paused,
}

#[derive(uniffi::Record)]
pub struct ReaderDescription {
    pub state: ReaderDescriptionState,
    pub line: Option<String>,
    pub retry: bool,
    pub pause_ms: Option<u64>,
    pub preview: Option<String>,
    pub preview_code: bool,
    pub preview_lines: u32,
    pub preview_blocks: Vec<ReaderBlock>,
    pub blocks: Vec<ReaderBlock>,
    pub truncated: bool,
}

#[derive(uniffi::Object)]
pub struct ReaderOverview {
    client: Arc<ReaderClient>,
    descriptions: Mutex<Loads>,
}

fn failure(error: GhError, pause: &mut Pause, now_ms: u64, now_epoch: u64) -> Failure {
    match error {
        GhError::RateLimited {
            reset_epoch,
            retry_after_secs,
        } => {
            pause.hit(
                now_ms,
                rate_limited_wait_secs(reset_epoch, retry_after_secs, now_epoch) * 1000,
            );
            Failure::RateLimited
        }
        e if e.is_query_timeout() => Failure::GaveUp,
        _ => Failure::Refused,
    }
}

impl ReaderOverview {
    fn loads(&self) -> MutexGuard<'_, Loads> {
        self.descriptions.lock().unwrap_or_else(|e| e.into_inner())
    }
}

#[uniffi::export]
impl ReaderOverview {
    #[uniffi::constructor]
    pub fn new(client: Arc<ReaderClient>) -> Arc<Self> {
        Arc::new(Self {
            client,
            descriptions: Mutex::default(),
        })
    }

    /// The front end supplies monotonic milliseconds. A wait is cancellable;
    /// a fetch must run to completion even if selection changes meanwhile.
    pub fn select_description(
        &self,
        key: Option<ReaderOverviewKey>,
        explicit: bool,
        now_ms: u64,
    ) -> ReaderDescriptionStep {
        self.loads()
            .select(key.map(Into::into), explicit, now_ms)
            .into()
    }

    pub fn description_due(&self, generation: u64, now_ms: u64) -> ReaderDescriptionStep {
        self.loads().due(generation, now_ms).into()
    }

    pub fn retry_description(&self, now_ms: u64) -> ReaderDescriptionStep {
        self.loads().retry(now_ms).into()
    }

    /// Even a failed transport must release the one in-flight slot. Do not
    /// expose the response or a transport error as description text.
    pub async fn fetch_description(
        &self,
        key: ReaderOverviewKey,
        now_ms: u64,
        now_epoch: u64,
    ) -> ReaderDescriptionStep {
        let key = Key::from(key);
        let repo = key.repo.clone();
        let number = key.number;
        let answer = self
            .client
            .run_raw(move |provider| {
                description::fetch(
                    &|q, vars| {
                        provider.reader_graphql(
                            q,
                            vars,
                            description::MAX_DESCRIPTION_RESPONSE_BYTES,
                        )
                    },
                    &repo,
                    number,
                )
            })
            .await;
        let mut loads = self.loads();
        let result = answer
            .map_err(|_| Failure::Refused)
            .and_then(|r| r.map_err(|e| failure(e, &mut loads.pause, now_ms, now_epoch)));
        loads.arrived(&key, result, now_ms).into()
    }

    pub fn description_snapshot(&self, key: ReaderOverviewKey, now_ms: u64) -> ReaderDescription {
        use ReaderDescriptionState as State;
        let (shown, pause_ms) = {
            let loads = self.loads();
            (
                loads.shown_for_at(&key.into(), now_ms),
                loads.pause.left(now_ms),
            )
        };
        let mut line = description::standing_line(&shown, "GitHub");
        let retry =
            pause_ms.is_none() && matches!(shown, Shown::Failed { .. } | Shown::Outdated { .. });
        let (state, content) = match shown {
            Shown::Idle => (State::Idle, None),
            Shown::Loading => (State::Loading, None),
            Shown::Failed { .. } => (State::Failed, None),
            Shown::Paused { .. } => (State::Paused, None),
            Shown::Updating { found, .. } => (State::Updating, Some(found)),
            Shown::Outdated { found, .. } => {
                if let Some(left) = pause_ms {
                    line = Some(description::paused_line("GitHub", left));
                }
                (State::Outdated, Some(found))
            }
            Shown::Ready(found) if found.body.trim().is_empty() => {
                line = Some(description::EMPTY.into());
                (State::Empty, None)
            }
            Shown::Ready(found) => (State::Loaded, Some(found)),
        };
        let source = content.as_ref().map_or(&[][..], |d| d.blocks());
        let preview = description::preview_text(source);
        let mut preview_blocks = vec![];
        if let Some(block) = description::preview(source) {
            markdown::blocks(std::slice::from_ref(block), &mut preview_blocks);
        }
        let mut blocks = vec![];
        markdown::blocks(source, &mut blocks);
        ReaderDescription {
            state,
            line,
            retry,
            pause_ms,
            preview_code: preview.as_ref().is_some_and(|p| p.code),
            preview: preview.map(|p| p.text),
            preview_lines: description::PREVIEW_LINES as u32,
            preview_blocks,
            blocks,
            truncated: content.is_some_and(|d| d.truncated),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reader::tests::{answer, client, Board, Script};
    use futures::executor::block_on;

    fn key(number: u64) -> ReaderOverviewKey {
        ReaderOverviewKey {
            account: "demo".into(),
            host: "github.com".into(),
            repo: "o/r".into(),
            number,
            updated_at: None,
        }
    }

    #[test]
    fn a_moved_selection_only_fetches_the_resting_description_once() {
        let script = Script::new(vec![answer(
            200,
            br#"{"data":{"repository":{"pullRequest":{"body":"First **line**.\n\nSecond."}}}}"#,
            false,
        )]);
        let reader = ReaderOverview::new(client(&script, &Arc::new(Board(Mutex::new(0)))));
        let ReaderDescriptionStep::Wait {
            generation,
            after_ms,
        } = reader.select_description(Some(key(1)), false, 0)
        else {
            panic!()
        };
        let fetch = reader.select_description(Some(key(2)), true, 1);
        assert_eq!(fetch, ReaderDescriptionStep::Fetch { key: key(2) });
        assert_eq!(
            reader.description_due(generation, after_ms),
            ReaderDescriptionStep::Nothing
        );
        block_on(reader.fetch_description(key(2), 500, 10));
        let read = reader.description_snapshot(key(2), 501);
        assert_eq!(read.state, ReaderDescriptionState::Loaded);
        assert_eq!(read.preview.as_deref(), Some("First line."));
        assert_eq!((read.preview_blocks.len(), read.blocks.len()), (1, 2));
        assert_eq!(
            reader.select_description(Some(key(2)), true, 600),
            ReaderDescriptionStep::Nothing
        );
        let seen = script.seen.lock().unwrap();
        assert_eq!(seen.len(), 1);
        assert_eq!(
            seen[0].max_bytes,
            description::MAX_DESCRIPTION_RESPONSE_BYTES as u64
        );
    }

    #[test]
    fn a_rate_limit_is_not_an_empty_description() {
        let script = Script::new(vec![answer(
            429,
            br#"{"message":"You have exceeded a secondary rate limit"}"#,
            false,
        )]);
        let reader = ReaderOverview::new(client(&script, &Arc::new(Board(Mutex::new(0)))));
        reader.select_description(Some(key(1)), true, 0);
        block_on(reader.fetch_description(key(1), 5, 10));
        let read = reader.description_snapshot(key(1), 5);
        assert_eq!(read.state, ReaderDescriptionState::Paused);
        assert!(!read.retry);
        assert!(
            reader
                .description_snapshot(key(1), 5 + read.pause_ms.unwrap())
                .retry
        );
    }
}
