//! Disconnect, the app's half: remove the connected account's files and its
//! token off the UI thread, then drop everything this run still holds of it.
//!
//! The files first, the memory after. A removal that fails leaves the account
//! connected as it was, and says what stayed. Until the memory is dropped a
//! write of it finds its path retired (`prmarmot_local::account_files`), so
//! nothing brings a removed file back in between.

use std::sync::Arc;

use gpui::{Context, Task};
use prmarmot_core::attention::SnapshotNamespace;
use prmarmot_core::board::BoardPagination;
use prmarmot_core::github::provider::GithubProvider;
use prmarmot_core::status::after_disconnect_text;
use prmarmot_local::auth::token_store;
use prmarmot_local::config::{AuthMode, AuthSettings, ProviderKind};
use prmarmot_local::disconnect::{disconnect, NotRemoved, StoredToken};
use prmarmot_local::session;

use super::{AppState, BoundedIds, ConfiguredConnector, GitlabSignIn, SetupStatus};

/// How a Disconnect ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Disconnected {
    /// Nothing PR Marmot kept for the account is left, here or on disk.
    Done(SnapshotNamespace),
    /// Something could not be removed: the account is still connected.
    Kept {
        account: SnapshotNamespace,
        /// What stayed and why, a line each.
        lines: Vec<String>,
    },
    /// Nobody was connected.
    Nobody,
}

/// Whether this connection uses the token PR Marmot stored, so a Disconnect
/// removes that too. The GitHub CLI's login, glab's, and a token from the
/// environment (`inline`) are not ours to remove.
pub(crate) fn uses_stored_token(via: session::Connection, inline: bool) -> bool {
    matches!(
        via,
        session::Connection::Device | session::Connection::Token
    ) && !inline
}

/// The sign-in that outlives a Disconnect and that PR Marmot uses again the
/// next time it opens, in words. `gh_next` is whether the GitHub CLI takes
/// over once the stored token is gone ([`gh_is_next`]).
pub(crate) fn login_kept(
    via: session::Connection,
    auth: &AuthSettings,
    gh_next: bool,
) -> Option<&'static str> {
    match via {
        session::Connection::GhCli => Some("the GitHub CLI login"),
        session::Connection::Glab => Some("the glab login"),
        session::Connection::Anonymous => None,
        session::Connection::Device | session::Connection::Token if auth.inline_token.is_some() => {
            Some(auth.provider.token_env())
        }
        session::Connection::Device | session::Connection::Token => {
            gh_next.then_some("the GitHub CLI login")
        }
    }
}

/// Only `auto` looks past the stored token, and on GitHub the GitHub CLI is
/// what it finds. Blocking: reads the GitHub CLI's login.
pub(crate) fn gh_is_next(auth: &AuthSettings) -> bool {
    auth.provider == ProviderKind::Github
        && auth.mode == AuthMode::Auto
        && session::gh_login(&auth.host) == session::GhLogin::SignedIn
}

/// Disconnected in this run, until Retry or a sign-in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SignedOut {
    /// A sign-in Retry can use at once, in words.
    pub login: Option<&'static str>,
}

impl ConfiguredConnector {
    /// Remove what PR Marmot keeps for `account`, and the stored token when
    /// the connection (`via`) uses it. Blocking: files and the keychain. The
    /// host and store are this connection's own, not a config file edited
    /// since. On success the session, which holds the token, goes too, and the
    /// answer names the sign-in Retry would use.
    pub(super) fn remove_kept(
        &self,
        account: &SnapshotNamespace,
        via: Option<session::Connection>,
    ) -> Result<Option<&'static str>, NotRemoved> {
        let settings = self.settings();
        let store = token_store(settings.store);
        let key = settings.token_namespace();
        let ours = via.is_some_and(|via| uses_stored_token(via, settings.inline_token.is_some()));
        let token = ours.then(|| StoredToken {
            store: store.as_ref(),
            key: &key,
        });
        disconnect(Some(account), token)?;
        *self.remembered_session() = None;
        Ok(via.and_then(|via| login_kept(via, &settings, ours && gh_is_next(&settings))))
    }
}

