//! One overview's conversation. Core owns the pages, cursors and load rule;
//! the front end owns disclosure and the place in the list.

use std::sync::MutexGuard;

use prmarmot_core::board::BoardConfig;
use prmarmot_core::github::query::Login;
use prmarmot_core::provider::GITHUB_NAME;
use prmarmot_core::reader::conversation::{self, Earlier, Entry, Kind, Loads, Shown, Step};
use prmarmot_core::reader::{comment, copy, description};

use super::super::markdown::rich::{rich_blocks, ReaderRichBlock};
use super::{failure, Failure, Key, ReaderOverview, ReaderOverviewKey};
use crate::types::Tone;

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ReaderConversationState {
    Idle,
    Loading,
    Loaded,
    Empty,
    Failed,
    Paused,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ReaderEarlierState {
    None,
    Offered,
    Loading,
    Failed,
    Paused,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ReaderConversationEntry {
    pub id: String,
    pub author: String,
    pub created_at_epoch: Option<i64>,
    pub edited: bool,
    pub decision: Option<String>,
    pub decision_tone: Option<Tone>,
    pub decision_spoken: Option<String>,
    /// Until revealed, draw and read out ONLY this line, never the blocks.
    pub folded_line: Option<String>,
    pub fold_words: Option<String>,
    pub blocks: Vec<ReaderRichBlock>,
    pub truncated: bool,
    pub permalink: Option<String>,
    /// A comment ID, not a thread ID. No extra request to discover it.
    pub first_inline: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ReaderConversation {
    pub state: ReaderConversationState,
    pub earlier: ReaderEarlierState,
    /// Under the heading, above any cards already read.
    pub line: Option<String>,
    pub retry: bool,
    pub pause_ms: Option<u64>,
    /// Under the cards, beside the link to the whole conversation.
    pub notice: Option<String>,
    /// A change here means the newest page could not join the old one.
    pub restarted: u64,
    pub entries: Vec<ReaderConversationEntry>,
}

fn card(entry: &Entry, config: &BoardConfig) -> ReaderConversationEntry {
    let author = entry.author.name();
    let agent = config.is_agent(&Login {
        login: entry.author.login.clone(),
        typename: entry.author.bot.then(|| "Bot".into()),
    });
    let fold = entry.fold(agent);
    let decision = entry.decision();
    ReaderConversationEntry {
        id: entry.id.clone(),
        author: author.into(),
        created_at_epoch: entry
            .at
            .as_deref()
            .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok())
            .map(|at| at.timestamp()),
        edited: entry.edited,
        decision: decision.map(|d| d.words()),
        decision_tone: decision.map(|d| d.tone().into()),
        decision_spoken: decision.map(|d| d.spoken(author)),
        folded_line: fold.as_ref().map(|f| entry.folded_line(f)),
        fold_words: fold.map(|f| f.words()),
        blocks: rich_blocks(entry.blocks()),
        truncated: entry.truncated,
        permalink: comment::safe_link(&entry.url),
        first_inline: match &entry.kind {
            Kind::Review { first_inline, .. } => first_inline.clone(),
            Kind::Comment { .. } => None,
        },
    }
}

fn snapshot(shown: Shown, pause_ms: Option<u64>, config: &BoardConfig) -> ReaderConversation {
    use ReaderConversationState as State;
    use ReaderEarlierState as Before;

    let mut entries = Vec::new();
    let mut notice = None;
    let mut restarted = 0;
    let mut earlier = Before::None;
    let (state, line) = match shown {
        Shown::Idle => (State::Idle, None),
        Shown::Loading => (State::Loading, Some(copy::CONVERSATION_LOADING.into())),
        Shown::Failed { .. } => (State::Failed, Some(copy::CONVERSATION_FAILED.into())),
        Shown::Paused { left_ms } => (
            State::Paused,
            Some(description::paused_line(GITHUB_NAME, left_ms)),
        ),
        Shown::Ready {
            conversation,
            earlier: before,
        } => {
            restarted = conversation.restarted;
            notice = conversation.notice().map(str::to_owned);
            entries = conversation.shown().map(|e| card(e, config)).collect();
            earlier = match before {
                Earlier::None => Before::None,
                Earlier::Offered => Before::Offered,
                Earlier::Loading => Before::Loading,
                Earlier::Failed(_) => Before::Failed,
                Earlier::Paused { .. } => Before::Paused,
            };
            match before {
                Earlier::Failed(_) => (
                    State::Loaded,
                    Some(copy::CONVERSATION_EARLIER_FAILED.into()),
                ),
                Earlier::Paused { left_ms } => (
                    State::Loaded,
                    Some(description::paused_line(GITHUB_NAME, left_ms)),
                ),
                Earlier::None if entries.is_empty() && notice.is_none() => {
                    (State::Empty, Some(copy::CONVERSATION_EMPTY.into()))
                }
                _ => (State::Loaded, None),
            }
        }
    };
    // A first read held by the description's pause (not a failed request)
    // returns to Idle when it expires. Only a tap can start that read.
    let retry = pause_ms.is_none()
        && (matches!(state, State::Idle | State::Failed) || earlier == Before::Failed);
    ReaderConversation {
        state,
        earlier,
        line,
        retry,
        pause_ms,
        notice,
        restarted,
        entries,
    }
}

impl ReaderOverview {
    fn conversation_loads(&self) -> MutexGuard<'_, Loads> {
        self.conversations.lock().unwrap_or_else(|e| e.into_inner())
    }

    // Always lock descriptions before conversations. Neither guard spans a
    // request, nor the projection of a potentially long history into blocks.
    async fn run_conversation(&self, mut step: Step, now_ms: u64, now_epoch: u64) {
        // Wait is deliberately not scheduled. Only resume a *different*
        // overview opened while the previous request was in flight.
        while let Step::Fetch { key, before } = step {
            let repo = key.repo.clone();
            let number = key.number;
            let cursor = before.clone();
            let answer = self
                .client
                .run_raw(move |provider| {
                    conversation::fetch(
                        &|q, vars| {
                            provider.reader_graphql(q, vars, conversation::MAX_RESPONSE_BYTES)
                        },
                        &repo,
                        number,
                        cursor.as_deref(),
                    )
                })
                .await;
            let mut descriptions = self.loads();
            let mut loads = self.conversation_loads();
            let result = answer.map_err(|_| Failure::Refused).and_then(|r| {
                r.map_err(|e| failure(e, &mut descriptions.pause, now_ms, now_epoch))
            });
            loads.arrived(&key, before, result);
            step = loads.resume(&descriptions.pause, now_ms);
        }
    }
}

#[uniffi::export]
impl ReaderOverview {
    /// Run to completion even if the selection moves. After each completion
    /// read the snapshot for the key still on screen, not the original key.
    pub async fn load_conversation(&self, key: ReaderOverviewKey, now_ms: u64, now_epoch: u64) {
        let key = Key::from(key);
        let step = {
            let descriptions = self.loads();
            if descriptions
                .current()
                .is_some_and(|current| current != &key)
            {
                return;
            }
            self.conversation_loads()
                .open(Some(key), &descriptions.pause, now_ms)
        };
        self.run_conversation(step, now_ms, now_epoch).await;
    }

    pub async fn load_earlier_conversation(
        &self,
        key: ReaderOverviewKey,
        now_ms: u64,
        now_epoch: u64,
    ) {
        let key = Key::from(key);
        let step = {
            let descriptions = self.loads();
            let pause = &descriptions.pause;
            let mut loads = self.conversation_loads();
            if descriptions
                .current()
                .is_some_and(|current| current != &key)
                || pause.left(now_ms).is_some()
                || !matches!(
                    loads.shown_for_at(&key, pause, now_ms),
                    Shown::Ready {
                        earlier: Earlier::Offered,
                        ..
                    }
                )
            {
                return;
            }
            // earlier() takes its key implicitly. Bind the exact version
            // before asking; never apply a stale tap to a different PR.
            match loads.open(Some(key), pause, now_ms) {
                Step::Nothing => loads.earlier(pause, now_ms),
                refresh => refresh,
            }
        };
        self.run_conversation(step, now_ms, now_epoch).await;
    }

    pub async fn retry_conversation(&self, key: ReaderOverviewKey, now_ms: u64, now_epoch: u64) {
        let key = Key::from(key);
        let step = {
            let descriptions = self.loads();
            let pause = &descriptions.pause;
            if descriptions
                .current()
                .is_some_and(|current| current != &key)
                || pause.left(now_ms).is_some()
            {
                return;
            }
            let mut loads = self.conversation_loads();
            match loads.shown_for_at(&key, pause, now_ms) {
                Shown::Idle => loads.open(Some(key), pause, now_ms),
                Shown::Failed { .. }
                | Shown::Ready {
                    earlier: Earlier::Failed(_),
                    ..
                } => loads.retry(pause, now_ms),
                _ => Step::Nothing,
            }
        };
        self.run_conversation(step, now_ms, now_epoch).await;
    }

    pub fn conversation(&self, key: ReaderOverviewKey, now_ms: u64) -> ReaderConversation {
        self.conversation_with_agents(key, now_ms, Vec::new())
    }

    /// Same read when the board also names agent authors. Patterns stay in
    /// the board's matcher, never in the front end or in the cached entries.
    pub fn conversation_with_agents(
        &self,
        key: ReaderOverviewKey,
        now_ms: u64,
        agent_authors: Vec<String>,
    ) -> ReaderConversation {
        let (shown, pause_ms) = {
            let descriptions = self.loads();
            let loads = self.conversation_loads();
            (
                loads.shown_for_at(&key.into(), &descriptions.pause, now_ms),
                descriptions.pause.left(now_ms),
            )
        };
        snapshot(
            shown,
            pause_ms,
            &BoardConfig {
                agent_authors,
                ..BoardConfig::default()
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use futures::executor::block_on;
    use serde_json::{json, Value};

    use super::*;
    use crate::reader::tests::{answer, client, Board, Script};

    fn key(number: u64) -> ReaderOverviewKey {
        ReaderOverviewKey {
            account: "demo".into(),
            host: "github.com".into(),
            repo: "o/r".into(),
            number,
            updated_at: None,
        }
    }

    fn reader(script: &Arc<Script>) -> Arc<ReaderOverview> {
        ReaderOverview::new(client(script, &Arc::new(Board(Mutex::new(0)))))
    }

    fn page(nodes: Value, previous: bool, cursor: Option<&str>) -> Vec<u8> {
        serde_json::to_vec(
            &json!({"data":{"repository":{"pullRequest":{"timelineItems":{
                "pageInfo":{"hasPreviousPage":previous,"startCursor":cursor}, "nodes":nodes
            }}}}}),
        )
        .unwrap()
    }

    #[test]
    fn cards_use_the_parsed_body_and_only_core_names_folds_and_decisions() {
        let nodes = json!([
            {"__typename":"IssueComment","id":"a","author":{"login":"build","__typename":"Bot"},"body":"**Done**\n\nMore"},
            {"__typename":"IssueComment","id":"b","author":{"login":"build","__typename":"Bot"},"isMinimized":true,"minimizedReason":"OFF_TOPIC","body":"Do not preview"},
            {"__typename":"IssueComment","id":"c","author":{"login":"auto-test"},"body":"<details><summary>Log</summary>\ntext\n</details>"},
            {"__typename":"PullRequestReview","id":"d","author":{"login":"audit","__typename":"Bot"},"state":"CHANGES_REQUESTED","submittedAt":"1970-01-01T00:00:05Z","lastEditedAt":"1970-01-01T00:00:06Z","url":"https://github.com/o/r/pull/1#review","comments":{"nodes":[{"id":"inline"}]}},
            {"__typename":"PullRequestReview","id":"e","state":"PENDING","body":"Not sent"},
            {"__typename":"PullRequestReview","id":"f","state":"COMMENTED","body":""},
            {"__typename":"IssueComment","id":"g","author":null,"body":"x".repeat(conversation::MAX_ENTRY_BYTES + 1)}
        ]);
        let script = Script::new(vec![answer(200, &page(nodes, false, None), false)]);
        let r = reader(&script);
        block_on(r.load_conversation(key(1), 0, 1));
        let read = r.conversation(key(1), 1);
        assert_eq!(read.state, ReaderConversationState::Loaded);
        let [bot, hidden, agent, review, cut] = read.entries.as_slice() else {
            panic!()
        };
        assert!(bot.folded_line.as_ref().unwrap().ends_with("Done"));
        assert_eq!(bot.fold_words.as_deref(), Some(copy::BOT));
        assert!(!hidden
            .folded_line
            .as_ref()
            .unwrap()
            .contains("Do not preview"));
        assert!(hidden.fold_words.as_ref().unwrap().ends_with("off-topic"));
        assert!(agent.folded_line.is_none());
        assert!(matches!(
            agent.blocks.first(),
            Some(ReaderRichBlock::DetailsStart { .. })
        ));
        let configured = r.conversation_with_agents(key(1), 2, vec!["Auto-*".into()]);
        assert_eq!(configured.entries[2].fold_words.as_deref(), Some(copy::BOT));
        let decision = conversation::Decision::RequestedChanges;
        assert_eq!(review.decision, Some(decision.words()));
        assert_eq!(review.decision_spoken, Some(decision.spoken("audit")));
        assert_eq!(review.decision_tone, Some(Tone::Danger));
        assert!(review.folded_line.is_none() && review.edited);
        assert_eq!(review.created_at_epoch, Some(5));
        assert_eq!(review.first_inline.as_deref(), Some("inline"));
        assert_eq!(
            review.permalink.as_deref(),
            Some("https://github.com/o/r/pull/1#review")
        );
        assert!(cut.truncated);
        assert_eq!(cut.author, copy::DELETED_USER);
        assert_eq!(script.seen.lock().unwrap().len(), 1);
    }

    #[test]
    fn earlier_failure_preserves_newer_cards_and_retries_the_same_cursor() {
        let newest = page(
            json!([{"__typename":"IssueComment","id":"b"}]),
            true,
            Some("cursor"),
        );
        let older = page(json!([{"__typename":"IssueComment","id":"a"}]), true, None);
        let script = Script::new(vec![
            answer(200, b"", true),
            answer(200, &newest, false),
            answer(502, b"{}", false),
            answer(200, &older, false),
        ]);
        let r = reader(&script);
        block_on(r.load_conversation(key(1), 1, 1));
        assert_eq!(
            r.conversation(key(1), 2).earlier,
            ReaderEarlierState::Offered
        );
        block_on(r.load_earlier_conversation(key(1), 3, 1));
        let failed = r.conversation(key(1), 4);
        assert_eq!(failed.earlier, ReaderEarlierState::Failed);
        assert_eq!(
            failed.line.as_deref(),
            Some(copy::CONVERSATION_EARLIER_FAILED)
        );
        assert!(failed.retry);
        assert_eq!(failed.entries[0].id, "b");
        block_on(r.load_conversation(key(1), 5, 1));
        block_on(r.retry_conversation(key(1), 6, 1));
        let read = r.conversation(key(1), 7);
        assert_eq!(
            read.entries
                .iter()
                .map(|e| e.id.as_str())
                .collect::<Vec<_>>(),
            ["a", "b"]
        );
        assert!(!read.retry);
        assert_eq!(
            read.notice.as_deref(),
            Some(copy::HISTORY_MAY_BE_INCOMPLETE)
        );
        let seen = script.seen.lock().unwrap();
        assert_eq!(seen.len(), 4);
        assert!(seen
            .iter()
            .all(|q| q.max_bytes == conversation::MAX_RESPONSE_BYTES as u64));
        for request in &seen[2..] {
            let body: Value = serde_json::from_str(request.body.as_deref().unwrap()).unwrap();
            assert_eq!(body["variables"]["before"], "cursor");
        }
    }

    #[test]
    fn conversation_pause_holds_descriptions_and_requires_a_tap_after_expiry() {
        let script = Script::new(vec![
            answer(
                429,
                br#"{"message":"You have exceeded a secondary rate limit"}"#,
                false,
            ),
            answer(200, &page(json!([]), false, None), false),
        ]);
        let r = reader(&script);
        block_on(r.load_conversation(key(1), 0, 1));
        let paused = r.conversation(key(1), 0);
        let end = paused.pause_ms.unwrap();
        assert_eq!(paused.state, ReaderConversationState::Paused);
        assert_eq!(
            paused.line,
            Some(description::paused_line(GITHUB_NAME, end))
        );
        assert!(!paused.retry);
        assert!(
            matches!(r.select_description(Some(key(1)), true, 0), super::super::ReaderDescriptionStep::Wait { after_ms, .. } if after_ms == end)
        );
        block_on(r.retry_conversation(key(1), end - 1, 1));
        block_on(r.load_conversation(key(1), end, 1));
        assert!(r.conversation(key(1), end).retry);
        assert_eq!(script.seen.lock().unwrap().len(), 1);
        block_on(r.retry_conversation(key(1), end, 1));
        let empty = r.conversation(key(1), end);
        assert_eq!(empty.state, ReaderConversationState::Empty);
        assert_eq!(empty.line.as_deref(), Some(copy::CONVERSATION_EMPTY));
    }

    #[test]
    fn a_conversation_held_before_its_first_request_can_be_started_by_hand() {
        let script = Script::new(vec![
            answer(
                429,
                br#"{"message":"You have exceeded a secondary rate limit"}"#,
                false,
            ),
            answer(200, &page(json!([]), false, None), false),
        ]);
        let r = reader(&script);
        r.select_description(Some(key(1)), true, 0);
        block_on(r.fetch_description(key(1), 0, 1));
        block_on(r.load_conversation(key(1), 0, 1));
        let paused = r.conversation(key(1), 0);
        assert_eq!(paused.state, ReaderConversationState::Paused);
        let end = paused.pause_ms.unwrap();
        assert!(r.conversation(key(1), end).retry);
        assert_eq!(script.seen.lock().unwrap().len(), 1);
        block_on(r.retry_conversation(key(1), end, 1));
        assert_eq!(
            r.conversation(key(1), end).state,
            ReaderConversationState::Empty
        );
    }

    #[test]
    fn an_open_during_another_read_resumes_only_the_last_selection() {
        let script = Script::new(vec![
            answer(
                200,
                &page(
                    json!([{"__typename":"IssueComment","id":"one"}]),
                    true,
                    Some("cursor"),
                ),
                false,
            ),
            answer(403, b"{}", false),
        ]);
        let r = reader(&script);
        let first =
            r.conversation_loads()
                .open(Some(key(1).into()), &description::Pause::default(), 0);
        assert_eq!(
            r.conversation(key(1), 0).state,
            ReaderConversationState::Loading
        );
        block_on(r.load_conversation(key(2), 1, 1));
        r.select_description(Some(key(3)), true, 2);
        block_on(r.load_conversation(key(3), 2, 1));
        // A task scheduled before the newest selection started late.
        block_on(r.load_conversation(key(2), 2, 1));
        block_on(r.run_conversation(first, 3, 1));
        assert_eq!(r.conversation(key(1), 4).entries[0].id, "one");
        assert_eq!(
            r.conversation(key(2), 4).state,
            ReaderConversationState::Idle
        );
        let failed = r.conversation(key(3), 4);
        assert!(failed.entries.is_empty() && failed.retry);
        assert_eq!(failed.line.as_deref(), Some(copy::CONVERSATION_FAILED));
        block_on(r.load_earlier_conversation(key(1), 5, 1));
        assert_eq!(script.seen.lock().unwrap().len(), 2);
    }
}
