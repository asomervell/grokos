//! Native Connect server-stream subscriptions for transcript changes and turn activity.

use alloc::{
    string::{String, ToString},
    sync::Arc,
    vec::Vec,
};
use serde_json::{Value, json};
use vibe_rt::{
    channel::Channel,
    net::{Shutdown, TcpStream},
    sync::Mutex,
    thread,
    time::{Duration, Instant},
};

use crate::{
    auth::Client,
    conversations::inline_reply,
    gateway::{Gateway, Update as GatewayUpdate},
    model::{Message, TurnState},
    transport::{WatchEnvelope, WatchError},
};

const FIRST_RETRY: Duration = Duration::from_secs(1);
const MAX_RETRY: Duration = Duration::from_secs(60);
const FRAME_TIMEOUT: Duration = Duration::from_secs(75);
const MAX_INLINE_REPLIES: usize = 4;
const MAX_STREAM_REVISIONS: usize = 16;
const MAX_VISIBLE_REPLIES: usize = 104;

#[derive(Debug)]
pub(crate) struct InlineReply {
    generation: u64,
    sequence: u64,
    stamp: u64,
    message: Message,
}

#[derive(Default)]
pub(crate) struct LiveReplies {
    snapshot: Option<(u64, u64)>,
    pending: Vec<InlineReply>,
    gateway_pending: Vec<Message>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum InlineResult {
    Applied { interim: bool, revised: bool },
    Deferred,
    Superseded,
    Unchanged,
}

impl LiveReplies {
    pub(crate) fn apply_gateway(
        &mut self,
        message: Message,
        messages: &mut Vec<Message>,
    ) -> InlineResult {
        let Some(sequence) = message.sequence else {
            return InlineResult::Unchanged;
        };
        let existing = messages.iter().find(|row| row.sequence == Some(sequence));
        if message.streaming && existing.is_some_and(|row| !row.streaming) {
            return InlineResult::Superseded;
        }
        let revised = existing.is_some_and(|row| row.text != message.text);
        let interim = message.streaming;
        if !display_reply(&message, sequence, messages) {
            return InlineResult::Unchanged;
        }
        if self.gateway_pending.len() >= MAX_INLINE_REPLIES {
            self.gateway_pending.remove(0);
        }
        self.gateway_pending
            .retain(|row| row.sequence != Some(sequence));
        self.gateway_pending.push(message);
        InlineResult::Applied { interim, revised }
    }

    pub(crate) fn clear_gateway(&mut self) {
        self.gateway_pending.clear();
    }

    pub(crate) fn reconnect(&mut self) {
        // A transport restart is not a deletion or a generation reset. Keep the
        // last known generation (zero wire generations inherit it) and pending
        // bodies until an authoritative row or an explicit clear replaces them.
    }

    pub(crate) fn apply(
        &mut self,
        mut reply: InlineReply,
        messages: &mut Vec<Message>,
    ) -> InlineResult {
        if reply.message.streaming
            && self
                .gateway_pending
                .iter()
                .any(|row| row.sequence == Some(reply.sequence))
        {
            return InlineResult::Superseded;
        }
        let Some((generation, updated_through)) = self.snapshot else {
            retain_reply(&mut self.pending, reply);
            return InlineResult::Deferred;
        };
        // The coordinator treats a zero wire generation as an omitted generation.
        if reply.generation == 0 {
            reply.generation = generation;
        }
        if generation != reply.generation {
            if reply.generation > generation {
                retain_reply(&mut self.pending, reply);
                return InlineResult::Deferred;
            }
            return InlineResult::Superseded;
        }
        if updated_through >= reply.stamp {
            return InlineResult::Superseded;
        }
        match self
            .pending
            .iter()
            .find(|row| row.sequence == reply.sequence)
        {
            Some(row) if row.stamp >= reply.stamp => return InlineResult::Superseded,
            None if self.pending.len() >= MAX_INLINE_REPLIES => return InlineResult::Deferred,
            _ => {}
        }
        let revised = messages
            .iter()
            .find(|row| row.sequence == Some(reply.sequence))
            .is_some_and(|row| row.text != reply.message.text);
        let interim = reply.message.streaming;
        let changed = display_reply(&reply.message, reply.sequence, messages);
        retain_reply(&mut self.pending, reply);
        if changed {
            InlineResult::Applied { interim, revised }
        } else {
            InlineResult::Unchanged
        }
    }

