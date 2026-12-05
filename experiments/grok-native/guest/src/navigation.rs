//! Bounded conversation snapshots for immediate local navigation.

use alloc::{collections::VecDeque, string::String, vec::Vec};

use crate::{Attachment, Message, activity::BotActivity, model::AppState};

const MAX_VIEWS: usize = 8;
const MAX_TEXT_BYTES: usize = 1024 * 1024;

struct Snapshot {
    id: String,
    messages: Vec<Message>,
    attachments: Vec<Attachment>,
    activity: Option<BotActivity>,
}

impl Snapshot {
    fn bytes(&self) -> usize {
        self.messages.iter().map(|message| message.text.len()).sum()
    }
}

#[derive(Default)]
pub(crate) struct Navigation {
    views: VecDeque<Snapshot>,
    pending: Option<(String, u64)>,
    request: u64,
    account_generation: u64,
}

impl Navigation {
    pub(crate) fn next_request(&self) -> u64 {
        self.request.saturating_add(1)
    }

    pub(crate) fn pending(&self) -> bool {
        self.pending.is_some()
    }

    fn remember(&mut self, state: &AppState) {
        let Some(id) = &state.selected_conversation else {
            return;
        };
        if !state.transcript_loaded {
            return;
        }
        self.views.retain(|view| view.id != *id);
        self.views.push_back(Snapshot {
            id: id.clone(),
            messages: state.messages.clone(),
            attachments: state.attachments.clone(),
            activity: state.activity.clone(),
        });
        while self.views.len() > MAX_VIEWS
            || self.views.iter().map(Snapshot::bytes).sum::<usize>() > MAX_TEXT_BYTES
        {
            self.views.pop_front();
        }
    }

    fn restore(&self, state: &mut AppState) {
        let Some(view) = self
            .views
            .iter()
            .find(|view| Some(&view.id) == state.selected_conversation.as_ref())
        else {
            return;
        };
        state.messages = view.messages.clone();
        state.attachments = view.attachments.clone();
        if state.activity.is_none() {
            state.activity = view.activity.clone();
        }
        state.transcript_loaded = true;
    }

    /// Produces the next screen without waiting for the worker or a service read.
    pub(crate) fn select(&mut self, current: &AppState, id: String) -> AppState {
        self.remember(current);
        let mut next = current.clone();
        next.selected_conversation = Some(id.clone());
        next.messages.clear();
        next.attachments.clear();
        next.pending_attachments.clear();
        next.activity = None;
        next.turn = None;
        next.status.clear();
        next.sync_error.clear();
        next.busy = false;
        next.transcript_loaded = false;
        self.restore(&mut next);
        self.request = self.next_request();
        next.selection_request = self.request;
        self.pending = Some((id, self.request));
        next
    }

    /// Old in-flight reads may warm the cache but cannot take over a newer screen.
    pub(crate) fn accept(&mut self, mut incoming: AppState) -> Option<AppState> {
        if self.account_generation != incoming.account_generation {
            self.account_generation = incoming.account_generation;
            self.pending = None;
            self.views.clear();
            self.request = 0;
        }
        if !incoming.authenticated {
            self.pending = None;
            self.views.clear();
            return Some(incoming);
        }
        self.remember(&incoming);
        if let Some((id, request)) = &self.pending {
            if incoming.selection_request < *request
                && incoming.conversations.iter().any(|bot| &bot.id == id)
            {
                return None;
            }
            self.pending = None;
        }
        self.request = self.request.max(incoming.selection_request);
        if !incoming.transcript_loaded {
            self.restore(&mut incoming);
        }
        Some(incoming)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Conversation;
    use alloc::vec;

    fn state(id: &str, text: &str) -> AppState {
        AppState {
            authenticated: true,
            selected_conversation: Some(id.into()),
            transcript_loaded: true,
            conversations: ["a", "b", "c"]
                .into_iter()
                .map(|id| Conversation {
                    id: id.into(),
                    ..Default::default()
                })
                .collect(),
            messages: vec![Message {
                text: text.into(),
                ..Default::default()
            }],
            ..Default::default()
        }
    }

    #[test]
    fn switching_accounts_cannot_restore_same_id_from_previous_account() {
        let mut navigation = Navigation::default();
        let old = state("a", "old account private content");
        navigation.accept(old.clone()).unwrap();
        let mut fresh = state("a", "");
        fresh.account_generation = 1;
        fresh.messages.clear();
        fresh.transcript_loaded = false;
        let visible = navigation.accept(fresh).unwrap();
        assert!(visible.messages.is_empty());
        assert!(!visible.transcript_loaded);
    }

    #[test]
    fn switching_is_local_and_late_reads_cannot_restore_the_previous_screen() {
        let mut navigation = Navigation::default();
        let a = state("a", "cached a");
        let b = navigation.select(&a, "b".into());
        assert_eq!(b.selected_conversation.as_deref(), Some("b"));
        assert!(b.messages.is_empty());
        assert!(!b.busy);
        assert!(navigation.accept(a.clone()).is_none());
        let mut incoming = state("b", "cached b");
        incoming.selection_request = b.selection_request;
        let b = navigation.accept(incoming).expect("selected read");
        let a = navigation.select(&b, "a".into());
        assert_eq!(a.messages[0].text, "cached a");
        let mut acknowledgment = a.clone();
        acknowledgment.messages.clear();
        acknowledgment.transcript_loaded = false;
        let visible = navigation
            .accept(acknowledgment)
            .expect("selected acknowledgment");
        assert_eq!(visible.messages[0].text, "cached a");
        assert!(!navigation.pending());
        let mut fresh = state("a", "fresh a");
        fresh.selection_request = a.selection_request;
        assert!(navigation.accept(fresh).is_some());
    }

    #[test]
    fn rapid_navigation_honors_the_latest_target_and_bounds_retained_text() {
        let mut navigation = Navigation::default();
        let b = navigation.select(&state("a", "one"), "b".into());
        let c = navigation.select(&b, "c".into());
        assert!(navigation.accept(state("b", "two")).is_none());
        let mut fresh = state("c", "three");
        fresh.selection_request = c.selection_request;
        assert!(navigation.accept(fresh).is_some());
        navigation.remember(&state("a", &"x".repeat(MAX_TEXT_BYTES + 1)));
        assert!(navigation.views.iter().map(Snapshot::bytes).sum::<usize>() <= MAX_TEXT_BYTES);
    }
    #[test]
    fn returning_to_the_same_bot_does_not_accept_an_old_acknowledgment() {
        let mut navigation = Navigation::default();
        let original = state("a", "cached a");
        let b = navigation.select(&original, "b".into());
        let a = navigation.select(&b, "a".into());
        assert!(navigation.accept(original).is_none());
        assert!(navigation.accept(b).is_none());
        assert!(navigation.pending());
        assert!(navigation.accept(a).is_some());
        assert!(!navigation.pending());
    }
    #[test]
    fn sign_out_discards_cached_transcripts_before_another_login() {
        let mut navigation = Navigation::default();
        let old = state("a", "private old account message");
        navigation.select(&old, "b".into());
        assert!(!navigation.views.is_empty());
        navigation.accept(AppState::default()).unwrap();
        assert!(navigation.views.is_empty());
        assert!(!navigation.pending());
        let mut new_account = state("a", "");
        new_account.messages.clear();
        new_account.transcript_loaded = false;
        let visible = navigation.accept(new_account).unwrap();
        assert!(visible.messages.is_empty());
        assert!(!visible.transcript_loaded);
    }
}
