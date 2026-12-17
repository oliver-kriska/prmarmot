//! Only a freshly accepted board can trigger a check. Cached rows, page
//! previews and clocks repainting the board never start one.

use super::{
    AppState, BoardFetch, Context, Duration, GhError, Instant, RateLimitInfo, SetupStatus,
};
use prmarmot_core::github::rate_limit::MIN_REFRESH_SECS;
use prmarmot_core::reader::comparison::{PullIdentity, PullState};

const QUERY: &str = "query($id: ID!) {
    rateLimit { limit cost remaining resetAt }
    node(id: $id) { ... on PullRequest { id state headRefOid baseRefName baseRefOid } }
}";

pub(crate) struct ReaderRefresh {
    pub id: String,
    pub started: Instant,
    pub revision: Option<Snapshot>,
}

impl gpui::EventEmitter<ReaderRefresh> for AppState {}

pub(crate) struct Snapshot {
    pub state: PullState,
    head: Option<String>,
    base: Option<String>,
    base_oid: Option<String>,
}

impl Snapshot {
    pub fn changed(&self, pull: &PullIdentity) -> bool {
        let differs = |new: &Option<String>, old: &str| {
            !old.is_empty() && new.as_ref().is_some_and(|s| !s.is_empty() && s != old)
        };
        differs(&self.head, &pull.head_oid)
            || differs(&self.base, &pull.base_ref)
            || differs(&self.base_oid, &pull.base_oid)
    }

    pub(crate) fn parse(id: &str, value: &serde_json::Value) -> Option<Self> {
        let node = &value["data"]["node"];
        if node["id"].as_str()? != id || value["errors"].as_array().is_some_and(|e| !e.is_empty()) {
            return None;
        }
        Some(Self {
            state: match node["state"].as_str()? {
                "OPEN" => PullState::Open,
                "CLOSED" => PullState::Closed,
                "MERGED" => PullState::Merged,
                _ => return None,
            },
            head: Some(node["headRefOid"].as_str()?.into()),
            base: Some(node["baseRefName"].as_str()?.into()),
            base_oid: Some(node["baseRefOid"].as_str()?.into()),
        })
    }
}

pub(super) struct ReaderCheck {
    board_started: Instant,
    sent: Instant,
}

impl ReaderCheck {
    /// Board starts determine the cadence, regardless of how long their
    /// responses took. Only the hard floor applies to the requests themselves.
    fn wait(&self, board_started: Instant, now: Instant, interval: Duration) -> Option<Duration> {
        if board_started.duration_since(self.board_started) < interval {
            return None;
        }
        Some(Duration::from_secs(MIN_REFRESH_SECS).saturating_sub(now.duration_since(self.sent)))
    }
}

impl AppState {
    pub(crate) fn set_return_target(&mut self, id: Option<String>) {
        self.place_checks.suspended = id;
    }

    pub(super) fn reader_refresh(&mut self, board: &BoardFetch, cx: &mut Context<Self>) {
        self.place_checks.reader_wait = None;
        let Some(started) = self.slot(&self.current_key()).started else {
            return;
        };
        if self.place_checks.verifying_login || self.setup != SetupStatus::Ready {
            return;
        }
        let revision = |id: &String| {
            board
                .rows
                .iter()
                .chain(board.tracked.iter().filter_map(|t| t.row.as_ref()))
                .find(|row| &row.id == id)
                .map(|row| Snapshot {
                    state: PullState::Open,
                    head: row.head_oid.clone(),
                    base: row.base_ref_name.clone(),
                    base_oid: None,
                })
        };
        if let Some(id) = &self.place_checks.active {
            cx.emit(ReaderRefresh {
                id: id.clone(),
                started,
                revision: revision(id),
            });
        }
        if let Some(id) = &self.place_checks.suspended {
            // None asks for a separate check. Only the front reader gets one.
            if let Some(snapshot) = revision(id) {
                cx.emit(ReaderRefresh {
                    id: id.clone(),
                    started,
                    revision: Some(snapshot),
                });
            }
        }
    }

