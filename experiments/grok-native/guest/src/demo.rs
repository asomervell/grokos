//! Explicit, offline demonstration account. No credentials, service calls, or saved history.

use alloc::{collections::BTreeMap, format, string::String, vec, vec::Vec};

use crate::{
    account::{AccountIdentity, AccountSettings, AccountUsage, LinkedAccount},
    activity::{BotActivity, BotRoutine},
    model::{AppState, BotAvatar, Command, Conversation, Message, TurnState},
    roster_settings::{self, SidebarSection, SidebarSettings},
};

const START_MS: u64 = 1_796_402_400_000;
const MAX_HISTORY: usize = 100;

/// Deliberately exact: production launches do not infer demonstration mode.
pub fn requested<'a>(mut args: impl Iterator<Item = &'a str>) -> bool {
    matches!(args.next(), Some("grok-demo" | "/bin/grok-demo"))
        || args.any(|arg| matches!(arg, "--demo" | "grok-demo"))
}

pub(crate) struct DemoAccount {
    histories: BTreeMap<String, Vec<Message>>,
    stream: Option<Reply>,
    sequence: u64,
}

struct Reply {
    conversation: String,
    text: String,
    offset: usize,
}

pub(crate) struct Effect {
    pub clear_composer: Option<String>,
}

impl DemoAccount {
    pub(crate) fn new() -> (Self, AppState) {
        let bots = [
            (
                "chief",
                "Chief",
                "sphere",
                "black",
                "Your week is clear. Two decisions need a look.",
            ),
            (
                "sam",
                "Sam",
                "wedge",
                "brown",
                "The studio launch is on track for Monday.",
            ),
            (
                "rando",
                "Rando",
                "square",
                "violet",
                "A tiny idea for a better afternoon.",
            ),
            (
                "sketch",
                "Sketch",
                "cloud",
                "green",
                "Three directions for the new field guide.",
            ),
            (
                "pixel",
                "Pixel",
                "rounded",
                "cyan",
                "The Paper palette is ready to review.",
            ),
            (
                "atlas",
                "Atlas",
                "capsule",
                "blue",
                "All checks passed. Preview is ready.",
            ),
            (
                "scout",
                "Scout",
                "pebble",
                "orange",
                "Found two quiet spots for the weekend.",
            ),
            (
                "garden",
                "Garden",
                "cloud",
                "green",
                "A good morning for the winter seedlings.",
            ),
            (
                "notes",
                "Notes",
                "wedge",
                "magenta",
                "The workshop notes are organized.",
            ),
        ];
        let conversations: Vec<_> = bots
            .into_iter()
            .map(|(slug, title, shape, color, preview)| Conversation {
                id: id(slug),
                title: title.into(),
                avatar: BotAvatar {
                    shape: Some(shape.into()),
                    color: Some(color.into()),
                },
                preview: Some(preview.into()),
                ..Default::default()
            })
            .collect();
        let histories = conversations
            .iter()
            .map(|bot| {
                let messages = if bot.title == "Sam" {
                    sam_messages()
                } else {
                    vec![message(
                        1,
                        "assistant",
                        bot.preview.as_deref().unwrap_or("Ready when you are."),
                        START_MS,
                    )]
                };
                (bot.id.clone(), messages)
            })
            .collect();
        let mut account = Self {
            histories,
            stream: None,
            sequence: 20,
        };
        let mut state = AppState {
            authenticated: true,
            demo: true,
            account: Some(account_settings()),
            saved_accounts: account_settings().linked_accounts,
            conversations,
            sidebar: Some(SidebarSettings {
                pinned_agent_ids: vec!["demo-chief".into(), "demo-sam".into(), "demo-rando".into()],
                sections: vec![
                    section("studio", "STUDIO", &["sketch", "pixel"]),
                    section("build", "BUILD", &["atlas"]),
                    section("everyday", "EVERYDAY", &["scout", "garden", "notes"]),
                ],
            }),
            ..Default::default()
        };
        account
            .select(&mut state, id("sam"), 0)
            .expect("demo Sam exists");
        (account, state)
    }

    pub(crate) fn streaming(&self) -> bool {
        self.stream.is_some()
    }

