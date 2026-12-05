//! Account presentation shared by the live settings card and its loading states.

use alloc::{string::String, vec::Vec};
use vibe_gfx::{TextStyle, draw_text, measure};
use vibe_ui::{Builder, ButtonStyle, Color, Point, Rect, Tone, Ui, WidgetId};

use crate::{
    account::{AccountPage, AccountSettings, LinkedAccount},
    model::AppState,
    ui::Msg,
};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Snapshot {
    generation: u64,
    authenticated: bool,
    busy: bool,
    loading: bool,
    login_pending: bool,
    saved_accounts: Vec<LinkedAccount>,
    account: Option<AccountSettings>,
    error: String,
}

impl Snapshot {
    pub(super) fn from_state(state: &AppState) -> Self {
        Self {
            generation: state.account_generation,
            authenticated: state.authenticated,
            busy: state.busy,
            loading: state.account_loading,
            login_pending: state.account_login_pending,
            saved_accounts: state.saved_accounts.clone(),
            account: state.account.clone(),
            error: state.account_error.clone(),
        }
    }

    pub(super) fn identity_changed(&self, state: &AppState) -> bool {
        self.generation != state.account_generation
            || self.account.as_ref().map(|account| &account.identity.id)
                != state.account.as_ref().map(|account| &account.identity.id)
    }

    pub(super) fn matches(&self, state: &AppState) -> bool {
        self.generation == state.account_generation
            && self.authenticated == state.authenticated
            && self.busy == state.busy
            && self.loading == state.account_loading
            && self.login_pending == state.account_login_pending
            && self.saved_accounts == state.saved_accounts
            && self.account == state.account
            && self.error == state.account_error
    }
}

#[derive(Debug, Default)]
pub(super) struct AccountView {
    avatars: Vec<(WidgetId, String)>,
    pub(super) name_label: WidgetId,
    pub(super) email_label: WidgetId,
    pub(super) name_input: WidgetId,
    pub(super) add_account: WidgetId,
}

impl AccountView {
    pub(super) fn build(b: &mut Builder<'_, Msg>, state: &AppState, editing_name: bool) -> Self {
        let mut view = Self::default();
        let enabled = !state.busy && !state.account_loading;
        b.card().padding(16).spacing(22).children(|b| {
            if let Some(account) = &state.account {
                b.row().spacing(14).children(|b| {
                    view.avatar(b, &account.identity.name, &account.identity.email, 44);
                    if editing_name {
                        b.column().fill().spacing(4).children(|b| {
                            b.text_field(&account.identity.name)
                                .fill()
                                .on_submit(Msg::SaveAccountName)
                                .bind(&mut view.name_input);
                            b.label(&account.identity.email).dim();
                        });
                        pill(b, "Save", 60, Msg::SaveAccountName, enabled);
                        pill(b, "Cancel", 72, Msg::CancelAccountName, enabled);
                    } else {
                        b.column().fill().spacing(3).children(|b| {
                            b.row().spacing(4).children(|b| {
                                b.label(if account.identity.name.is_empty() {
                                    &account.identity.email
                                } else {
                                    &account.identity.name
                                })
                                .bind(&mut view.name_label);
                                b.icon_button(vibe_ui::Icon::Edit)
                                    .flat()
                                    .size(24, 24)
                                    .tooltip("Edit name")
                                    .on_click(Msg::EditAccountName)
                                    .enabled(enabled);
                            });
                            b.label(&account.identity.email)
                                .dim()
                                .bind(&mut view.email_label);
                        });
                        view.add_account = pill(b, "Add account", 102, Msg::AddAccount, enabled);
                        pill(b, "Sign out", 82, Msg::SignOut, enabled);
                    }
                });
                if let Some(team) = &account.identity.team {
                    b.row().spacing(8).children(|b| {
                        b.caption("Team");
                        b.label(team).fill();
                    });
                }
                for member in &account.team_members {
                    b.row().spacing(12).children(|b| {
                        view.avatar(b, &member.name, &member.email, 28);
                        identity(b, &member.name, &member.email);
                    });
                }
            } else {
                b.row().spacing(12).children(|b| {
                    b.label(if state.account_loading {
                        "Loading account…"
                    } else if state.authenticated {
                        "Account details unavailable"
                    } else {
                        "Signed out"
                    })
                    .fill();
                    if state.authenticated {
                        pill(b, "Retry", 66, Msg::LoadAccount, enabled);
                        pill(b, "Sign out", 82, Msg::SignOut, !state.busy);
                    } else {
                        pill(
                            b,
                            "Sign in",
                            76,
                            Msg::Login,
                            !state.busy && !state.account_login_pending,
                        );
                    }
                });
            }
            let saved = if state.saved_accounts.is_empty() {
                state
                    .account
                    .as_ref()
                    .map(|account| account.linked_accounts.as_slice())
                    .unwrap_or(&[])
            } else {
                state.saved_accounts.as_slice()
            };
            if saved.iter().any(|account| !account.current) {
                b.caption("Other accounts");
                for account in saved.iter().filter(|account| !account.current) {
                    b.row().spacing(12).children(|b| {
                        view.avatar(b, &account.name, &account.email, 28);
                        identity(b, &account.name, &account.email);
                        pill(
                            b,
                            "Switch",
                            66,
                            Msg::SwitchAccount(account.id.clone()),
                            enabled,
                        );
                        pill(
                            b,
                            "Remove",
                            76,
                            Msg::RemoveAccount(account.id.clone()),
                            enabled,
                        );
                    });
                }
            }
            if state.account_login_pending {
                b.row().spacing(12).children(|b| {
                    b.label("Finish signing in in your browser.").fill();
                    pill(b, "Cancel", 72, Msg::CancelAccountLogin, true);
                });
            }
            if !state.account_error.is_empty() {
                b.row().spacing(10).children(|b| {
                    b.label(&state.account_error)
                        .tone(Tone::Danger)
                        .wrap()
                        .fill();
                    if state.authenticated {
                        pill(b, "Retry", 66, Msg::LoadAccount, enabled);
                    }
                });
            }
        });
        view
    }

