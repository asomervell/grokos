use super::*;

impl Mailbox {
    pub(super) fn select(&mut self, selected: Option<(String, String)>) {
        if self.selected == selected {
            return;
        }
        self.selected = selected;
        self.checkpoint = None;
        self.default_cursor_rejected = false;
        self.change_scope();
        self.watermark = None;
        self.last_activity_ms = None;
        self.last_failure = None;
        self.updates.transcript = false;
        self.updates.reset_transcript = false;
        self.updates.clear_live_replies = false;
        self.updates.inline_replies.clear();
        self.updates.turn = None;
    }

    pub(super) fn checkpoint(&mut self, generation: u64, updated_through: u64) {
        let Some((_, session)) = &self.selected else {
            return;
        };
        if let Some((current, after)) = &mut self.checkpoint
            && (*current == generation || generation == 0)
        {
            *after = (*after).max(updated_through);
            return;
        }
        if generation == 0 && session.is_empty() {
            if !self.default_cursor_allowed || self.default_cursor_rejected || updated_through == 0
            {
                return;
            }
            self.updates.default_cursor_trials =
                self.updates.default_cursor_trials.saturating_add(1);
        }
        self.checkpoint = Some((generation, updated_through));
        self.change_scope();
    }

    pub(super) fn allow_default_cursor(&mut self, allowed: bool) {
        if !allowed && self.uses_default_cursor() {
            self.checkpoint = None;
            self.change_scope();
        }
        self.default_cursor_allowed = allowed;
    }

    pub(super) fn uses_default_cursor(&self) -> bool {
        self.selected
            .as_ref()
            .is_some_and(|(_, session)| session.is_empty())
            && self
                .checkpoint
                .is_some_and(|(generation, _)| generation == 0)
    }

    pub(super) fn reject_default_cursor(&mut self) {
        self.checkpoint = None;
        self.default_cursor_rejected = true;
        self.updates.default_cursor_rejections =
            self.updates.default_cursor_rejections.saturating_add(1);
        self.change_scope();
    }

    fn change_scope(&mut self) {
        self.scope_epoch = self.scope_epoch.wrapping_add(1);
        self.cancel_connection();
    }

    pub(super) fn cancel_connection(&mut self) {
        if let Some(socket) = self.active_socket.take() {
            let _ = socket.shutdown(Shutdown::Both);
        }
    }

    pub(super) fn has_scope(&self, epoch: u64) -> bool {
        !self.stopped && self.scope_epoch == epoch
    }

    pub(super) fn subscription(&self) -> (u64, Value, bool) {
        let cursor = self.selected.as_ref().zip(self.checkpoint).map(|((agent, session), (generation, after))| {
            let mut value = json!({"agentId":agent,"generation":generation,"afterUpdatedSeq":after.to_string()});
            if !session.is_empty() {
                value["sessionId"] = json!(session);
            }
            value
        });
        let scoped = cursor.is_some();
        let cursors = cursor.into_iter().collect::<Vec<_>>();
        (
            self.scope_epoch,
            json!({"cursors":cursors,"includeUnlistedAgents":true,"inlineBodyMaxBytes":256 * 1024}),
            scoped,
        )
    }
}