    pub(crate) fn handle(
        &mut self,
        state: &mut AppState,
        command: Command,
    ) -> Result<Effect, String> {
        let mut effect = Effect {
            clear_composer: None,
        };
        if !state.authenticated
            && !matches!(
                command,
                Command::Login
                    | Command::AddAccount
                    | Command::SignOut
                    | Command::SwitchAccount { .. }
                    | Command::RemoveAccount { .. }
                    | Command::CancelAccountLogin
            )
        {
            return Err("Sign in to the demo account".into());
        }
        match command {
            Command::Login => {
                (*self, *state) = Self::new();
            }
            Command::LoadAccount => {
                state.account_error.clear();
                state.account_loading = false;
            }
            Command::CancelAccountLogin | Command::OpenAccountPage(_) => {}
            Command::AddAccount => {
                let index = state.saved_accounts.len() + 1;
                state.saved_accounts.push(LinkedAccount {
                    id: format!("demo-account-{index}"),
                    name: format!("Studio Member {index}"),
                    email: format!("member{index}@example.invalid"),
                    current: false,
                    team: Some("Studio".into()),
                });
                if let Some(account) = &mut state.account {
                    account.linked_accounts = state.saved_accounts.clone();
                }
            }
            Command::SwitchAccount { id: account_id } => {
                let selected = state
                    .saved_accounts
                    .iter()
                    .find(|account| account.id == account_id)
                    .cloned()
                    .ok_or("Choose a saved account.")?;
                if !state.authenticated {
                    let saved = state.saved_accounts.clone();
                    let generation = state.account_generation;
                    (*self, *state) = Self::new();
                    state.saved_accounts = saved;
                    state.account_generation = generation;
                }
                for account in &mut state.saved_accounts {
                    account.current = account.id == account_id;
                }
                state.account = Some(AccountSettings {
                    identity: AccountIdentity {
                        id: selected.id,
                        name: selected.name,
                        email: selected.email,
                        team: selected.team,
                    },
                    linked_accounts: state.saved_accounts.clone(),
                    ..account_settings()
                });
                state.authenticated = true;
                state.account_generation = state.account_generation.saturating_add(1);
            }
            Command::RemoveAccount { id } => {
                if state
                    .saved_accounts
                    .iter()
                    .any(|account| account.id == id && account.current)
                {
                    return Err("Sign out to remove the current account.".into());
                }
                state.saved_accounts.retain(|account| account.id != id);
                if let Some(account) = &mut state.account {
                    account.linked_accounts = state.saved_accounts.clone();
                }
            }
            Command::UpdateAccountName { name } => {
                if name.trim().is_empty() || name.len() > 256 || name.chars().any(char::is_control)
                {
                    return Err("Enter a valid account name.".into());
                }
                if let Some(account) = &mut state.account {
                    account.identity.name = name.trim().into();
                    for linked in &mut state.saved_accounts {
                        if linked.current {
                            linked.name = name.trim().into();
                        }
                    }
                    account.linked_accounts = state.saved_accounts.clone();
                }
            }
            Command::SignOut => {
                let saved_accounts = state
                    .saved_accounts
                    .iter()
                    .filter(|account| !account.current)
                    .cloned()
                    .collect();
                let generation = state.account_generation.saturating_add(1);
                let (fresh, _) = Self::new();
                *self = fresh;
                *state = AppState {
                    demo: true,
                    saved_accounts,
                    account_generation: generation,
                    ..Default::default()
                };
            }
            Command::SelectConversation { id, request_id } => self.select(state, id, request_id)?,
            Command::LoadActivity { id } => {
                if state.selected_conversation.as_ref() == Some(&id) {
                    state.activity = Some(activity(&id));
                }
            }
            Command::OrganizeSidebar(change) => {
                self.sequence += 1;
                state.sidebar = Some(roster_settings::apply_change(
                    state
                        .sidebar
                        .as_ref()
                        .ok_or("Sign in to the demo account")?,
                    change,
                    Some(format!("demo-group-{}", self.sequence)),
                )?);
            }
            Command::Send { text } => {
                if self.stream.is_some() {
                    return Err("Wait for the current reply to finish".into());
                }
                if text.trim().is_empty() || text.chars().count() > 16_384 {
                    return Err("Enter a shorter message".into());
                }
                let conversation = state
                    .selected_conversation
                    .clone()
                    .ok_or("Choose a conversation")?;
                let rows = self
                    .histories
                    .get_mut(&conversation)
                    .ok_or("Choose a demo conversation")?;
                self.sequence += 2;
                rows.push(message(
                    self.sequence,
                    "user",
                    text.trim(),
                    START_MS + self.sequence * 60_000,
                ));
                let mut reply = message(
                    self.sequence + 1,
                    "assistant",
                    "",
                    START_MS + self.sequence * 60_000 + 1_000,
                );
                reply.streaming = true;
                rows.push(reply);
                if rows.len() > MAX_HISTORY {
                    rows.drain(..rows.len() - MAX_HISTORY);
                }
                self.stream = Some(Reply {
                    conversation: conversation.clone(),
                    text: response(&text),
                    offset: 0,
                });
                state.messages = rows.clone();
                state.turn = Some(TurnState::Composing);
                effect.clear_composer = Some(conversation);
            }
            Command::Upload { .. } | Command::Download { .. } => {
                return Err("Files are unavailable in the offline demo".into());
            }
            Command::RemovePendingAttachment { .. } => state.pending_attachments.clear(),
            Command::SavePreferences { .. } | Command::CloseAfterPending => {}
        }
        Ok(effect)
    }

