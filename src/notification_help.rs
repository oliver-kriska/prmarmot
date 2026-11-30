//! User-invoked guidance for enabling desktop notifications.
//!
//! This module deliberately does not own application state. The caller passes
//! a callback that starts a permission request or check through `Platform`.

use std::rc::Rc;

use gpui::prelude::FluentBuilder;
use gpui::{div, img, px, App, FontWeight, ParentElement, Styled, Window};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::{h_flex, v_flex, ActiveTheme, WindowExt};
use prmarmot_core::provider::RequestNoun;

use crate::design::type_size;
use crate::platform::NotificationPermission;

#[cfg(target_os = "macos")]
const NOTIFICATION_SETTINGS_URL: &str =
    "x-apple.systempreferences:com.apple.Notifications-Settings.extension";

struct HelpCopy {
    status: &'static str,
    instructions: &'static str,
    recheck_label: &'static str,
}

fn help_copy(permission: NotificationPermission, _noun: RequestNoun) -> HelpCopy {
    match permission {
        #[cfg(target_os = "macos")]
        NotificationPermission::Allowed => HelpCopy {
            status: "Notifications are allowed for PR Marmot.",
            instructions: "No system setting needs to be changed.",
            recheck_label: "Check again",
        },
        NotificationPermission::Denied => HelpCopy {
            status: "Notifications are turned off for PR Marmot.",
            instructions: if cfg!(target_os = "macos") {
                "1. Open Notifications in System Settings.\n2. Choose PR Marmot.\n3. Turn on Allow Notifications."
            } else {
                "Open your desktop environment’s notification settings and allow notifications for PR Marmot. The exact location depends on your Linux desktop."
            },
            recheck_label: "Recheck permission",
        },
        #[cfg(target_os = "macos")]
        NotificationPermission::NotDetermined => HelpCopy {
            status: _noun.choose("Stay informed about your PRs", "Stay informed about your MRs"),
            instructions: _noun.choose(
                "Get updates about watched PRs and PRs that need your attention. Continue to let macOS ask for permission. No test notification will be sent.",
                "Get updates about watched MRs and MRs that need your attention. Continue to let macOS ask for permission. No test notification will be sent.",
            ),
            recheck_label: "Enable notifications",
        },
        #[cfg(target_os = "macos")]
        NotificationPermission::Unknown => HelpCopy {
            status: "PR Marmot could not determine the current notification permission.",
            instructions: if cfg!(target_os = "macos") {
                "Check System Settings > Notifications > PR Marmot, then try again."
            } else {
                "Check your desktop environment’s notification settings, then try again."
            },
            recheck_label: "Check again",
        },
        #[cfg(not(target_os = "macos"))]
        NotificationPermission::Unsupported => HelpCopy {
            status: "This desktop does not expose a notification permission check to PR Marmot.",
            instructions: "Notification controls vary by Linux desktop. Check your desktop environment’s notification settings and allow PR Marmot if it appears there.",
            recheck_label: "Try again",
        },
    }
}

/// Open notification-permission guidance in the existing GPUI dialog shell.
///
/// `on_recheck` runs only after the user clicks the final button. For
/// `NotDetermined`, the parent should call `Platform::request_notification_permission`;
/// for every other state it should call `Platform::check_notification_permission`.
/// The dialog closes before the callback runs so the parent can present the
/// result without stacking dialogs.
pub fn open_notification_help(
    window: &mut Window,
    cx: &mut App,
    permission: NotificationPermission,
    noun: RequestNoun,
    on_recheck: impl Fn(NotificationPermission, &mut Window, &mut App) + 'static,
) {
    let copy = help_copy(permission, noun);
    let on_recheck = Rc::new(on_recheck);

    window.open_dialog(cx, move |dialog, _, cx| {
        let settings_primary = cfg!(target_os = "macos") && permission == NotificationPermission::Denied;
        let actions = h_flex().justify_end().flex_wrap().gap_2().child(
            crate::skin::quiet(Button::new("notification-not-now"), cx)
                .label("Not now")
                .on_click(|_, window, cx| window.close_dialog(cx)),
        );

        let on_recheck = on_recheck.clone();
        let actions = actions.child(
            Button::new("recheck-notification-permission")
                .when(!settings_primary, |button| button.primary())
                .label(copy.recheck_label)
                .on_click(move |_, window, cx| {
                    window.close_dialog(cx);
                    on_recheck(permission, window, cx);
                }),
        );

        #[cfg(target_os = "macos")]
        let actions = actions.when(
            matches!(permission, NotificationPermission::Denied | NotificationPermission::Unknown),
            |actions| actions.child(
                Button::new("open-notification-settings")
                    .when(settings_primary, |button| button.primary())
                    .label("Open System Settings")
                    // Not `open_web_url`: an x-apple.systempreferences: URL, not a web page.
                    .on_click(|_, _, cx| cx.open_url(NOTIFICATION_SETTINGS_URL)),
            ),
        );

        dialog
            .title("Notifications")
            .w(px(500.))
            .close_button(true)
            .child(
                v_flex()
                    .gap_4()
                    .text_size(type_size::BODY)
                    .child(h_flex().gap_4()
                        .child(img("branding/mascot.png").w(px(58.)).h(px(64.)).flex_shrink_0())
                        .child(div().flex_1().text_size(type_size::TITLE).font_weight(FontWeight::SEMIBOLD)
                            .text_color(cx.theme().foreground).child(copy.status)))
                    .child(
                        v_flex().gap_2()
                            .text_color(cx.theme().muted_foreground)
                            .children(copy.instructions.split('\n').map(|line| div().child(line))),
                    )
                    .when(settings_primary, |body| body.child(
                        div().text_size(type_size::SMALL).text_color(cx.theme().muted_foreground)
                            .child("PR Marmot missing from the list? Notification setup may be incomplete. Reopen the installed app and check again."),
                    ))
                    .child(
                        div()
                            .p_3()
                            .rounded(px(4.))
                            .bg(cx.theme().muted)
                            .text_color(cx.theme().muted_foreground)
                            .child(
                                "PR Marmot sends notifications only while the app is open. It does not install a background helper.",
                            ),
                    )
                    .child(actions),
            )
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn denied_copy_is_actionable() {
        let copy = help_copy(NotificationPermission::Denied, RequestNoun::Pull);
        assert!(copy.status.contains("turned off"));
        assert!(
            copy.instructions.contains("notification settings")
                || copy.instructions.contains("Notifications")
        );
        assert_eq!(copy.recheck_label, "Recheck permission");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn undetermined_permission_asks_before_claiming_success() {
        let copy = help_copy(NotificationPermission::NotDetermined, RequestNoun::Merge);
        assert_eq!(copy.recheck_label, "Enable notifications");
        assert_eq!(copy.status, "Stay informed about your MRs");
    }
}