impl AppState {
    /// The account a Disconnect takes: the one this run is signed in as,
    /// by the key its files are kept under.
    pub(crate) fn connected_account(&self) -> Option<SnapshotNamespace> {
        self.live_account()
            .filter(|_| self.setup == SetupStatus::Ready)
    }

    /// Whether links open in the app. Not after a Disconnect: the transport
    /// the app starts with reads through the GitHub CLI's login.
    pub(crate) fn offers_links(&self) -> bool {
        self.signed_out.is_none() && self.transport.opens_links()
    }

    fn live_account(&self) -> Option<SnapshotNamespace> {
        self.attention
            .as_ref()
            .map(|attention| attention.snapshots.namespace().clone())
    }

    /// Disconnect the account in use. The app stays on the sign-in screen
    /// until Retry, a sign-in or a relaunch; nothing remembers it.
    pub(crate) fn disconnect(&mut self, cx: &mut Context<Self>) -> Task<Disconnected> {
        let Some(mut account) = self.connected_account() else {
            return Task::ready(Disconnected::Nobody);
        };
        let via = self.signed_in_via;
        let epoch = self.setup_epoch;
        let connector = self.connector.clone();
        cx.spawn(async move |this, cx| loop {
            let result = {
                let (connector, account) = (connector.clone(), account.clone());
                cx.background_executor()
                    .spawn(async move { connector.disconnect(&account, via) })
                    .await
            };
            let settled = this.update(cx, |state, cx| {
                let settled = state.settle_disconnect(&account, epoch, result);
                cx.notify();
                settled
            });
            match settled {
                Ok(Ok(outcome)) => return outcome,
                Ok(Err(renamed)) => account = renamed,
                Err(_) => return Disconnected::Nobody, // the app is quitting
            }
        })
    }

    /// The removal answered. `Err` names the account to remove as well: the
    /// login check found, while the files went, that this same sign-in
    /// (`epoch`) goes by another name now.
    fn settle_disconnect(
        &mut self,
        account: &SnapshotNamespace,
        epoch: u64,
        result: Result<Option<&'static str>, NotRemoved>,
    ) -> Result<Disconnected, SnapshotNamespace> {
        let login = match result {
            Ok(login) => login,
            Err(kept) => {
                return Ok(Disconnected::Kept {
                    account: account.clone(),
                    lines: kept.lines(),
                })
            }
        };
        match self.live_account() {
            Some(live) if live == *account => self.forget_account(SignedOut { login }),
            Some(live) if self.setup_epoch == epoch => return Err(live),
            // Someone else signed in meanwhile: their board stays.
            _ => {}
        }
        Ok(Disconnected::Done(account.clone()))
    }

    #[cfg(all(test, feature = "shots"))]
    pub(crate) fn shots_forget_account(&mut self) {
        self.forget_account(SignedOut {
            login: Some("the GitHub CLI login"),
        });
    }

    /// Drop all this run holds of the account, and go to the sign-in screen.
    fn forget_account(&mut self, signed_out: SignedOut) {
        let host = self.live_account().map(|account| account.host);
        // A setup or login check still out must not bring the account back,
        // and what the window loaded over this connection is dropped with it.
        self.setup_epoch += 1;
        self.connection += 1;
        self.setup = SetupStatus::NotAuthenticated(after_disconnect_text(signed_out.login));
        self.signed_out = Some(signed_out);
        self.gitlab_sign_in = GitlabSignIn::default();
        self.me = None;
        self.signed_in_via = None;
        self.token_reach_hint = false;
        // The transport holds the token; the one the app starts with does not.
        let host = host.as_deref().map_or("github.com", ProviderKind::web_host);
        self.transport = Arc::new(GithubProvider::for_cli(host));

        // Every queue, and the answers still on their way to one.
        self.invalidate_all();
        self.cancel_retry();
        self.filter_task = None;
        self.cache.clear();
        // Rows read from All open too: those kept for a switch here, those
        // on screen with the rest.
        self.derived.clear();
        self.clear_rows();
        self.pagination = BoardPagination::default();
        self.loaded_more = None;
        self.error = None;
        self.rate = None;
        self.fetched_this_run = false;
        self.prefetched = false;

        // Saves not begun are dropped. One being written is left to finish:
        // it alone clears `persistence_in_flight`, and its path is retired.
        self.board_save_task = None;
        if !self.persistence_in_flight {
            self.persistence_task = None;
        }
        self.attention = None;
        self.install_reading(None);
        self.reading_dirty = false;

        // What was seen, tracked and announced for this account.
        self.process_baselines = BoundedIds::new();
        self.status_baselines = BoundedIds::new();
        self.focused_selected_pr = None;
        self.tracked_loaded = 0;
        self.tracked_total = 0;
        self.tracked_cursor = 0;
        self.notification_error = None;
        self.update_badge();
    }
}