    fn select(&mut self, state: &mut AppState, id: String, request: u64) -> Result<(), String> {
        state.messages = self
            .histories
            .get(&id)
            .ok_or("Choose a demo conversation")?
            .clone();
        state.activity = Some(activity(&id));
        state.turn = self
            .stream
            .as_ref()
            .filter(|reply| reply.conversation == id)
            .map(|_| TurnState::Composing);
        state.selected_conversation = Some(id);
        state.selection_request = request;
        state.transcript_loaded = true;
        state.attachments.clear();
        state.pending_attachments.clear();
        state.status.clear();
        Ok(())
    }

    /// Reveal one complete word per tick, while keeping the selected conversation independent.
    pub(crate) fn tick(&mut self, state: &mut AppState) -> bool {
        let Some(reply) = &mut self.stream else {
            return false;
        };
        let remaining = &reply.text[reply.offset..];
        reply.offset += remaining
            .find(' ')
            .map_or(remaining.len(), |position| position + 1);
        let finished = reply.offset == reply.text.len();
        let rows = self
            .histories
            .get_mut(&reply.conversation)
            .expect("stream belongs to a demo conversation");
        let row = rows.last_mut().expect("stream has an assistant row");
        row.text = reply.text[..reply.offset].into();
        row.streaming = !finished;
        if let Some(bot) = state
            .conversations
            .iter_mut()
            .find(|bot| bot.id == reply.conversation)
        {
            bot.preview = Some(
                row.text
                    .lines()
                    .next()
                    .unwrap_or("")
                    .trim_start_matches('#')
                    .trim()
                    .into(),
            );
        }
        if state.selected_conversation.as_ref() == Some(&reply.conversation) {
            state.messages = rows.clone();
            state.turn = (!finished).then_some(TurnState::Composing);
        }
        if finished {
            self.stream = None;
        }
        true
    }
}