    #[cfg(test)]
    pub(crate) fn reconcile(
        &mut self,
        generation: u64,
        updated_through: u64,
        messages: &mut Vec<Message>,
    ) {
        let revisions: Vec<_> = messages
            .iter()
            .filter_map(|row| row.sequence.map(|seq| (seq, updated_through)))
            .collect();
        self.reconcile_snapshot(generation, updated_through, &revisions, messages);
    }

    pub(crate) fn reconcile_snapshot(
        &mut self,
        generation: u64,
        updated_through: u64,
        row_revisions: &[(u64, u64)],
        messages: &mut Vec<Message>,
    ) {
        let generation = if generation == 0 {
            self.snapshot.map_or(0, |(current, _)| current)
        } else {
            generation
        };
        self.snapshot = Some((generation, updated_through));
        for row in &mut self.pending {
            if row.generation == 0 {
                row.generation = generation;
            }
        }
        self.pending.retain(|row| {
            row.generation > generation
                || row.generation == generation
                    && !messages.iter().any(|message| {
                        message.sequence == Some(row.sequence)
                            && message.role == "assistant"
                            && (row.message.streaming || !message.streaming)
                            && (message == &row.message
                                || row_revisions
                                    .iter()
                                    .any(|&(seq, stamp)| seq == row.sequence && stamp >= row.stamp))
                    })
        });
        self.gateway_pending.retain(|draft| {
            !messages
                .iter()
                .any(|row| row.sequence == draft.sequence && !row.streaming)
        });
        for reply in &self.pending {
            if reply.generation == generation {
                display_reply(&reply.message, reply.sequence, messages);
            }
        }
        for draft in &self.gateway_pending {
            if let Some(sequence) = draft.sequence
                && !messages
                    .iter()
                    .any(|row| row.sequence == Some(sequence) && !row.streaming)
            {
                display_reply(draft, sequence, messages);
            }
        }
    }
}

fn display_reply(message: &Message, sequence: u64, messages: &mut Vec<Message>) -> bool {
    if let Some(current) = messages
        .iter_mut()
        .find(|row| row.sequence == Some(sequence))
    {
        if current.role != "assistant" || current == message {
            return false;
        }
        *current = message.clone();
        return true;
    }
    if messages
        .iter()
        .find_map(|row| row.sequence)
        .is_some_and(|oldest| oldest > sequence)
    {
        return false;
    }
    if messages.len() >= MAX_VISIBLE_REPLIES {
        messages.remove(0);
    }
    let index = messages
        .iter()
        .position(|row| row.sequence.is_some_and(|seq| seq > sequence))
        .unwrap_or(messages.len());
    messages.insert(index, message.clone());
    true
}

fn retain_reply(queue: &mut Vec<InlineReply>, reply: InlineReply) {
    queue.retain(|old| {
        old.generation != reply.generation
            || old.sequence != reply.sequence
            || old.stamp > reply.stamp
    });
    if queue
        .iter()
        .any(|old| old.generation == reply.generation && old.sequence == reply.sequence)
    {
        return;
    }
    if queue.len() >= MAX_INLINE_REPLIES {
        queue.remove(0);
    }
    queue.push(reply);
}

pub(crate) struct Watch {
    notifications: Channel,
    mailbox: Arc<Mutex<Mailbox>>,
    writer: Arc<Channel>,
    client: Arc<Client>,
    gateway: Option<Gateway>,
}

#[derive(Default)]
pub(crate) struct Updates {
    pub(crate) connected: Option<bool>,
    pub(crate) connections: u64,
    pub(crate) scoped_connections: u64,
    pub(crate) default_cursor_trials: u64,
    pub(crate) default_cursor_rejections: u64,
    pub(crate) frames: u64,
    pub(crate) data_frames: u64,
    pub(crate) selected_frames: u64,
    pub(crate) failures: u64,
    pub(crate) last_error: Option<String>,
    pub(crate) reply_updates: u64,
    pub(crate) reply_bodies: u64,
    pub(crate) reply_replay_rows: u64,
    pub(crate) reply_inline_decoded: u64,
    pub(crate) reply_interim_rows: u64,
    pub(crate) turn_failures: u64,
    pub(crate) transcript: bool,
    pub(crate) reset_transcript: bool,
    pub(crate) clear_live_replies: bool,
    pub(crate) inline_replies: Vec<InlineReply>,
    pub(crate) roster: bool,
    pub(crate) turn: Option<Option<TurnState>>,
    pub(crate) gateway_status: Option<&'static str>,
    pub(crate) gateway_reset: bool,
    pub(crate) gateway_rows: Vec<Message>,
}

#[derive(Default)]
struct Mailbox {
    selected: Option<(String, String)>,
    checkpoint: Option<(u64, u64)>,
    default_cursor_allowed: bool,
    default_cursor_rejected: bool,
    scope_epoch: u64,
    active_socket: Option<TcpStream>,
    gateway_epoch: u64,
    watermark: Option<(u64, u64)>,
    last_activity_ms: Option<u64>,
    last_failure: Option<(String, u64)>,
    updates: Updates,
    notified: bool,
    stopped: bool,
}

impl Watch {
    pub(crate) fn start(client: Arc<Client>) -> Option<Self> {
        let (notifications, writer) = Channel::create().ok()?;
        let writer = Arc::new(writer);
        let mailbox = Arc::new(Mutex::new(Mailbox::default()));
        let destination = mailbox.clone();
        let watcher_client = client.clone();
        let watcher_writer = writer.clone();
        thread::Builder::new()
            .stack_size(512 * 1024)
            .spawn(move || watch_loop(watcher_client, watcher_writer, destination))
            .ok()?;
        Some(Self {
            notifications,
            mailbox,
            writer,
            client,
            gateway: None,
        })
    }

