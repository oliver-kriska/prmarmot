//! The screen shown until the board can load: checking the sign-in, or why
//! it could not.

use super::*;

impl RootView {
    pub(super) fn render_setup(&self, setup: SetupStatus, cx: &Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let provider = self.onboarding.read(cx).provider();
        let github = provider == prmarmot_local::config::ProviderKind::Github;
        // After a Disconnect, a sign-in Retry can use at once.
        let again = self
            .state
            .read(cx)
            .signed_out
            .filter(|out| out.login.is_some());
        // Not signed in: the sign-in screen takes over, with the GitHub CLI
        // route offered underneath for people who already use it.
        if github
            && matches!(
                setup,
                SetupStatus::MissingGh | SetupStatus::NotAuthenticated(_)
            )
        {
            return v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .gap_4()
                .px_4()
                .child(self.onboarding.clone())
                .child(
                    v_flex()
                        .gap_2()
                        .items_center()
                        .child(
                            div()
                                .max_w(px(560.))
                                .text_size(type_size::SMALL)
                                .text_color(theme.muted_foreground)
                                .child(match again {
                                    Some(out) => {
                                        prmarmot_core::status::after_disconnect_text(out.login)
                                    }
                                    None => "Already use the GitHub CLI? Run `gh auth login` in \
                                             Terminal, then choose Retry."
                                        .to_owned(),
                                }),
                        )
                        .child(
                            h_flex()
                                .gap_2()
                                .items_center()
                                .when(again.is_none(), |row| {
                                    row.child(
                                        Button::new("copy-gh-auth")
                                            .small()
                                            .label("Copy `gh auth login`")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                cx.write_to_clipboard(ClipboardItem::new_string(
                                                    "gh auth login".to_owned(),
                                                ));
                                                this.show_feedback("Command copied", cx);
                                            })),
                                    )
                                })
                                .child(Button::new("retry-setup").small().label("Retry").on_click(
                                    cx.listener(|this, _, _, cx| {
                                        this.state.update(cx, |state, cx| state.validate_setup(cx));
                                    }),
                                )),
                        ),
                )
                .into_any_element();
        }
        let (title, detail) = match &setup {
            SetupStatus::Checking if provider.noun() == RequestNoun::Merge => (
                "Checking your GitLab sign-in…".into(),
                "PR Marmot uses your GitLab credentials to read merge requests.".into(),
            ),
            SetupStatus::Checking if !github => ("Checking sign-in…".into(), String::new()),
            SetupStatus::Failed(error) if !github => (
                "Could not open the board".into(),
                error.message_for(provider.display_name()),
            ),
            SetupStatus::Network(message) if !github => {
                ("Could not open the board".into(), message.clone())
            }
            SetupStatus::NotAuthenticated(message) if !github => (
                crate::state::sign_in_title(&self.state.read(cx).gitlab_sign_in).into(),
                message.clone(),
            ),
            SetupStatus::Checking => (
                "Checking your GitHub sign-in…".to_owned(),
                "PR Marmot uses your GitHub CLI login when you have one, or a token you sign in \
                 with here."
                    .to_owned(),
            ),
            SetupStatus::MissingGh | SetupStatus::NotAuthenticated(_) => {
                (String::new(), String::new())
            }
            SetupStatus::Network(_) => (
                "GitHub could not be reached".to_owned(),
                "Check your connection and your GitHub sign-in, then retry.".to_owned(),
            ),
            SetupStatus::Failed(error) => ("GitHub setup failed".to_owned(), error.to_string()),
            SetupStatus::Ready => (String::new(), String::new()),
        };
        // Retry cannot pick up a new value of the environment variable a
        // rejected token came from: that screen asks for a relaunch and
        // offers no button. (r and View > Refresh still retry there.)
        let retry = setup != SetupStatus::Checking
            && (github
                || !matches!(setup, SetupStatus::NotAuthenticated(_))
                || crate::state::sign_in_retries(&self.state.read(cx).gitlab_sign_in));
        #[cfg(all(test, feature = "shots"))]
        {
            SHOTS_TITLE.with(|drawn| *drawn.borrow_mut() = title.clone());
            SHOTS_RETRY.with(|drawn| drawn.set(retry));
        }
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .gap_3()
            .px_4()
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(type_size::TITLE)
                    .child(title),
            )
            .child(if github {
                div()
                    .max_w(px(560.))
                    .text_color(theme.muted_foreground)
                    .child(detail)
            } else {
                between_words(&detail)
                    .max_w(px(560.))
                    .text_color(theme.muted_foreground)
            })
            .when(retry, |view| {
                view.child(
                    Button::new("retry-setup")
                        .primary()
                        .label("Retry")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.state.update(cx, |state, cx| state.validate_setup(cx));
                        })),
                )
            })
            .into_any_element()
    }
}

