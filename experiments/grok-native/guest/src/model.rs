//! UI-independent conversation values and bounded plain-text presentation.

extern crate alloc;

use alloc::{boxed::Box, string::String, vec::Vec};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Conversation {
    pub id: String,
    pub title: String,
    pub avatar: BotAvatar,
    pub preview: Option<String>,
    pub harness: BotHarness,
}

/// Backend family reported by the roster, without any account identifiers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BotHarness {
    #[default]
    Box,
    Temporal,
    Unsupported,
}

/// Shape and palette identifiers associated with a service bot profile.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BotAvatar {
    pub shape: Option<String>,
    pub color: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Attachment {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Message {
    pub sequence: Option<u64>,
    pub timestamp_ms: Option<u64>,
    /// The server marked this assistant body as incomplete.
    pub streaming: bool,
    pub role: String,
    pub text: String,
    pub attachments: Vec<Attachment>,
}

/// Server-reported state of the selected conversation's current turn.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TurnState {
    Working,
    Composing,
    Retrying,
    Failed { summary: String },
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AppState {
    pub authenticated: bool,
    pub account_generation: u64,
    pub account: Option<crate::account::AccountSettings>,
    pub saved_accounts: Vec<crate::account::LinkedAccount>,
    pub account_loading: bool,
    pub account_login_pending: bool,
    pub account_error: String,
    pub demo: bool,
    pub busy: bool,
    pub status: String,
    pub sync_error: String,
    pub turn: Option<TurnState>,
    pub sidebar: Option<crate::roster_settings::SidebarSettings>,
    pub conversations: Vec<Conversation>,
    pub selected_conversation: Option<String>,
    pub selection_request: u64,
    pub transcript_loaded: bool,
    pub messages: Vec<Message>,
    pub attachments: Vec<Attachment>,
    pub pending_attachments: Vec<Attachment>,
    pub activity: Option<crate::activity::BotActivity>,
}

#[derive(Clone, Debug)]
pub enum Command {
    Login,
    AddAccount,
    CancelAccountLogin,
    LoadAccount,
    SwitchAccount { id: String },
    RemoveAccount { id: String },
    UpdateAccountName { name: String },
    OpenAccountPage(crate::account::AccountPage),
    SignOut,
    OrganizeSidebar(crate::roster_settings::SidebarChange),
    SelectConversation { id: String, request_id: u64 },
    LoadActivity { id: String },
    SavePreferences { contents: String },
    CloseAfterPending,
    Send { text: String },
    Upload { path: String },
    RemovePendingAttachment { attachment_id: String },
    Download { attachment_id: String, path: String },
}

#[derive(Clone, Debug)]
pub enum Event {
    State(Box<AppState>),
    OpenLoginUrl(String),
    OpenExternalUrl(String),
    ClearComposer { conversation_id: String },
    PreferencesSaved { success: bool },
    ReadyToClose,
}

/// Keep native text layout bounded even when a conversation contains large files.
pub fn transcript(state: &AppState) -> String {
    const MAX_MESSAGES: usize = 200;
    const MAX_CHARS: usize = 262_144;
    let mut text = String::new();
    let mut remaining = MAX_CHARS;
    let start = state.messages.len().saturating_sub(MAX_MESSAGES);
    for message in &state.messages[start..] {
        let separator = if text.is_empty() { "" } else { "\n\n" };
        for part in [separator, &message.role, "\n", &message.text] {
            if append_visible(&mut text, part, &mut remaining) {
                return text;
            }
        }
        for attachment in &message.attachments {
            for part in ["\n", &attachment.name] {
                if append_visible(&mut text, part, &mut remaining) {
                    return text;
                }
            }
        }
    }
    text
}

fn append_visible(destination: &mut String, value: &str, remaining: &mut usize) -> bool {
    if let Some((offset, _)) = value.char_indices().nth(*remaining) {
        destination.push_str(&value[..offset]);
        destination.push_str("\n…");
        return true;
    }
    *remaining -= value.chars().count();
    destination.push_str(value);
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::{format, vec};

    #[test]
    fn transcript_preserves_roles_text_and_attachment_names() {
        let state = AppState {
            messages: vec![Message {
                sequence: None,
                timestamp_ms: None,
                streaming: false,
                role: "You".into(),
                text: "Hello".into(),
                attachments: vec![Attachment {
                    id: "file-1".into(),
                    name: "sample.txt".into(),
                }],
            }],
            ..AppState::default()
        };
        assert_eq!(transcript(&state), "You\nHello\nsample.txt");
    }

    #[test]
    fn transcript_limit_preserves_unicode_boundaries() {
        let state = AppState {
            messages: vec![Message {
                sequence: None,
                timestamp_ms: None,
                streaming: false,
                role: "Bot".into(),
                text: "🦀".repeat(262_154),
                attachments: vec![],
            }],
            ..AppState::default()
        };
        let text = transcript(&state);
        assert_eq!(text.chars().count(), 262_146);
        assert!(text.ends_with("\n…"));
    }

    #[test]
    fn transcript_keeps_latest_two_hundred_messages() {
        let state = AppState {
            messages: (0..201)
                .map(|index| Message {
                    sequence: None,
                    timestamp_ms: None,
                    streaming: false,
                    role: "You".into(),
                    text: format!("message-{index}"),
                    attachments: vec![],
                })
                .collect(),
            ..AppState::default()
        };
        let text = transcript(&state);
        assert!(text.starts_with("You\nmessage-1\n"));
        assert!(text.ends_with("message-200"));
    }
}