    pub(crate) fn select(&self, id: Option<&str>, try_default_cursor: bool) {
        let mut state = self.mailbox.lock();
        state.select(id.and_then(|id| serde_json::from_str(id).ok()));
        state.allow_default_cursor(try_default_cursor);
    }

    pub(crate) fn select_gateway(&mut self, id: Option<&str>) {
        if self.gateway.as_ref().map(Gateway::id) == id {
            return;
        }
        self.gateway.take();
        let epoch = {
            let mut state = self.mailbox.lock();
            state.gateway_epoch = state.gateway_epoch.wrapping_add(1);
            state.updates.gateway_rows.clear();
            state.updates.gateway_reset = false;
            state.updates.gateway_status = Some(if id.is_some() { "connecting" } else { "" });
            state.gateway_epoch
        };
        if let Some(id) = id {
            let writer = self.writer.clone();
            let mailbox = self.mailbox.clone();
            self.gateway = Gateway::start(id.into(), self.client.clone(), move |update| {
                publish(&writer, &mailbox, |state| {
                    if state.gateway_epoch != epoch {
                        return;
                    }
                    match update {
                        GatewayUpdate::Status(status) => {
                            state.updates.gateway_status = Some(status)
                        }
                        GatewayUpdate::Reset => {
                            state.updates.gateway_reset = true;
                            state.updates.gateway_rows.clear();
                        }
                        GatewayUpdate::Reply(message) => {
                            if state.updates.gateway_rows.len() >= MAX_STREAM_REVISIONS {
                                state.updates.gateway_rows.remove(0);
                            }
                            state.updates.gateway_rows.push(message);
                        }
                    }
                });
            });
        }
    }

