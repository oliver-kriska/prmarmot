//! Open PR… (hub 1411, Task 4; Amp's "Open a PR without changing the board"):
//! a sheet that reads one pull request named by a link or a reference and
//! opens it in the reader. Parsing and wording are core's
//! (`prmarmot_core::reader::open`, `copy`); this view only holds the field,
//! reads the PR's identity once, and hands it to the reader on success. A
//! failure stays in the sheet, so a reader that was open stays as it was and
//! no place is saved. Nothing reads the clipboard or fetches while typing.

use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    div, prelude::*, px, App, Context, Entity, IntoElement, SharedString, Subscription, Task,
    Window,
};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::{h_flex, v_flex, ActiveTheme, Disableable, WindowExt};
use prmarmot_core::github::diff::ReaderError;
use prmarmot_core::provider::Provider;
use prmarmot_core::reader::comparison::PullIdentity;
use prmarmot_core::reader::copy;
use prmarmot_core::reader::open::{PullRef, Refusal};

use crate::design::type_size;

/// What the sheet hands back: the PR GitHub answered for.
pub type Opened = Rc<dyn Fn(PullIdentity, &mut Window, &mut App)>;
/// Check sign-in from a refused read.
pub type CheckSignIn = Rc<dyn Fn(&mut Window, &mut App)>;

enum Status {
    Editing,
    Loading(PullRef),
    Failed {
        reference: PullRef,
        error: ReaderError,
    },
}

pub struct OpenPrSheet {
    input: Entity<InputState>,
    host: String,
    here: Option<String>,
    provider: Arc<dyn Provider>,
    status: Status,
    opened: Opened,
    check_sign_in: CheckSignIn,
    _read: Option<Task<()>>,
    _input: Subscription,
}

impl OpenPrSheet {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        host: String,
        here: Option<String>,
        prefill: Option<String>,
        provider: Arc<dyn Provider>,
        opened: Opened,
        check_sign_in: CheckSignIn,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let field = copy::open_request_field(provider.noun());
        let input = cx.new(|cx| {
            let state = InputState::new(window, cx).placeholder(field);
            match prefill {
                Some(text) => state.default_value(text),
                None => state,
            }
        });
        let subscription = cx.subscribe_in(
            &input,
            window,
            |this: &mut Self, _, event: &InputEvent, window, cx| match event {
                InputEvent::PressEnter { .. } => this.open(window, cx),
                InputEvent::Change => {
                    // Typing again after a failure is editing the link.
                    if matches!(this.status, Status::Failed { .. }) {
                        this.status = Status::Editing;
                    }
                    cx.notify();
                }
                _ => {}
            },
        );
        let here = number_means(provider.as_ref(), &host, here);
        Self {
            input,
            host,
            here,
            provider,
            status: Status::Editing,
            opened,
            check_sign_in,
            _read: None,
            _input: subscription,
        }
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        self.input.update(cx, |input, cx| input.focus(window, cx));
    }

    fn parsed(&self, cx: &App) -> Result<PullRef, Refusal> {
        self.provider.open_reference(
            &self.input.read(cx).value(),
            &self.host,
            self.here.as_deref(),
        )
    }

    /// Open or Enter: read the PR's identity, and hand it over when GitHub
    /// answers. The field's text alone never fetches.
    pub fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.status, Status::Loading(_)) {
            return;
        }
        let Ok(reference) = self.parsed(cx) else {
            return;
        };
        self.status = Status::Loading(reference.clone());
        let provider = self.provider.clone();
        let (repo, number) = (reference.repo.clone(), reference.number);
        self._read = Some(cx.spawn_in(window, async move |this, cx| {
            let read = cx
                .background_spawn(async move { provider.reader_identity(&repo, number) })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this._read = None;
                match read {
                    Ok(pull) => {
                        this.status = Status::Editing;
                        (this.opened)(pull, window, cx);
                    }
                    Err(error) => {
                        this.status = Status::Failed { reference, error };
                        cx.notify();
                    }
                }
            });
        }));
        cx.notify();
    }

    fn edit_link(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.status = Status::Editing;
        self.focus(window, cx);
        cx.notify();
    }

    /// The sentence under the field: the refusal of what is typed, the
    /// read under way, or why it failed.
    fn sentence(&self, cx: &App) -> Option<(SharedString, bool)> {
        match &self.status {
            Status::Loading(reference) => Some((
                copy::opening(&reference.label_for(self.provider.noun())).into(),
                false,
            )),
            Status::Failed { reference, error } => {
                let text = match error {
                    ReaderError::Gh(prmarmot_core::github::GhError::Timeout(_)) => {
                        copy::failure(error, self.provider.noun().long())
                    }
                    _ => copy::could_not_read(&reference.label_for(self.provider.noun())),
                };
                Some((text.into(), true))
            }
            Status::Editing => self
                .parsed(cx)
                .err()
                .and_then(|refusal| {
                    self.provider.open_refusal(
                        &self.input.read(cx).value(),
                        self.here.as_deref(),
                        &refusal,
                    )
                })
                .map(|text| (text.into(), true)),
        }
    }
}