fn id(slug: &str) -> String {
    format!("[\"demo-{slug}\",\"offline\"]")
}
fn section(slug: &str, name: &str, bots: &[&str]) -> SidebarSection {
    SidebarSection {
        id: format!("demo-{slug}"),
        name: name.into(),
        agent_ids: bots.iter().map(|bot| format!("demo-{bot}")).collect(),
    }
}
fn message(sequence: u64, role: &str, text: &str, timestamp: u64) -> Message {
    Message {
        sequence: Some(sequence),
        role: role.into(),
        text: text.into(),
        timestamp_ms: Some(timestamp),
        ..Default::default()
    }
}
fn activity(conversation: &str) -> BotActivity {
    BotActivity {
        conversation_id: conversation.into(),
        routines: Some(vec![
            BotRoutine {
                name: "Morning studio briefing".into(),
                trigger: Some("Weekdays at 8:30 AM".into()),
                enabled: true,
            },
            BotRoutine {
                name: "Friday wrap-up".into(),
                trigger: Some("Every Friday at 4:00 PM".into()),
                enabled: true,
            },
        ]),
    }
}
fn sam_messages() -> Vec<Message> {
    vec![
        message(
            1,
            "assistant",
            "## A quieter week\n\n• The field guide is ready for its final review. The new illustrations and the Paper cover are in place.\n\n• The greenhouse workshop has twelve seats reserved. Materials arrive Friday, with plenty of time for a practice run.",
            START_MS - 86_400_000,
        ),
        message(
            2,
            "user",
            "What should we focus on before the studio launch?",
            START_MS,
        ),
        message(
            3,
            "assistant",
            "## Studio launch\n\n• Make the first five minutes feel effortless. The welcome note, sample project, and quick-start guide are ready. I’d give the walkthrough one final pass on a fresh account.\n\n• Keep the visual language consistent. Stone for focused work, Paper for a lighter workspace. The illustrations now use the same soft corners and warm neutrals throughout.\n\n• Leave room for feedback. The first workshop is deliberately small. We can collect a few thoughtful notes before opening the next group.\n\nEverything else is in a good place for Monday.",
            START_MS + 120_000,
        ),
        message(
            4,
            "user",
            "Perfect. Keep an eye on the details.",
            START_MS + 900_000,
        ),
        message(
            5,
            "assistant",
            "Already on it. I’ll bring you the next useful update, and keep the rest quiet.",
            START_MS + 901_000,
        ),
    ]
}
fn response(text: &str) -> String {
    let lower = text.to_lowercase();
    if lower.contains("demo") || lower.contains("offline") {
        "This is an offline demo account. These conversations are fictional, and everything you change here stays in memory. You can switch bots, organize groups, try Stone and Paper, and watch this reply appear word by word.".into()
    } else if lower.contains("plan") || lower.contains("launch") || lower.contains("next") {
        "Here’s a simple plan for the next step:\n\n• Give the welcome flow one fresh-account walkthrough.\n• Review the field guide in both Stone and Paper.\n• Leave the afternoon open for the first round of workshop feedback.\n\nThe launch can stay small, calm, and ready for Monday.".into()
    } else {
        "Got it. I’ll keep the studio plan focused: finish the small details, make the first experience feel effortless, and bring you a clear update when there’s something useful to review.\n\nFor now, the field guide and the workshop are both in a good place.".into()
    }
}