    pub(crate) fn checkpoint(&self, generation: u64, updated_through: u64) {
        self.mailbox.lock().checkpoint(generation, updated_through);
    }

    pub(crate) fn notifications(&self) -> &Channel {
        &self.notifications
    }

    pub(crate) fn take(&self) -> Updates {
        let _ = self.notifications.read(&mut Vec::new(), &mut Vec::new());
        let mut state = self.mailbox.lock();
        state.notified = false;
        core::mem::take(&mut state.updates)
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        let mut state = self.mailbox.lock();
        state.stopped = true;
        state.cancel_connection();
    }
}

fn watch_loop(client: Arc<Client>, writer: Arc<Channel>, mailbox: Arc<Mutex<Mailbox>>) {
    let mut retry = FIRST_RETRY;
    while !mailbox.lock().stopped {
        let (epoch, request, scoped) = mailbox.lock().subscription();
        let started = Instant::now();
        let outcome = watch_connection(&client, &writer, &mailbox, &request, epoch, scoped);
        let superseded = {
            let mut state = mailbox.lock();
            state.active_socket = None;
            if state.stopped {
                return;
            }
            if state.has_scope(epoch)
                && state.uses_default_cursor()
                && matches!(
                    &outcome,
                    Err(WatchError::Rejected
                        | WatchError::Http(400 | 403 | 404 | 409 | 412 | 422 | 501))
                )
            {
                state.reject_default_cursor();
            }
            state.scope_epoch != epoch
        };
        publish(&writer, &mailbox, |state| {
            state.updates.connected = Some(false);
            if !superseded && let Err(error) = outcome {
                state.updates.failures = state.updates.failures.saturating_add(1);
                state.updates.last_error = Some(error.summary());
            }
        });
        if superseded {
            retry = FIRST_RETRY;
            continue;
        }
        if started.elapsed() >= Duration::from_secs(30) {
            retry = FIRST_RETRY;
        }
        let next = Instant::after(retry);
        while Instant::now() < next && mailbox.lock().has_scope(epoch) {
            thread::sleep((next - Instant::now()).min(Duration::from_secs(1)));
        }
        retry = (retry * 2).min(MAX_RETRY);
    }
}

fn watch_connection(
    client: &Client,
    writer: &Channel,
    mailbox: &Mutex<Mailbox>,
    request: &Value,
    epoch: u64,
    scoped: bool,
) -> Result<(), WatchError> {
    let deadline = Instant::after(Duration::from_secs(6));
    let mut stream = client.watch_transcripts(request, deadline)?;
    {
        let mut state = mailbox.lock();
        if !state.has_scope(epoch) {
            return Ok(());
        }
        state.active_socket = stream.cancellation_socket();
    }
    while mailbox.lock().has_scope(epoch) {
        match stream.next(Instant::after(FRAME_TIMEOUT))? {
            WatchEnvelope::Message(frame) => {
                publish(writer, mailbox, |state| {
                    if state.has_scope(epoch) {
                        state.apply(&frame, scoped);
                    }
                });
            }
            WatchEnvelope::End => break,
        }
    }
    Ok(())
}

fn publish(writer: &Channel, mailbox: &Mutex<Mailbox>, update: impl FnOnce(&mut Mailbox)) {
    let mut state = mailbox.lock();
    if state.stopped {
        return;
    }
    update(&mut state);
    if !state.notified {
        state.notified = true;
        let _ = writer.write(&[1], &mut Vec::new());
    }
}

#[path = "watch_scope.rs"]
mod scope;

impl Mailbox {
    fn apply(&mut self, frame: &Value, scoped: bool) {
        self.updates.frames = self.updates.frames.saturating_add(1);
        if frame.get("connected").is_some_and(Value::is_object) {
            self.updates.connected = Some(true);
            self.updates.last_error = Some(String::new());
            self.updates.connections = self.updates.connections.saturating_add(1);
            if scoped {
                self.updates.scoped_connections = self.updates.scoped_connections.saturating_add(1);
            }
            self.updates.roster = true;
            self.updates.transcript |= self.selected.is_some();
            return;
        }
        if frame.get("heartbeat").is_some_and(Value::is_object) {
            return;
        }
        self.updates.data_frames = self.updates.data_frames.saturating_add(1);
        if frame.get("rosterChanged").is_some_and(Value::is_object) {
            self.updates.roster = true;
        } else if let Some(rows) = frame.get("rows").filter(|row| self.matches(row)) {
            self.note_selected_frame();
            self.apply_rows(rows);
        } else if ["cleared", "cursorTooOld"]
            .iter()
            .any(|key| frame.get(key).is_some_and(|item| self.matches(item)))
        {
            self.note_selected_frame();
            if self.uses_default_cursor()
                && scoped
                && frame
                    .get("cursorTooOld")
                    .is_some_and(|row| self.matches(row))
            {
                self.reject_default_cursor();
            }
            self.watermark = None;
            self.updates.transcript = true;
            self.updates.reset_transcript = true;
            self.updates.clear_live_replies |=
                frame.get("cleared").is_some_and(|item| self.matches(item));
            self.updates.inline_replies.clear();
        } else if let Some(failure) = frame.get("turnFailed").filter(|item| self.matches(item)) {
            self.note_selected_frame();
            self.apply_failure(failure);
        } else if let Some(states) = frame.get("agentState") {
            if let Some(activity) = array(states, "live").iter().find(|row| self.matches(row)) {
                self.note_selected_frame();
                self.apply_activity(activity);
            } else if states.get("snapshot").and_then(Value::as_bool) == Some(true) {
                self.set_activity(None);
            }
        }
    }