    pub(crate) fn check_off_board(
        &mut self,
        event: &ReaderRefresh,
        interval: Duration,
        cx: &mut Context<Self>,
    ) {
        if self.transport.display_name() != prmarmot_core::provider::GITHUB_NAME
            || self.setup != SetupStatus::Ready
            || self.place_checks.verifying_login
        {
            return;
        }
        let board_started = event.started;
        let started = Instant::now();
        let id = event.id.clone();
        if let Some(last) = &self.place_checks.last_reader_check {
            let Some(wait) = last.wait(board_started, started, interval) else {
                return;
            };
            if !wait.is_zero() {
                // A faster board at the floor: recheck visibility and the
                // reader's identity when it's safe to send, not a round later.
                self.place_checks.reader_wait = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(wait).await;
                    let _ = this.update(cx, |_, cx| {
                        cx.emit(ReaderRefresh {
                            id,
                            started: board_started,
                            revision: None,
                        });
                    });
                }));
                return;
            }
        }
        if !self.budget_allows(cx) {
            return;
        }
        self.place_checks.last_reader_check = Some(ReaderCheck {
            board_started,
            sent: started,
        });
        let connection = self.connection;
        let provider = self.transport.clone();
        cx.spawn(async move |this, cx| {
            let key = id.clone();
            let answer = cx
                .background_executor()
                .spawn(async move { provider.reader_graphql(QUERY, &[("id", &key)], 16 * 1024) })
                .await;
            let _ = this.update(cx, |state, cx| {
                if state.connection != connection || state.setup != SetupStatus::Ready {
                    return;
                }
                match answer {
                    Ok(Some(value)) => {
                        if let Ok(rate) = serde_json::from_value::<RateLimitInfo>(
                            value["data"]["rateLimit"].clone(),
                        ) {
                            state.rate = Some(rate);
                        }
                        if let Some(revision) = Snapshot::parse(&id, &value) {
                            cx.emit(ReaderRefresh {
                                id,
                                started,
                                revision: Some(revision),
                            });
                        }
                    }
                    Err(
                        error @ (GhError::RateLimited { .. } | GhError::ProviderRateLimited { .. }),
                    ) => {
                        state.fetch_failed(state.current_key(), error, cx);
                    }
                    _ => return,
                }
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_comparison_is_not_the_current_tip_of_the_target_branch() {
        let pull = PullIdentity {
            repo: "demo/desk".into(),
            number: 8,
            node_id: "P8".into(),
            title: String::new(),
            html_url: String::new(),
            state: PullState::Open,
            base_ref: "main".into(),
            head_ref: "topic".into(),
            base_oid: "base".into(),
            head_oid: "old".into(),
            changed_files: 1,
            author: None,
        };
        let mut answer = serde_json::json!({"data":{"node":{
            "id":"P8", "state":"MERGED", "headRefOid":"old", "baseRefName":"main",
            "baseRefOid":"base", "baseRef":{"target":{"oid":"new-tip"}}
        }}});
        let read = |v: &serde_json::Value| Snapshot::parse("P8", v).unwrap();
        assert!(!read(&answer).changed(&pull));
        assert_eq!(read(&answer).state, PullState::Merged);
        for (field, value) in [
            ("headRefOid", "new"),
            ("baseRefName", "stable"),
            ("baseRefOid", "recomputed"),
        ] {
            let mut moved = answer.clone();
            moved["data"]["node"][field] = value.into();
            assert!(read(&moved).changed(&pull), "{field}");
        }
        assert!(Snapshot::parse("P9", &answer).is_none());
        answer["errors"] = serde_json::json!([{"message":"partial answer"}]);
        assert!(Snapshot::parse("P8", &answer).is_none());
    }

    #[test]
    fn off_board_checks_follow_board_starts_but_never_break_the_request_floor() {
        let start = Instant::now();
        let secs = Duration::from_secs;
        let last = ReaderCheck {
            board_started: start,
            sent: start + secs(8),
        };
        let wait = |board, now, interval| {
            last.wait(start + secs(board), start + secs(now), secs(interval))
        };
        // The second board took six seconds rather than eight.
        assert_eq!(wait(300, 306, 300), Some(Duration::ZERO));
        assert_eq!(wait(30, 36, 30), Some(secs(2)));
        assert_eq!(wait(30, 38, 30), Some(Duration::ZERO));
        // A duplicate answer or an early manual refresh earns no check.
        assert_eq!(wait(0, 40, 30), None);
        assert_eq!(wait(20, 24, 30), None);
        assert_eq!(wait(299, 310, 300), None);
    }
}