#[cfg(test)]
mod tests {
    use super::super::{AttentionPreferences, CachedQueue, DerivedQueue, Mode};
    use super::*;
    use crate::attention_state::AttentionState;
    use prmarmot_core::board::{BoardConfig, BoardRow, BoardScope};
    use prmarmot_core::search::RemoteFilter;
    use prmarmot_local::reading_state::ReadingState;
    use session::Connection;

    fn octo() -> SnapshotNamespace {
        SnapshotNamespace::new("github.com", "octo")
    }

    fn row(id: &str) -> BoardRow {
        BoardRow {
            id: id.into(),
            ..BoardRow::default()
        }
    }

    /// Signed in as octo: rows open and cached, places, a fetch out. Nothing
    /// here reads or writes the state directory.
    fn connected() -> AppState {
        let file = crate::config::FileConfig::default();
        let auth = prmarmot_local::config::auth_settings(&file, None, None, &mut Vec::new());
        let mut state = AppState::new(
            BoardScope::Repository("acme/widgets".into()),
            Mode::Authored,
            BoardConfig::default(),
            Arc::new(GithubProvider::for_cli("github.com")),
            Arc::new(ConfiguredConnector::new(auth)),
            AttentionPreferences::from_file(&file),
        );
        state.setup = SetupStatus::Ready;
        state.me = Some("octo".into());
        state.signed_in_via = Some(Connection::Token);
        state.attention = Some(Arc::new(AttentionState::empty(octo())));
        state.install_reading(Some(ReadingState::empty(octo())));
        state.rows = vec![row("PR_1")];
        state.last_synced = Some(chrono::Local::now());
        state.cache.insert(
            (state.scope.clone(), Mode::Review),
            CachedQueue {
                rows: vec![row("PR_2")],
                last_synced: state.last_synced,
                ..CachedQueue::default()
            },
        );
        state
    }

    #[test]
    fn only_a_stored_token_goes_with_the_account() {
        for via in [Connection::Device, Connection::Token] {
            assert!(uses_stored_token(via, false));
            assert!(!uses_stored_token(via, true), "PRMARMOT_TOKEN");
        }
        for via in [Connection::GhCli, Connection::Glab, Connection::Anonymous] {
            assert!(!uses_stored_token(via, false));
        }
    }

    #[test]
    fn a_disconnect_leaves_nothing_of_the_account_in_memory() {
        let mut state = connected();
        let key = state.current_key();
        let fetch = state.start_fetch(&key, RemoteFilter::default(), false);
        let (epoch, connection, generation) =
            (state.setup_epoch, state.connection, state.generation);

        let outcome = state.settle_disconnect(&octo(), epoch, Ok(None));

        assert_eq!(outcome, Ok(Disconnected::Done(octo())));
        assert!(matches!(state.setup, SetupStatus::NotAuthenticated(_)));
        assert_eq!(state.connected_account(), None);
        assert!(state.me.is_none() && state.signed_in_via.is_none());
        assert!(state.attention.is_none() && state.reading.is_none());
        assert!(state.rows.is_empty() && state.last_synced.is_none());
        assert_eq!(state.cache.len(), 0);
        assert!(state.boards_to_save().is_empty());
        assert_eq!(state.badge_count, 0);
        // The window redraws, and neither a check nor a fetch still out lands.
        assert!(state.generation > generation);
        assert!(state.setup_epoch > epoch && state.connection > connection);
        assert!(!state.finish_fetch(&key, fetch));
    }