    fn note_selected_frame(&mut self) {
        self.updates.selected_frames = self.updates.selected_frames.saturating_add(1);
    }

    fn matches(&self, value: &Value) -> bool {
        self.selected.as_ref().is_some_and(|(agent, session)| {
            value.get("agentId").and_then(Value::as_str) == Some(agent.as_str())
                && value.get("sessionId").and_then(Value::as_str).unwrap_or("") == session
        })
    }

    fn apply_rows(&mut self, rows: &Value) {
        let entries = array(rows, "entries");
        let deletes = array(rows, "deletes");
        if entries.is_empty() && deletes.is_empty() {
            return;
        }
        let generation = number(rows.get("generation"))
            .filter(|generation| *generation > 0)
            .or_else(|| {
                self.watermark
                    .or(self.checkpoint)
                    .map(|(generation, _)| generation)
            })
            .unwrap_or_default();
        let previous = self
            .watermark
            .filter(|&(seen, _)| seen == generation)
            .map(|(_, seq)| seq);
        if self.watermark.is_some_and(|(seen, _)| seen > generation) {
            return;
        }
        let max = entries.iter().chain(deletes).filter_map(updated_seq).max();
        if previous.zip(max).is_some_and(|(last, max)| last >= max) {
            return;
        }
        if let Some(max) = max {
            self.watermark = Some((generation, max));
        }
        let replay = rows.get("replay").and_then(Value::as_bool) == Some(true);
        for entry in entries.iter().filter(|entry| {
            previous.is_none_or(|last| updated_seq(entry).is_some_and(|seq| seq > last))
        }) {
            if entry.get("entryKind").and_then(Value::as_str) == Some("send-message") {
                self.updates.reply_updates = self.updates.reply_updates.saturating_add(1);
                if replay {
                    self.updates.reply_replay_rows =
                        self.updates.reply_replay_rows.saturating_add(1);
                }
                if entry
                    .get("body")
                    .and_then(Value::as_str)
                    .is_some_and(|body| !body.is_empty())
                {
                    self.updates.reply_bodies = self.updates.reply_bodies.saturating_add(1);
                }
            }
        }
        if !deletes.is_empty() {
            self.updates.transcript = true;
            self.updates.reset_transcript = true;
            self.updates.clear_live_replies = true;
            self.updates.inline_replies.clear();
        } else {
            let needs_snapshot = self.decode_inline_rows(generation, previous, entries);
            self.updates.transcript |= needs_snapshot || replay;
        }
    }