impl Render for OpenPrSheet {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let valid = self.parsed(cx).is_ok();
        let loading = matches!(self.status, Status::Loading(_));
        let mut body = v_flex()
            .gap_2()
            .child(
                div()
                    .text_size(type_size::SMALL)
                    .text_color(theme.muted_foreground)
                    .child(copy::open_request_field(self.provider.noun())),
            )
            .child(Input::new(&self.input).disabled(loading))
            .child(
                div()
                    .text_size(type_size::SMALL)
                    .text_color(theme.muted_foreground)
                    .child(copy::open_request_help(
                        self.provider.noun(),
                        self.here.as_deref(),
                    )),
            );
        if let Some((text, problem)) = self.sentence(cx) {
            body = body.child(
                div()
                    .id("open-pr-status")
                    .text_size(type_size::SMALL)
                    .text_color(if problem {
                        theme.danger
                    } else {
                        theme.muted_foreground
                    })
                    .child(text),
            );
        }
        let mut actions = h_flex().mt_2().gap_2().justify_end();
        if let Status::Failed { reference, error } = &self.status {
            let url = reference.url_for(self.provider.noun(), &self.host);
            actions = actions.child(
                crate::skin::quiet(Button::new("open-pr-edit"), cx)
                    .label(copy::EDIT_LINK)
                    .on_click(cx.listener(|this, _, window, cx| this.edit_link(window, cx))),
            );
            if copy::about_sign_in(error) {
                let check = self.check_sign_in.clone();
                actions = actions.child(
                    crate::skin::quiet(Button::new("open-pr-sign-in"), cx)
                        .label(copy::CHECK_SIGN_IN)
                        .on_click(move |_, window, cx| check(window, cx)),
                );
            }
            actions = actions.child(
                crate::skin::quiet(Button::new("open-pr-browser"), cx)
                    .label("Open in browser")
                    .on_click(move |_, _, cx| {
                        crate::open::open_web_url(cx, &url);
                    }),
            );
            let timed_out = matches!(
                error,
                ReaderError::Gh(prmarmot_core::github::GhError::Timeout(_))
            ) || matches!(error, ReaderError::Gh(e) if e.is_query_timeout());
            if timed_out {
                actions = actions.child(
                    crate::skin::quiet(Button::new("open-pr-retry"), cx)
                        .label("Try again")
                        .on_click(cx.listener(|this, _, window, cx| this.open(window, cx))),
                );
            }
        } else {
            actions = actions
                .child(
                    crate::skin::quiet(Button::new("open-pr-cancel"), cx)
                        .label("Cancel")
                        .on_click(|_, window, cx| window.close_dialog(cx)),
                )
                .child(
                    Button::new("open-pr-open")
                        .primary()
                        .label(copy::OPEN)
                        .disabled(!valid || loading)
                        .on_click(cx.listener(|this, _, window, cx| this.open(window, cx))),
                );
        }
        v_flex().w(px(420.)).child(body).child(actions)
    }
}

#[cfg(all(test, feature = "shots"))]
impl OpenPrSheet {
    /// Change only the host the field accepts, never the provider it uses.
    pub(crate) fn shots_swap_host(&mut self, host: String) -> String {
        std::mem::replace(&mut self.host, host)
    }

    /// What the field holds.
    pub(crate) fn shots_value(&self, cx: &App) -> String {
        self.input.read(cx).value().to_string()
    }

    /// Type `text` into the field, as a person would.
    pub(crate) fn shots_type(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.input
            .update(cx, |input, cx| input.set_value(text.to_owned(), window, cx));
        if matches!(self.status, Status::Failed { .. }) {
            self.status = Status::Editing;
        }
        cx.notify();
    }

    /// The sentence under the field, whether Open is offered, and the
    /// failure's actions by label.
    pub(crate) fn shots_state(&self, cx: &App) -> (Option<String>, bool, Vec<&'static str>) {
        let sentence = self.sentence(cx).map(|(text, _)| text.to_string());
        let open = self.parsed(cx).is_ok() && !matches!(self.status, Status::Loading(_));
        let actions = match &self.status {
            Status::Failed { error, .. } => {
                let mut labels = vec![copy::EDIT_LINK];
                if copy::about_sign_in(error) {
                    labels.push(copy::CHECK_SIGN_IN);
                }
                labels.push("Open in browser");
                labels
            }
            _ => Vec::new(),
        };
        (sentence, open, actions)
    }
}

/// What a bare number means on the sheet: `here` only where the provider
/// reads a bare number against it. A GitLab group board's scope
/// (`group:team`) names no project, so the help line must not offer
/// `group:team!123`, which the field refuses.
fn number_means(provider: &dyn Provider, host: &str, here: Option<String>) -> Option<String> {
    here.filter(|here| provider.open_reference("1", host, Some(here)).is_ok())
}

#[cfg(test)]
mod tests {
    use super::number_means;
    use prmarmot_core::github::{GhError, GithubTransport};
    use prmarmot_core::gitlab::GitlabProvider;
    use prmarmot_core::provider::RequestNoun;
    use prmarmot_core::reader::copy::open_request_help;
    use std::sync::Arc;

    struct NoRequests;
    impl GithubTransport for NoRequests {
        fn graphql(&self, _: &str, _: &[(&str, &str)]) -> Result<serde_json::Value, GhError> {
            panic!("the sheet's help sends nothing")
        }
    }

    /// On a GitLab group board the help names no project for `!123`; on a
    /// project board, and on GitHub, it names the one on screen as before.
    #[test]
    fn a_group_board_offers_no_project_for_a_bare_number() {
        let gitlab = GitlabProvider::new(Arc::new(NoRequests));
        let group = number_means(&gitlab, "gitlab.example", Some("group:team".into()));
        assert_eq!(group, None);
        assert_eq!(
            open_request_help(RequestNoun::Merge, group.as_deref()),
            "Paste a GitLab merge request link or enter group/project!123."
        );
        assert_eq!(
            number_means(&gitlab, "gitlab.example", Some("team/app".into())).as_deref(),
            Some("team/app")
        );
        let github = prmarmot_core::github::provider::GithubProvider::for_cli("github.com");
        assert_eq!(
            number_means(&github, "github.com", Some("acme/widgets".into())).as_deref(),
            Some("acme/widgets")
        );
    }
}