/// The longest word kept whole; a longer one (a URL, say) may still wrap
/// inside itself rather than run past the screen.
const WHOLE_WORD: usize = 40;

/// Commands a step names, kept on one line when the line has room for the
/// whole command; on a narrower screen they break between arguments. Each
/// with the number of words after it that belong to it (glab's host).
const COMMANDS: [(&str, usize); 3] = [
    ("prmarmot-cli auth login --with-token", 0),
    ("glab auth login --hostname", 1),
    ("glab --version", 0),
];

/// Flags that may follow a command with one value each (glab's API host for
/// a host on a port, the host a token is saved for). Each belongs to the
/// command, and a command too wide for its line breaks before such a flag
/// first, keeping it with its value.
const FLAGS: [&str; 2] = ["--api-host", "--host"];

/// `detail` laid out word by word, so a line only breaks between words.
/// The text wrapper also breaks after a hyphen, which split a command's
/// `--with-token` across two lines; the words themselves are unchanged.
pub(crate) fn between_words(detail: &str) -> Div {
    let words = |group: &[&str]| {
        h_flex()
            .flex_wrap()
            .items_start()
            .children(group.iter().map(|word| word_item(word)))
    };
    h_flex()
        .flex_wrap()
        .items_start()
        .children(units(detail).into_iter().map(|unit| {
            let groups = groups(&unit);
            match (unit.as_slice(), groups.as_slice()) {
                ([word], _) => word_item(word).into_any_element(),
                (_, [group]) => words(group).into_any_element(),
                // A command with flags: whole when it fits, else broken
                // before a flag, else between any words.
                _ => h_flex()
                    .flex_wrap()
                    .items_start()
                    .children(groups.iter().map(|group| words(group)))
                    .into_any_element(),
            }
        }))
}

/// A command's words, split before each of its [`FLAGS`].
fn groups<'a>(unit: &[&'a str]) -> Vec<Vec<&'a str>> {
    let mut groups: Vec<Vec<&str>> = Vec::new();
    for word in unit {
        match groups.last_mut() {
            Some(group) if !FLAGS.contains(word) => group.push(word),
            _ => groups.push(vec![word]),
        }
    }
    groups
}

/// The detail's words, a named command's words grouped together.
fn units(detail: &str) -> Vec<Vec<&str>> {
    let words: Vec<&str> = detail.split_whitespace().collect();
    let mut units = Vec::new();
    let mut ix = 0;
    while ix < words.len() {
        let command = COMMANDS.iter().find_map(|(command, arguments)| {
            let parts: Vec<&str> = command.split(' ').collect();
            let end = ix + parts.len() + arguments;
            let found = end <= words.len()
                && words[ix..end].iter().zip(&parts).all(|(word, part)| {
                    *word == *part || word.trim_end_matches([')', '.', ',', ';', ':']) == *part
                });
            found.then_some(end)
        });
        let mut end = command.unwrap_or(ix + 1);
        while command.is_some() && end + 1 < words.len() && FLAGS.contains(&words[end]) {
            end += 2;
        }
        units.push(words[ix..end].to_vec());
        ix = end;
    }
    units
}