fn account_settings() -> AccountSettings {
    let primary = LinkedAccount {
        id: "demo-account-avery".into(),
        name: "Avery Rowan".into(),
        email: "avery@example.invalid".into(),
        current: true,
        team: Some("Studio".into()),
    };
    let secondary = LinkedAccount {
        id: "demo-account-morgan".into(),
        name: "Morgan Vale".into(),
        email: "morgan@example.invalid".into(),
        current: false,
        team: Some("Studio".into()),
    };
    AccountSettings {
        identity: AccountIdentity {
            id: primary.id.clone(),
            name: primary.name.clone(),
            email: primary.email.clone(),
            team: primary.team.clone(),
        },
        linked_accounts: vec![primary, secondary],
        team_members: vec![AccountIdentity {
            id: "demo-team-member".into(),
            name: "Robin Ellis".into(),
            email: "robin@example.invalid".into(),
            team: Some("Studio".into()),
        }],
        usage: Some(AccountUsage {
            percent_hundredths: Some(2400),
            plan: Some("Demo".into()),
            next_reset: Some("2026-12-12T00:00:00Z".into()),
            has_available_usage: Some(true),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_demo_account_survives_sign_out_and_can_restore_full_roster() {
        let (mut demo, mut state) = DemoAccount::new();
        let other = state
            .saved_accounts
            .iter()
            .find(|account| !account.current)
            .unwrap()
            .id
            .clone();
        demo.handle(&mut state, Command::SignOut).unwrap();
        assert!(!state.authenticated);
        assert_eq!(state.saved_accounts.len(), 1);
        demo.handle(&mut state, Command::SwitchAccount { id: other.clone() })
            .unwrap();
        assert!(state.authenticated);
        assert_eq!(state.account.as_ref().unwrap().identity.id, other);
        assert!(!state.conversations.is_empty());
    }

    #[test]
    fn demo_requires_an_exact_explicit_process_argument() {
        assert!(!requested([].into_iter()));
        for args in [
            vec!["/bin/grok"],
            vec!["grok"],
            vec!["grok-demo-extra"],
            vec!["grok", "demo", "--demo=false"],
            vec!["/bin/grok", "--demo=false", "demo"],
            vec!["/bin/grok", "/bin/grok-demo"],
            vec!["/bin/grok-demo-extra"],
            vec!["/somewhere/grok-demo"],
        ] {
            assert!(!requested(args.into_iter()));
        }
        // vibe_rt::process::Command::new strips the path for argv[0].
        assert!(requested(["grok-demo"].into_iter()));
        assert!(requested(["grok-demo", "extra"].into_iter()));
        assert!(requested(["/bin/grok-demo"].into_iter()));
        assert!(requested(["/bin/grok", "--demo"].into_iter()));
        assert!(requested(["/bin/grok", "grok-demo"].into_iter()));
    }

    #[test]
    fn fictional_account_has_pins_groups_avatars_and_no_credentials() {
        let (_, state) = DemoAccount::new();
        assert!(state.demo && state.authenticated && state.transcript_loaded);
        assert_eq!(state.selected_conversation, Some(id("sam")));
        let sidebar = state.sidebar.unwrap();
        assert_eq!(sidebar.pinned_agent_ids.len(), 3);
        assert_eq!(sidebar.sections.len(), 3);
        assert!(
            state
                .conversations
                .iter()
                .all(|bot| bot.id.contains("demo-")
                    && bot.avatar.shape.is_some()
                    && bot.avatar.color.is_some()
                    && bot.preview.is_some())
        );
        assert!(state.messages.iter().all(|row| row.timestamp_ms.is_some()));
        assert!(
            state
                .activity
                .unwrap()
                .routines
                .unwrap()
                .iter()
                .all(|routine| routine.enabled)
        );
    }

    #[test]
    fn streamed_words_are_ordered_and_survive_switching_conversations() {
        let (mut demo, mut state) = DemoAccount::new();
        let effect = demo
            .handle(
                &mut state,
                Command::Send {
                    text: "What is the launch plan?".into(),
                },
            )
            .unwrap();
        assert_eq!(effect.clear_composer, Some(id("sam")));
        let mut previous = String::new();
        let mut ticks = 0;
        while demo.streaming() {
            assert!(demo.tick(&mut state));
            let row = state.messages.last().unwrap();
            assert!(row.text.starts_with(&previous));
            assert!(row.text.len() > previous.len());
            previous = row.text.clone();
            ticks += 1;
        }
        assert!(ticks > 20);
        assert!(!state.messages.last().unwrap().streaming);
        assert_eq!(state.turn, None);
        demo.handle(
            &mut state,
            Command::SelectConversation {
                id: id("chief"),
                request_id: 1,
            },
        )
        .unwrap();
        assert!(!state.messages.iter().any(|row| row.text == previous));
        demo.handle(
            &mut state,
            Command::SelectConversation {
                id: id("sam"),
                request_id: 2,
            },
        )
        .unwrap();
        assert_eq!(state.messages.last().unwrap().text, previous);
    }

    #[test]
    fn demo_sign_out_discards_user_text_and_never_transitions_to_real_auth() {
        let (mut demo, mut state) = DemoAccount::new();
        demo.handle(
            &mut state,
            Command::Send {
                text: "Private scratchpad marker".into(),
            },
        )
        .unwrap();
        demo.handle(&mut state, Command::SignOut).unwrap();
        assert!(state.demo && !state.authenticated);
        assert!(state.messages.is_empty() && state.conversations.is_empty());
        assert!(!demo.streaming());
        assert!(
            demo.handle(
                &mut state,
                Command::Send {
                    text: "Do not send".into()
                }
            )
            .is_err()
        );
        demo.handle(&mut state, Command::Login).unwrap();
        assert!(state.demo && state.authenticated);
        assert!(
            state
                .messages
                .iter()
                .all(|row| !row.text.contains("Private scratchpad marker"))
        );
    }

    #[test]
    fn group_changes_use_shared_validation_and_demo_rejects_file_io() {
        let (mut demo, mut state) = DemoAccount::new();
        demo.handle(
            &mut state,
            Command::OrganizeSidebar(roster_settings::SidebarChange::SetPinned {
                agent_id: "demo-pixel".into(),
                pinned: true,
            }),
        )
        .unwrap();
        assert!(
            state
                .sidebar
                .as_ref()
                .unwrap()
                .pinned_agent_ids
                .contains(&"demo-pixel".into())
        );
        assert!(
            demo.handle(
                &mut state,
                Command::Upload {
                    path: "/private/file".into()
                }
            )
            .is_err()
        );
    }
}