    fn avatar(&mut self, b: &mut Builder<'_, Msg>, name: &str, email: &str, side: i32) {
        let id = b.canvas(Color::TRANSPARENT).size(side, side).id();
        self.avatars.push((id, initials(name, email)));
    }

    pub(super) fn paint(&self, ui: &mut Ui<Msg>) {
        for (id, initials) in &self.avatars {
            ui.draw_canvas(*id, |cx| {
                let size = cx.size();
                let side = size.w.min(size.h);
                cx.canvas.clear(Color::TRANSPARENT);
                cx.canvas.fill_rounded_rect(
                    Rect::new(0, 0, size.w, size.h),
                    side as f32 * 0.5,
                    cx.theme.colors.control_hover,
                );
                let font_size = side as f32 * 0.36;
                let style = TextStyle::new(cx.theme.fonts.ui, font_size, cx.theme.colors.text_dim);
                let metrics = style.line_metrics();
                let width = measure(&style, initials);
                let baseline = (side as f32 + metrics.ascent - metrics.descent) * 0.5;
                draw_text(
                    &mut cx.canvas,
                    cx.glyphs,
                    &style,
                    Point::new(((side as f32 - width) * 0.5) as i32, baseline as i32),
                    initials,
                );
            });
        }
    }
}

pub(super) fn usage(b: &mut Builder<'_, Msg>, state: &AppState) {
    b.column().spacing(12).children(|b| {
        if let Some(usage) = state
            .account
            .as_ref()
            .and_then(|account| account.usage.as_ref())
        {
            b.card().spacing(12).children(|b| {
                if let Some(plan) = &usage.plan {
                    b.label(plan);
                }
                if let Some(percent) = usage.percent_hundredths {
                    b.label(&alloc::format!(
                        "{}.{:02}% used",
                        percent / 100,
                        percent % 100
                    ));
                    b.progress(percent as f32 / 10000.0);
                }
                if let Some(reset) = &usage.next_reset {
                    b.label(&alloc::format!("Resets {reset}")).dim();
                }
            });
        }
        b.row().spacing(10).children(|b| {
            pill(
                b,
                "Manage billing",
                128,
                Msg::OpenAccountPage(AccountPage::Billing),
                state.authenticated,
            );
            pill(
                b,
                "View usage",
                110,
                Msg::OpenAccountPage(AccountPage::Usage),
                state.authenticated,
            );
        });
    });
}

fn identity(b: &mut Builder<'_, Msg>, name: &str, email: &str) {
    b.column().fill().spacing(3).children(|b| {
        b.label(if name.is_empty() { email } else { name });
        if !email.is_empty() && !name.is_empty() {
            b.label(email).dim();
        }
    });
}

/// Shared capsule buttons keep account actions aligned with native Grok controls.
fn pill(b: &mut Builder<'_, Msg>, text: &str, width: i32, message: Msg, enabled: bool) -> WidgetId {
    b.button(text)
        .style(ButtonStyle::Capsule)
        .size(width, 32)
        .enabled(enabled)
        .on_click(message)
        .id()
}

pub(crate) fn initials(name: &str, email: &str) -> String {
    let value = if name.trim().is_empty() { email } else { name };
    let mut result = String::new();
    for word in value.split_whitespace().take(2) {
        if let Some(letter) = word.chars().next() {
            result.extend(letter.to_uppercase());
        }
    }
    if result.is_empty() {
        result.push('?');
    }
    result
}

#[cfg(test)]
mod tests {
    use super::initials;

    #[test]
    fn initials_handle_names_email_and_missing_identity() {
        assert_eq!(initials("Avery Brooks", "a@example.test"), "AB");
        assert_eq!(initials("", "avery@example.test"), "A");
        assert_eq!(initials("  Élodie   Martin ", ""), "ÉM");
        assert_eq!(initials("", ""), "?");
    }
}