    #[test]
    fn links_open_nothing_after_a_disconnect_until_a_new_check() {
        let mut state = connected();
        assert!(state.offers_links());
        let epoch = state.setup_epoch;
        let gh = Some("the GitHub CLI login");
        let _ = state.settle_disconnect(&octo(), epoch, Ok(gh));
        assert!(!state.offers_links());
        // The screen offers Retry for the login that is still there.
        assert_eq!(state.signed_out, Some(SignedOut { login: gh }));
        let SetupStatus::NotAuthenticated(text) = &state.setup else {
            panic!("{:?}", state.setup);
        };
        assert!(text.contains("Choose Retry") && text.contains("the GitHub CLI login"));
        // What validate_setup does first, for Retry and a sign-in alike.
        state.signed_out = None;
        assert!(state.offers_links());
    }

    #[test]
    fn a_failed_removal_keeps_the_account_connected() {
        let mut state = connected();
        let epoch = state.setup_epoch;
        let stuck = NotRemoved::Files(Vec::new());
        let outcome = state.settle_disconnect(&octo(), epoch, Err(stuck));
        assert!(matches!(outcome, Ok(Disconnected::Kept { .. })));
        assert_eq!(state.connected_account(), Some(octo()));
        assert_eq!(state.rows.len(), 1);
    }

    #[test]
    fn a_renamed_login_goes_too_and_another_sign_in_stays() {
        let renamed = SnapshotNamespace::new("github.com", "octo-new");
        let mut state = connected();
        state.attention = Some(Arc::new(AttentionState::empty(renamed.clone())));
        let epoch = state.setup_epoch;
        assert_eq!(
            state.settle_disconnect(&octo(), epoch, Ok(None)),
            Err(renamed.clone())
        );
        // The same, after a new sign-in: a different account's board.
        state.setup_epoch += 1;
        assert_eq!(
            state.settle_disconnect(&octo(), epoch, Ok(None)),
            Ok(Disconnected::Done(octo()))
        );
        assert_eq!(state.connected_account(), Some(renamed));
    }

    #[test]
    fn a_save_being_written_is_left_to_finish() {
        let mut state = connected();
        state.persistence_in_flight = true;
        let epoch = state.setup_epoch;
        let _ = state.settle_disconnect(&octo(), epoch, Ok(None));
        // Only that save's own end clears the flag.
        assert!(state.persistence_in_flight);

        // It ends, and a change made meanwhile asks for one more: nobody is
        // signed in, so nothing is written and nothing is left running.
        state.persistence_in_flight = false;
        assert!(state.begin_save().is_none());
        assert!(!state.persistence_in_flight);

        // The next account's watches are saved.
        state.attention = Some(Arc::new(AttentionState::empty(octo())));
        assert!(state.begin_save().is_some());
        assert!(state.persistence_in_flight);
    }

    #[test]
    fn no_row_read_from_all_open_survives_a_disconnect() {
        let mut state = connected();
        let synced = chrono::Local::now() + chrono::Duration::minutes(1);
        for (mode, id) in [(Mode::Authored, "PR_3"), (Mode::Review, "PR_4")] {
            let rows = vec![row(id)];
            state
                .derived
                .insert((state.scope.clone(), mode), DerivedQueue { rows, synced });
        }
        // My PRs shows its rows; the review queue's wait for a switch.
        let key = state.current_key();
        state.show_derived(&key);
        assert!(state.shown_derived.is_some());
        assert_eq!(state.rows[0].id, "PR_3");
        assert_eq!(state.derived.0.len(), 1);

        let epoch = state.setup_epoch;
        let _ = state.settle_disconnect(&octo(), epoch, Ok(None));

        assert!(state.shown_derived.is_none());
        assert!(state.derived.0.is_empty());
        assert!(state.rows.is_empty() && state.boards_to_save().is_empty());
        // Nor on a switch to either view.
        for mode in [Mode::Review, Mode::Authored] {
            state.mode = mode;
            state.restore_rows();
            assert!(state.rows.is_empty(), "{mode:?}");
            assert!(state.last_synced.is_none(), "{mode:?}");
        }
    }
}