fn word_item(word: &str) -> Div {
    let item = div().child(format!("{word} "));
    #[cfg(all(test, feature = "shots"))]
    let item = item.relative().child(shots_word(word.to_owned()));
    if word.chars().count() <= WHOLE_WORD {
        item.whitespace_nowrap()
    } else {
        item
    }
}

#[cfg(all(test, feature = "shots"))]
thread_local! {
    /// Laid-out bounds of each word of a non-GitHub setup detail from the
    /// last frame, in order, for the headless shots.
    pub(crate) static SHOTS_WORDS: std::cell::RefCell<Vec<(String, gpui::Bounds<gpui::Pixels>)>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

#[cfg(all(test, feature = "shots"))]
thread_local! {
    /// The title the last frame's setup screen drew, for the headless shots.
    pub(crate) static SHOTS_TITLE: std::cell::RefCell<String> =
        const { std::cell::RefCell::new(String::new()) };
    /// Whether the last frame's setup screen offered Retry.
    pub(crate) static SHOTS_RETRY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(all(test, feature = "shots"))]
fn shots_word(word: String) -> impl IntoElement {
    gpui::canvas(
        move |bounds, _, _| {
            SHOTS_WORDS.with(|words| words.borrow_mut().push((word.clone(), bounds)))
        },
        |_, _, _, _| {},
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

#[cfg(test)]
mod tests {
    use super::{groups, units};

    #[test]
    fn a_named_command_is_one_unit_and_every_other_word_its_own() {
        // Without --host the bare command is still one unit.
        let detail = "Pass a read_api token to prmarmot-cli auth login --with-token on standard \
                      input, then choose Retry.";
        let split = units(detail);
        assert!(split.contains(&vec!["prmarmot-cli", "auth", "login", "--with-token"]));
        assert!(split.iter().all(|unit| unit.len() == 1 || unit.len() == 4));
        assert_eq!(
            split.concat(),
            detail.split_whitespace().collect::<Vec<_>>(),
            "every word once, in order"
        );
        // Closing punctuation on the last argument keeps it in the command.
        assert_eq!(
            units("or run prmarmot-cli auth login --with-token). Then"),
            [
                vec!["or"],
                vec!["run"],
                vec!["prmarmot-cli", "auth", "login", "--with-token)."],
                vec!["Then"],
            ]
        );
        assert_eq!(
            units("prmarmot-cli auth status"),
            [["prmarmot-cli"], ["auth"], ["status"]]
        );
        // glab's version check is one command too, in the sign-in step and
        // the request error alike.
        for detail in [
            prmarmot_core::gitlab::sign_in_glab_could_not_start(),
            "Couldn't run glab, the GitLab CLI. Check that it's installed and that glab \
             --version runs in your terminal."
                .to_owned(),
        ] {
            let split = units(&detail);
            assert!(split.contains(&vec!["glab", "--version"]), "{split:?}");
            assert_eq!(
                split.concat(),
                detail.split_whitespace().collect::<Vec<_>>()
            );
        }
        assert_eq!(units("glab --help"), [["glab"], ["--help"]]);
    }

    /// The token-saving command is kept whole with `--host` and the host it
    /// names (port included), in every Pushin sentence that names it; at
    /// the very end, without its host, the words stay apart.
    #[test]
    fn the_token_command_is_one_unit_with_its_host() {
        use prmarmot_core::pushin;
        let host = "pushin.example:8443";
        let command = vec![
            "prmarmot-cli",
            "auth",
            "login",
            "--with-token",
            "--host",
            host,
        ];
        for detail in [
            pushin::sign_in_no_token(host),
            pushin::sign_in_token_rejected(host),
            pushin::sign_in_saved_token_rejected(host),
        ] {
            let split = units(&detail);
            assert!(split.contains(&command), "{split:?}");
            assert!(
                split.iter().all(|unit| unit.len() == 1 || unit.len() == 6),
                "{split:?}"
            );
            assert_eq!(
                split.concat(),
                detail.split_whitespace().collect::<Vec<_>>(),
                "every word once, in order"
            );
        }
        // The environment sentence names no command.
        let environment = pushin::sign_in_environment_token_rejected(host);
        assert!(units(&environment).iter().all(|unit| unit.len() == 1));
        assert_eq!(
            units("run prmarmot-cli auth login --with-token --host"),
            [
                vec!["run"],
                vec!["prmarmot-cli", "auth", "login", "--with-token"],
                vec!["--host"],
            ]
        );
    }

    /// `detail`'s units: each word alone except the runs in `commands`,
    /// each one unit (closing punctuation on a run's last word ignored).
    fn expected_units<'a>(detail: &'a str, commands: &[&[&str]]) -> Vec<Vec<&'a str>> {
        let words: Vec<&str> = detail.split_whitespace().collect();
        let bare = |word: &str| word.trim_end_matches([')', '.', ',', ';', ':']).to_owned();
        let mut units = Vec::new();
        let mut ix = 0;
        while ix < words.len() {
            let run = commands.iter().find(|command| {
                words[ix..].len() >= command.len()
                    && words[ix..]
                        .iter()
                        .zip(command.iter())
                        .all(|(word, part)| bare(word) == *part)
            });
            let end = ix + run.map_or(1, |command| command.len());
            units.push(words[ix..end].to_vec());
            ix = end;
        }
        units
    }

    /// `detail`'s units, each as its groups, owned.
    fn split(detail: &str) -> Vec<Vec<Vec<String>>> {
        units(detail)
            .iter()
            .map(|unit| {
                groups(unit)
                    .into_iter()
                    .map(|group| group.into_iter().map(str::to_owned).collect())
                    .collect()
            })
            .collect()
    }

    fn owned(groups: &[&[&str]]) -> Vec<Vec<String>> {
        groups
            .iter()
            .map(|group| group.iter().map(|word| (*word).to_owned()).collect())
            .collect()
    }

    const TOKEN: [&str; 4] = ["prmarmot-cli", "auth", "login", "--with-token"];

    /// `--host` is one of the commands' flags: a column too narrow for the
    /// whole token command breaks before `--host` first, keeping it with
    /// its host, in every Pushin sentence that names it.
    #[test]
    fn the_token_command_breaks_first_before_its_host() {
        use prmarmot_core::pushin;
        let token: &[&str] = &TOKEN;
        assert_eq!(
            split("to prmarmot-cli auth login --with-token --host pushin.example:8443 on"),
            [
                owned(&[&["to"]]),
                owned(&[token, &["--host", "pushin.example:8443"]]),
                owned(&[&["on"]]),
            ]
        );
        assert_eq!(
            split("to prmarmot-cli auth login --with-token on"),
            [owned(&[&["to"]]), owned(&[token]), owned(&[&["on"]])]
        );
        for host in ["pushin.example:8443", "pushin.eu"] {
            for detail in [
                pushin::sign_in_no_token(host),
                pushin::sign_in_token_rejected(host),
                pushin::sign_in_saved_token_rejected(host),
            ] {
                let command = [token, &["--host", host][..]].concat();
                assert_eq!(units(&detail), expected_units(&detail, &[&command]));
                let at = units(&detail)
                    .iter()
                    .position(|unit| *unit == command)
                    .expect("the token command");
                assert_eq!(
                    split(&detail)[at],
                    owned(&[token, &["--host", host]]),
                    "{detail}"
                );
            }
        }
    }

    /// Beside `--host`, glab's login keeps the units and groups it had: one
    /// group without a port, a break before `--api-host` with one, the
    /// token command whole, and no GitLab sentence names `--host`.
    #[test]
    fn glab_keeps_its_units_and_groups_beside_the_host_flag() {
        use prmarmot_core::gitlab;
        let token: &[&str] = &TOKEN;
        for (host, name) in [
            ("gitlab.example.com:8443", "gitlab.example.com"),
            ("gitlab.example.com", "gitlab.example.com"),
        ] {
            let login: &[&str] = &["glab", "auth", "login", "--hostname", name];
            let glab = if host.contains(':') {
                [login, &["--api-host", host][..]].concat()
            } else {
                login.to_vec()
            };
            let glab_groups = if host.contains(':') {
                owned(&[login, &["--api-host", host]])
            } else {
                owned(&[login])
            };
            for detail in [
                gitlab::sign_in_glab(host),
                gitlab::sign_in_glab_missing(host),
                gitlab::sign_in_glab_signed_out(host),
                gitlab::sign_in_glab_no_answer(host),
                gitlab::sign_in_glab_could_not_start(),
                gitlab::sign_in_saved_token_rejected(host),
                gitlab::sign_in_environment_token_rejected(host),
                gitlab::sign_in_no_token(host),
                gitlab::SIGN_IN_NOT_AUTHENTICATED.to_owned(),
            ] {
                let version: &[&str] = &["glab", "--version"];
                assert_eq!(
                    units(&detail),
                    expected_units(&detail, &[&glab, token, version]),
                    "{detail}"
                );
                assert!(
                    !detail.split_whitespace().any(|w| w == "--host"),
                    "{detail}"
                );
                for (unit, groups) in units(&detail).iter().zip(split(&detail)) {
                    if *unit == glab {
                        assert_eq!(groups, glab_groups, "{detail}");
                    } else {
                        assert_eq!(groups.len(), 1, "{unit:?}");
                    }
                }
            }
        }
    }

    /// glab's login for a host is kept whole with the host it names, in
    /// each sentence that names it; the token command stays whole beside it.
    /// For a host on a port the command carries `--api-host` and the whole
    /// host: one command, which may break before `--api-host` and nowhere
    /// else first. Without a port it is one group, as before.
    #[test]
    fn glab_login_is_one_unit_with_its_host() {
        let token = vec!["prmarmot-cli", "auth", "login", "--with-token"];
        let port = "gitlab.example.com:8443";
        let with_port = vec![
            "glab",
            "auth",
            "login",
            "--hostname",
            "gitlab.example.com",
            "--api-host",
            port,
        ];
        let plain = "gitlab.example.com";
        let without = vec!["glab", "auth", "login", "--hostname", plain];
        for (host, glab, groups_of_glab) in [
            (port, &with_port, vec![&with_port[..5], &with_port[5..]]),
            (plain, &without, vec![&without[..]]),
        ] {
            for (detail, with_token) in [
                (prmarmot_core::gitlab::sign_in_glab_missing(host), true),
                (prmarmot_core::gitlab::sign_in_glab_signed_out(host), true),
                (prmarmot_core::gitlab::sign_in_glab(host), false),
            ] {
                let split = units(&detail);
                assert!(split.contains(glab), "{split:?}");
                assert_eq!(split.contains(&token), with_token, "{split:?}");
                assert_eq!(
                    split.concat(),
                    detail.split_whitespace().collect::<Vec<_>>(),
                    "every word once, in order"
                );
                assert_eq!(groups(glab), groups_of_glab, "{host}");
                // Every other unit is one group: only the login breaks at a
                // flag.
                for unit in split.iter().filter(|unit| *unit != glab) {
                    assert_eq!(groups(unit).len(), 1, "{unit:?}");
                }
            }
        }
        // Closing punctuation on the API host keeps it in the command.
        assert_eq!(
            units("Run glab auth login --hostname h --api-host h:1. Then"),
            [
                vec!["Run"],
                vec![
                    "glab",
                    "auth",
                    "login",
                    "--hostname",
                    "h",
                    "--api-host",
                    "h:1."
                ],
                vec!["Then"],
            ]
        );
        // A flag with no value after it is a word of its own.
        assert_eq!(
            units("glab auth login --hostname h --api-host"),
            [
                vec!["glab", "auth", "login", "--hostname", "h"],
                vec!["--api-host"]
            ]
        );
        // Without its host, or at the very end, the words stay apart.
        assert_eq!(
            units("with glab auth login."),
            [["with"], ["glab"], ["auth"], ["login."]]
        );
        assert_eq!(
            units("run glab auth login --hostname"),
            [["run"], ["glab"], ["auth"], ["login"], ["--hostname"]]
        );
    }
}