    fn decode_inline_rows(
        &mut self,
        generation: u64,
        after: Option<u64>,
        entries: &[Value],
    ) -> bool {
        let Some((agent, session)) = &self.selected else {
            return true;
        };
        let mut needs_snapshot = false;
        let start = self.updates.inline_replies.len();
        for entry in entries.iter().filter(|entry| {
            after.is_none_or(|last| updated_seq(entry).is_some_and(|seq| seq > last))
        }) {
            if let Some(stamp) = number(entry.get("updatedSeq")).filter(|seq| *seq > 0)
                && let Some(message) = inline_reply(entry, agent, session)
                && let Some(sequence) = message.sequence
            {
                self.updates.reply_inline_decoded =
                    self.updates.reply_inline_decoded.saturating_add(1);
                if message.streaming {
                    self.updates.reply_interim_rows =
                        self.updates.reply_interim_rows.saturating_add(1);
                }
                needs_snapshot |= !message.streaming;
                self.updates.inline_replies.push(InlineReply {
                    generation,
                    sequence,
                    stamp,
                    message,
                });
            } else {
                needs_snapshot = true;
            }
        }
        self.updates.inline_replies[start..].sort_by_key(|row| row.stamp);
        let extra = self
            .updates
            .inline_replies
            .len()
            .saturating_sub(MAX_STREAM_REVISIONS);
        self.updates.inline_replies.drain(..extra);
        needs_snapshot || extra > 0
    }

    fn apply_failure(&mut self, failure: &Value) {
        let id: String = failure
            .get("turnId")
            .and_then(Value::as_str)
            .unwrap_or("")
            .chars()
            .take(256)
            .collect();
        let at = number(failure.get("failedAtMs")).unwrap_or_default();
        if (!id.is_empty() || at != 0)
            && self
                .last_failure
                .as_ref()
                .is_some_and(|(last, time)| last == &id && *time == at)
        {
            return;
        }
        self.last_failure = Some((id, at));
        let mut summary: String = failure
            .get("summary")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .chars()
            .filter(|ch| !ch.is_control())
            .take(240)
            .collect();
        if summary.is_empty() {
            summary = "Grok could not complete this reply.".into();
        }
        self.updates.turn_failures = self.updates.turn_failures.saturating_add(1);
        self.updates.turn = Some(Some(TurnState::Failed { summary }));
    }

    fn apply_activity(&mut self, live: &Value) {
        if let Some(at) = number(live.get("updatedAtMs")) {
            if self.last_activity_ms.is_some_and(|last| at <= last) {
                return;
            }
            self.last_activity_ms = Some(at);
        }
        let flag = |name| live.get(name).and_then(Value::as_bool) == Some(true);
        let activity = if flag("isRetrying") {
            Some(TurnState::Retrying)
        } else if flag("isComposingMessage") {
            Some(TurnState::Composing)
        } else if flag("isRunning") {
            Some(TurnState::Working)
        } else {
            None
        };
        self.set_activity(activity);
    }

    fn set_activity(&mut self, activity: Option<TurnState>) {
        if activity.is_some() || !matches!(self.updates.turn, Some(Some(TurnState::Failed { .. })))
        {
            self.updates.turn = Some(activity);
        }
    }
}

fn updated_seq(value: &Value) -> Option<u64> {
    number(value.get("updatedSeq")).or_else(|| number(value.get("seq")))
}

fn number(value: Option<&Value>) -> Option<u64> {
    let value = value?;
    value.as_u64().or_else(|| value.as_str()?.parse().ok())
}

fn array<'a>(value: &'a Value, name: &str) -> &'a [Value] {
    value
        .get(name)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
}

#[cfg(test)]
#[path = "watch_tests.rs"]
mod tests;
