//! Settings → Disconnect, the window's half: ask the state to remove the
//! account, then drop what the window itself loaded for it.

use super::*;
use crate::settings::SettingsView;
use crate::state::disconnect::Disconnected;

impl RootView {
    /// Confirmed in Settings. The dialog stays open to say how it ended;
    /// behind it the board has gone to the sign-in screen.
    pub(super) fn disconnect_account(
        &mut self,
        settings: &Entity<SettingsView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let removing = self.state.update(cx, |state, cx| state.disconnect(cx));
        let settings = settings.downgrade();
        cx.spawn_in(window, async move |this, cx| {
            let outcome = removing.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if matches!(outcome, Disconnected::Done(_)) {
                    this.forget_account(window, cx);
                }
                // Closed while the removal ran: say it on the board.
                match settings.upgrade().filter(|_| this.settings.is_some()) {
                    Some(settings) => settings.update(cx, |settings, cx| {
                        settings.disconnected(&outcome, cx);
                        settings.focus_handle(cx).focus(window, cx);
                    }),
                    None => {
                        if let Some(text) = crate::settings::disconnected_text(&outcome) {
                            this.show_feedback(text, cx);
                        }
                    }
                }
            });
        })
        .detach();
    }

    /// The state has let go of the account (its observer closed a reader
    /// opened under it, and any link opened from one). Here go the pages,
    /// pictures, repository names and selections the window kept.
    pub(super) fn forget_account(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.reader.is_some() {
            // Opened before any account had loaded, so nothing closed it.
            self.close_reader(window, cx);
        }
        self.overview = None;
        self.reader_row = None;
        self.reader_account = None;
        self.media.update(cx, |media, cx| media.clear(window, cx));
        self.descriptions = overview::Descriptions::default();
        self.conversations = conversation::Conversations::default();

        // Discovery named every repository the account can see. The configured
        // ones stay, and the next sign-in finds its own.
        self.repo_names = self.configured_repos.clone();
        if let Some(repo) = self.state.read(cx).scope.repository() {
            if !self.repo_names.iter().any(|r| r.eq_ignore_ascii_case(repo)) {
                self.repo_names.push(repo.to_owned());
            }
        }
        self.repos_discovered = false;
        self.repo_count = String::new();
        self.repo_status = String::new();
        self.repo_error = None;
        self.sync_repo_list(window, cx);

        self.selections.clear();
        self.pending_restore = None;
        self.last_selected = 0;
        self.selection_anchor = None;
        self.suppress_ack_for = None;
        self.snooze_dialog = None;
        self.done_notice = None;
        self.notification_clicks.clear();
        // Closing the reader says its row left the board: it did not.
        self.feedback = None;
        self.sync_table(cx);
        self.sync_menus(cx);
        cx.notify();
    }
}
