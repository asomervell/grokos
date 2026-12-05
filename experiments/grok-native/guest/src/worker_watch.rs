use super::*;
use crate::{
    model::TurnState,
    watch::{InlineResult, Updates},
};

impl Worker {
    pub(super) fn apply_watch(&mut self, updates: Updates) {
        let disconnected = self.sync.stream_connected && updates.connected == Some(false);
        if updates.clear_live_replies {
            self.live_replies = LiveReplies::default();
        } else if updates.reset_transcript || disconnected {
            self.live_replies.reconnect();
        }
        if updates.reset_transcript || disconnected {
            self.revision = None;
            self.pending_transcript = None;
        }
        if updates.gateway_reset {
            self.live_replies.clear_gateway();
            self.revision = None;
            self.pending_transcript = None;
        }
        let mut inline_updates = 0;
        let mut interim_updates = 0;
        let mut revisions = 0;
        let mut deferred = 0;
        let mut superseded = 0;
        let (mut gateway_rows, mut gateway_interim, mut gateway_revisions) = (0, 0, 0);
        let mut gateway_final = false;
        for message in updates.gateway_rows {
            gateway_rows += 1;
            gateway_interim += u64::from(message.streaming);
            gateway_final |= !message.streaming;
            if let InlineResult::Applied { interim, revised } = self
                .live_replies
                .apply_gateway(message, &mut self.state.messages)
            {
                inline_updates += 1;
                interim_updates += u64::from(interim);
                revisions += u64::from(revised);
                gateway_revisions += u64::from(revised);
                self.reply_progress();
                self.collect_attachments();
                self.shared.when_idle(|| self.publish_state(false));
            }
        }
        for reply in updates.inline_replies {
            match self.live_replies.apply(reply, &mut self.state.messages) {
                InlineResult::Applied { interim, revised } => {
                    inline_updates += 1;
                    interim_updates += u64::from(interim);
                    revisions += u64::from(revised);
                    self.reply_progress();
                    self.collect_attachments();
                    self.shared.when_idle(|| self.publish_state(false));
                }
                InlineResult::Deferred => deferred += 1,
                InlineResult::Superseded => superseded += 1,
                InlineResult::Unchanged => {}
            }
        }
        {
            let mut public = self.public.lock();
            public.stream_connections = public
                .stream_connections
                .saturating_add(updates.connections);
            public.stream_scoped_connections = public
                .stream_scoped_connections
                .saturating_add(updates.scoped_connections);
            public.default_cursor_trials = public
                .default_cursor_trials
                .saturating_add(updates.default_cursor_trials);
            public.default_cursor_rejections = public
                .default_cursor_rejections
                .saturating_add(updates.default_cursor_rejections);
            public.stream_frames = public.stream_frames.saturating_add(updates.frames);
            public.stream_data_frames = public
                .stream_data_frames
                .saturating_add(updates.data_frames);
            public.stream_selected_frames = public
                .stream_selected_frames
                .saturating_add(updates.selected_frames);
            public.stream_failures = public.stream_failures.saturating_add(updates.failures);
            if let Some(error) = updates.last_error {
                public.stream_last_error = error;
            }
            public.reply_updates = public.reply_updates.saturating_add(updates.reply_updates);
            public.reply_bodies = public.reply_bodies.saturating_add(updates.reply_bodies);
            public.reply_replay_rows = public
                .reply_replay_rows
                .saturating_add(updates.reply_replay_rows);
            public.reply_inline_decoded = public
                .reply_inline_decoded
                .saturating_add(updates.reply_inline_decoded);
            public.reply_interim_rows = public
                .reply_interim_rows
                .saturating_add(updates.reply_interim_rows);
            public.reply_inline_deferred = public.reply_inline_deferred.saturating_add(deferred);
            public.reply_inline_superseded =
                public.reply_inline_superseded.saturating_add(superseded);
            public.reply_interim_updates =
                public.reply_interim_updates.saturating_add(interim_updates);
            public.reply_revisions = public.reply_revisions.saturating_add(revisions);
            public.inline_reply_updates =
                public.inline_reply_updates.saturating_add(inline_updates);
            public.turn_failures = public.turn_failures.saturating_add(updates.turn_failures);
            if let Some(status) = updates.gateway_status {
                public.gateway_status = status;
            }
            public.gateway_reply_rows = public.gateway_reply_rows.saturating_add(gateway_rows);
            public.gateway_interim_rows =
                public.gateway_interim_rows.saturating_add(gateway_interim);
            public.gateway_reply_revisions = public
                .gateway_reply_revisions
                .saturating_add(gateway_revisions);
            if let Some(connected) = updates.connected {
                public.stream_connected = connected;
            }
        }
        let now = Instant::now();
        if updates.roster {
            self.sync.roster.nudge(now, Duration::from_secs(2));
            self.sync.sidebar.nudge(now, Duration::from_secs(2));
        }
        if (updates.transcript
            || updates.gateway_reset
            || gateway_final
            || disconnected
            || deferred > 0)
            && self.state.selected_conversation.is_some()
        {
            self.sync.transcript.nudge(now, Duration::from_millis(600));
        }
        if let Some(connected) = updates.connected {
            self.sync.stream_connected = connected;
        }
        let was_failed = matches!(self.state.turn, Some(TurnState::Failed { .. }));
        let mut turn = updates.turn.unwrap_or_else(|| self.state.turn.clone());
        if !self.sync.stream_connected && !matches!(turn, Some(TurnState::Failed { .. })) {
            turn = None;
        }
        if turn.is_none() && was_failed {
            turn = self.state.turn.clone();
        }
        if self.state.turn != turn {
            self.state.turn = turn;
            self.shared
                .when_idle(|| self.publish_state(inline_updates == 0));
        }
    }
}
