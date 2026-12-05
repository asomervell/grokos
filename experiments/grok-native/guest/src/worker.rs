//! Event-driven communication between the native UI and the service worker.

use alloc::{
    boxed::Box,
    collections::{BTreeMap, VecDeque},
    format,
    string::String,
    sync::Arc,
    vec::Vec,
};
use vibe_rt::{
    Error,
    abi::signals,
    channel::Channel,
    handle::{wait_item, wait_many},
    sync::Mutex,
    thread,
    time::{Duration, Instant},
};

use crate::{
    activity::BotActivity,
    auth::{Client, PendingLogin},
    control::{self, PublicState},
    conversations::{TranscriptPage, TranscriptRead, TranscriptRevision, TranscriptUpdate},
    model::{AppState, Attachment, BotHarness, Command, Event},
    ui::Backend,
    watch::{LiveReplies, Watch},
};

struct Shared {
    commands: Mutex<VecDeque<Command>>,
    events: Mutex<VecDeque<Event>>,
}

impl Shared {
    fn when_idle(&self, publish: impl FnOnce()) {
        let commands = self.commands.lock();
        if commands.is_empty() {
            publish();
        }
    }
}

pub struct NativeBackend {
    shared: Arc<Shared>,
    channel: Channel,
}

impl Backend for NativeBackend {
    fn notifications(&self) -> &Channel {
        &self.channel
    }

    fn submit(&mut self, command: Command) -> Result<(), String> {
        let mut queue = self.shared.commands.lock();
        if queue.len() >= 8 {
            return Err("A request is already pending".into());
        }
        let foreground = !is_background(&command);
        queue.push_back(command);
        match self.channel.write(&[1], &mut Vec::new()) {
            Ok(()) | Err(Error::SHOULD_WAIT) => {
                // An idle snapshot queued before this command cannot acknowledge it.
                if foreground {
                    self.shared
                        .events
                        .lock()
                        .retain(|event| !matches!(event, Event::State(state) if !state.busy));
                }
                Ok(())
            }
            Err(_) => {
                queue.pop_back();
                Err("Service worker is unavailable".into())
            }
        }
    }

    fn next_event(&mut self) -> Option<Event> {
        let _ = self.channel.read(&mut Vec::new(), &mut Vec::new());
        self.shared.events.lock().pop_front()
    }
}

pub fn start() -> Result<NativeBackend, String> {
    start_with_demo(false)
}

pub fn start_with_demo(demo: bool) -> Result<NativeBackend, String> {
    let shared = Arc::new(Shared {
        commands: Mutex::new(VecDeque::new()),
        events: Mutex::new(VecDeque::new()),
    });
    let public = Arc::new(Mutex::new(PublicState::default()));
    let (channel, network) = Channel::create().map_err(|_| "Cannot create native event channel")?;
    control::start(public.clone())?;
    let work = shared.clone();
    thread::Builder::new()
        .stack_size(512 * 1024)
        .spawn(move || {
            let mut worker = Worker {
                shared: work,
                network,
                public,
                client: None,
                pending_login: None,
                watch: None,
                live_replies: LiveReplies::default(),
                send_feedback: None,
                state: AppState::default(),
                drafts: BTreeMap::new(),
                revision: None,
                pending_transcript: None,
                sync: SyncSchedule::default(),
                demo: demo.then(crate::demo::DemoAccount::new),
            };
            worker.run();
        })
        .map_err(|_| "Cannot start service worker")?;
    Ok(NativeBackend { shared, channel })
}

struct Worker {
    shared: Arc<Shared>,
    network: Channel,
    public: Arc<Mutex<PublicState>>,
    client: Option<Arc<Client>>,
    pending_login: Option<LoginAttempt>,
    watch: Option<Watch>,
    live_replies: LiveReplies,
    send_feedback: Option<String>,
    state: AppState,
    drafts: BTreeMap<String, Vec<Attachment>>,
    revision: Option<TranscriptRevision>,
    pending_transcript: Option<TranscriptPage>,
    sync: SyncSchedule,
    demo: Option<(crate::demo::DemoAccount, AppState)>,
}

struct LoginAttempt {
    login: PendingLogin,
    deadline: Instant,
    next_poll: Instant,
}

fn is_background(command: &Command) -> bool {
    matches!(
        command,
        Command::LoadActivity { .. }
            | Command::SavePreferences { .. }
            | Command::CloseAfterPending
            | Command::LoadAccount
            | Command::Login
            | Command::AddAccount
            | Command::CancelAccountLogin
            | Command::OpenAccountPage(_)
    )
}

impl Worker {
    fn run(&mut self) {
        if let Some((_, initial)) = &self.demo {
            self.state = initial.clone();
        } else {
            match Client::restore("/data/grok") {
                Ok(client) => {
                    self.state.authenticated = client.is_some();
                    if let Some(client) = client {
                        self.set_client(client);
                    }
                }
                Err(error) => self.state.status = error,
            }
        }
        if self.demo.is_none() {
            match Client::list_saved_accounts() {
                Ok(accounts) => self.state.saved_accounts = accounts,
                Err(error) => self.state.account_error = error,
            }
        }
        self.publish();
        if self.state.authenticated && self.demo.is_none() {
            self.shared.commands.lock().push_back(Command::LoadAccount);
        }

        let mut bytes = Vec::new();
        let mut handles = Vec::new();
        loop {
            let command = self.shared.commands.lock().pop_front();
            if let Some(command) = command {
                self.execute(command);
                continue;
            }
            if let Some((account, _)) = &mut self.demo {
                if account.tick(&mut self.state) {
                    self.publish();
                }
                let deadline = self.demo.as_ref().and_then(|(account, _)| {
                    account
                        .streaming()
                        .then(|| Instant::after(Duration::from_millis(65)))
                });
                match self.wait(deadline) {
                    Ok(()) => {
                        let _ = self.network.read(&mut bytes, &mut handles);
                    }
                    Err(Error::TIMED_OUT) => {}
                    Err(_) => break,
                }
                continue;
            }
            if self
                .pending_login
                .as_ref()
                .is_some_and(|attempt| Instant::now() >= attempt.next_poll)
            {
                self.poll_login();
                continue;
            }
            if let Some(watch) = &self.watch {
                let updates = watch.take();
                self.apply_watch(updates);
            }
            let (deadline, poll) = self.sync.next(self.state.selected_conversation.is_some());
            if self.state.authenticated && Instant::now() >= deadline {
                let should_poll = self.shared.commands.lock().is_empty();
                if should_poll {
                    self.poll(poll);
                }
                continue;
            }
            let deadline = self.state.authenticated.then_some(deadline);
            let deadline = match (deadline, self.pending_login.as_ref()) {
                (Some(deadline), Some(attempt)) => Some(deadline.min(attempt.next_poll)),
                (None, Some(attempt)) => Some(attempt.next_poll),
                (deadline, None) => deadline,
            };
            match self.wait(deadline) {
                Ok(()) => {
                    let _ = self.network.read(&mut bytes, &mut handles);
                }
                Err(Error::TIMED_OUT) => continue,
                Err(_) => break,
            }
        }
    }

    fn wait(&self, deadline: Option<Instant>) -> Result<(), Error> {
        let interests = signals::READABLE | signals::PEER_CLOSED;
        let wake = wait_item(&self.network, interests);
        let mut items = [wake, wake];
        let len = self.watch.as_ref().map_or(1, |watch| {
            items[1] = wait_item(watch.notifications(), interests);
            2
        });
        wait_many(&mut items[..len], deadline)?;
        if items[0].observed & signals::PEER_CLOSED != 0 {
            return Err(Error::PEER_CLOSED);
        }
        Ok(())
    }

    fn set_client(&mut self, client: Client) {
        let client = Arc::new(client);
        self.watch.take();
        self.live_replies = LiveReplies::default();
        self.watch = Watch::start(client.clone());
        self.client = Some(client);
        let mut public = self.public.lock();
        public.stream_connected = false;
        public.stream_last_error.clear();
        public.gateway_status = "";
    }

    fn open_browser(&self, url: &str) {
        let mut public = self.public.lock();
        public.browser_request_id = public
            .browser_request_id
            .saturating_add(1)
            .max(Instant::now().as_nanos());
        public.login_url = url.into();
    }

    fn install_account(&mut self, client: Client) {
        self.pending_login = None;
        let saved = client.saved_accounts();
        if let Some(previous) = &self.client {
            previous.retire_session();
        }
        let generation = self.state.account_generation.saturating_add(1);
        self.set_client(client);
        self.state = AppState {
            authenticated: true,
            account_generation: generation,
            ..AppState::default()
        };
        match saved {
            Ok(accounts) => {
                if let Some(current) = accounts.iter().find(|account| account.current) {
                    self.state.account = Some(crate::account::AccountSettings {
                        identity: crate::account::AccountIdentity {
                            id: current.id.clone(),
                            name: current.name.clone(),
                            email: current.email.clone(),
                            team: current.team.clone(),
                        },
                        linked_accounts: accounts.clone(),
                        ..Default::default()
                    });
                }
                self.state.saved_accounts = accounts;
            }
            Err(error) => self.state.account_error = error,
        }
        self.drafts.clear();
        self.revision = None;
        self.pending_transcript = None;
        self.sync = SyncSchedule::default();
        self.shared.commands.lock().retain(|command| {
            matches!(
                command,
                Command::SavePreferences { .. } | Command::CloseAfterPending | Command::LoadAccount
            )
        });
        self.shared
            .events
            .lock()
            .retain(|event| matches!(event, Event::PreferencesSaved { .. } | Event::ReadyToClose));
        self.public.lock().login_url.clear();
    }

    fn poll_login(&mut self) {
        let Some(mut attempt) = self.pending_login.take() else {
            return;
        };
        if Instant::now() >= attempt.deadline {
            self.state.account_loading = false;
            self.state.account_login_pending = false;
            self.state.account_error = "Sign-in timed out; try again.".into();
            self.public.lock().login_url.clear();
            self.publish();
            return;
        }
        match attempt.login.poll_replacing(self.client.as_deref()) {
            Ok(Some(client)) => {
                self.install_account(client);
                if let Err(error) = self.load_account() {
                    self.state.account_error = error;
                }
                self.state.account_loading = false;
            }
            Ok(None) => {
                attempt.next_poll = Instant::after(Duration::from_secs(1));
                self.pending_login = Some(attempt);
            }
            Err(error) => {
                self.state.account_loading = false;
                self.state.account_login_pending = false;
                self.state.account_error = error;
                self.public.lock().login_url.clear();
            }
        }
        self.publish();
    }

    fn load_account(&mut self) -> Result<(), String> {
        self.state.account_loading = true;
        self.state.account_error.clear();
        self.publish();
        let result = self
            .client()?
            .read_account(Instant::after(Duration::from_secs(8)));
        self.state.account_loading = false;
        match result {
            Ok(account) => {
                self.state.saved_accounts = account.settings.linked_accounts.clone();
                self.state.account = Some(account.settings);
                self.state.account_error = account.warning;
                Ok(())
            }
            Err(error) => Err(error),
        }
    }

    fn execute(&mut self, command: Command) {
        let preference_save = matches!(command, Command::SavePreferences { .. });
        let account_work = matches!(
            command,
            Command::LoadAccount
                | Command::AddAccount
                | Command::SwitchAccount { .. }
                | Command::RemoveAccount { .. }
                | Command::UpdateAccountName { .. }
        );
        let close_barrier = matches!(command, Command::CloseAfterPending);
        let selection = matches!(command, Command::SelectConversation { .. });
        let sending = matches!(command, Command::Send { .. });
        let foreground = !selection && !is_background(&command);
        if foreground || selection {
            self.state.status.clear();
            self.send_feedback = None;
        }
        if foreground {
            self.state.busy = true;
            self.publish();
        }
        let result = self.handle(command);
        let success = result.is_ok();
        if let Err(error) = result {
            if account_work {
                self.state.account_error = error;
                self.state.account_loading = false;
            } else {
                if sending {
                    self.send_feedback = Some(error.clone());
                }
                self.state.status = error;
            }
        }
        if foreground {
            self.public.lock().login_url.clear();
            self.state.busy = false;
        }
        if foreground || selection {
            self.publish();
        } else {
            self.shared.when_idle(|| self.publish_state(false));
        }
        if preference_save {
            self.event(Event::PreferencesSaved { success });
        } else if close_barrier {
            self.event(Event::ReadyToClose);
        }
    }

    fn event(&self, event: Event) {
        self.queue_event(event, true);
    }

    fn queue_event(&self, event: Event, coalesce: bool) {
        let mut events = self.shared.events.lock();
        if coalesce
            && matches!(event, Event::State(_))
            && matches!(events.back(), Some(Event::State(_)))
        {
            events.pop_back();
        }
        if events.len() >= 16 {
            let discarded = events
                .iter()
                .position(|event| matches!(event, Event::State(_)))
                .unwrap_or(0);
            events.remove(discarded);
        }
        events.push_back(event);
        drop(events);
        let _ = self.network.write(&[1], &mut Vec::new());
    }

    fn publish(&self) {
        self.publish_state(true);
    }

    fn publish_state(&self, coalesce: bool) {
        self.public.lock().observe(&self.state);
        self.queue_event(Event::State(Box::new(self.state.clone())), coalesce);
    }

    fn client(&self) -> Result<&Client, String> {
        self.client
            .as_deref()
            .ok_or_else(|| "Sign in to continue".into())
    }
    fn selected(&self) -> Result<&str, String> {
        self.state
            .selected_conversation
            .as_deref()
            .ok_or_else(|| "Choose a conversation".into())
    }

    fn poll(&mut self, kind: Poll) {
        let deadline = Instant::after(Duration::from_secs(4));
        let result = match kind {
            Poll::Roster => self.sync_roster(deadline).map(Some),
            Poll::Sidebar => self.sync_sidebar(deadline).map(Some),
            Poll::Transcript => self.sync_transcript(deadline),
        };
        let now = Instant::now();
        let interval = self.sync.interval(kind, now);
        let slot = self.sync.slot(kind);
        let changed = match result {
            Ok(Some(changed)) => {
                slot.success(now, interval);
                let mut state = self.public.lock();
                let count = match kind {
                    Poll::Roster => &mut state.roster_checks,
                    Poll::Sidebar => &mut state.sidebar_checks,
                    Poll::Transcript => &mut state.transcript_checks,
                };
                *count = count.saturating_add(1);
                changed
            }
            Ok(None) => {
                slot.next = now + TRANSCRIPT_CONTINUATION;
                slot.last_attempt = now;
                false
            }
            Err(error) => {
                slot.failure(now, error);
                false
            }
        };
        let error = self.sync.visible_error(self.state.transcript_loaded);
        let error_changed = self.state.sync_error != error;
        if error_changed {
            self.state.sync_error = error.into();
        }
        if changed || error_changed {
            self.shared.when_idle(|| self.publish());
        }
    }

    fn sync_roster(&mut self, deadline: Instant) -> Result<bool, String> {
        let mut conversations = self.client()?.list_conversations(deadline)?;
        for conversation in &mut conversations {
            let agent = crate::roster_settings::agent_id(&conversation.id);
            if let Some(previous) = self
                .state
                .conversations
                .iter()
                .find(|previous| crate::roster_settings::agent_id(&previous.id) == agent)
            {
                conversation.preview = previous.preview.clone();
            }
        }
        if self
            .client()?
            .load_conversation_previews(&mut conversations, deadline)
            .is_err()
        {
            let mut public = self.public.lock();
            public.preview_failures = public.preview_failures.saturating_add(1);
        }
        if conversations == self.state.conversations {
            return Ok(false);
        }
        match roster_selection(
            &conversations,
            self.state.selected_conversation.as_deref(),
            self.sync.initial_selection_done,
        ) {
            RosterSelection::Keep => {}
            RosterSelection::Clear => self.switch_to(None),
            RosterSelection::Open(id) => self.switch_to(Some(id.into())),
        }
        self.state.conversations = conversations;
        self.sync_live_routes();
        Ok(true)
    }

    fn sync_live_routes(&mut self) {
        if let Some(watch) = &mut self.watch {
            let id = self.state.selected_conversation.as_deref();
            let harness = control::selected_harness(&self.state);
            watch.select(id, harness == Some(BotHarness::Temporal));
            watch.select_gateway(id.filter(|_| harness == Some(BotHarness::Box)));
        }
    }

    fn sync_sidebar(&mut self, deadline: Instant) -> Result<bool, String> {
        let settings = self.client()?.read_sidebar_until(deadline)?;
        if self.state.sidebar.as_ref() == Some(&settings) {
            return Ok(false);
        }
        self.state.sidebar = Some(settings);
        Ok(true)
    }

    fn sync_transcript(&mut self, deadline: Instant) -> Result<Option<bool>, String> {
        let client = self.client.as_ref().ok_or("Sign in to continue")?;
        let id = self
            .state
            .selected_conversation
            .as_deref()
            .ok_or("Choose a conversation")?;
        let result = client.read_conversation(
            id,
            self.revision.as_ref(),
            &mut self.pending_transcript,
            deadline,
        )?;
        Ok(match result {
            TranscriptRead::Unchanged => Some(false),
            TranscriptRead::InProgress => None,
            TranscriptRead::Updated(update) => Some(self.set_transcript(update)),
        })
    }

    fn switch_to(&mut self, id: Option<String>) {
        if let Some(previous) = core::mem::replace(&mut self.state.selected_conversation, id)
            && !self.state.pending_attachments.is_empty()
        {
            self.drafts.insert(
                previous,
                core::mem::take(&mut self.state.pending_attachments),
            );
        }
        self.state.pending_attachments = self
            .state
            .selected_conversation
            .as_ref()
            .and_then(|id| self.drafts.remove(id))
            .unwrap_or_default();
        self.sync.initial_selection_done |= self.state.selected_conversation.is_some();
        self.state.transcript_loaded = false;
        self.state.messages.clear();
        self.state.attachments.clear();
        self.state.activity = None;
        self.live_replies = LiveReplies::default();
        self.state.turn = None;
        self.sync_live_routes();
        self.revision = None;
        self.pending_transcript = None;
        self.sync.transcript = PollSlot::default();
        self.sync.reply_until = Instant::default();
    }

    fn set_transcript(&mut self, mut update: TranscriptUpdate) -> bool {
        self.revision = Some(update.revision);
        if let Some(watch) = &self.watch {
            watch.checkpoint(update.generation, update.updated_through);
        }
        self.live_replies.reconcile_snapshot(
            update.generation,
            update.updated_through,
            &update.row_revisions,
            &mut update.messages,
        );
        let newly_loaded = !core::mem::replace(&mut self.state.transcript_loaded, true);
        if update.messages == self.state.messages {
            return newly_loaded;
        }
        let assistant_changed = !self
            .state
            .messages
            .iter()
            .filter(|row| row.role == "assistant")
            .eq(update.messages.iter().filter(|row| row.role == "assistant"));
        self.state.messages = update.messages;
        self.collect_attachments();
        if assistant_changed {
            self.reply_progress();
        }
        true
    }

    fn reply_progress(&mut self) {
        clear_send_feedback(&mut self.state, &mut self.send_feedback);
        self.sync.transcript.error = None;
        self.sync.transcript.retry_delay = Duration::ZERO;
        self.state.sync_error = self.sync.visible_error(self.state.transcript_loaded).into();
    }

    fn collect_attachments(&mut self) {
        self.state.attachments = self
            .state
            .messages
            .iter()
            .flat_map(|message| message.attachments.iter().cloned())
            .collect();
    }

    fn handle(&mut self, command: Command) -> Result<(), String> {
        if !matches!(
            command,
            Command::SavePreferences { .. } | Command::CloseAfterPending
        ) && let Some((account, _)) = &mut self.demo
        {
            let effect = account.handle(&mut self.state, command)?;
            if let Some(conversation_id) = effect.clear_composer {
                self.event(Event::ClearComposer { conversation_id });
            }
            return Ok(());
        }
        match command {
            Command::Login | Command::AddAccount => {
                // Preserve a recoverable saved account before replacing the active login.
                if self.state.authenticated && self.state.account.is_none() {
                    self.load_account()?;
                }
                if self.pending_login.is_some() {
                    return Err("Finish or cancel the current sign-in first.".into());
                }
                let login = Client::begin_login("/data/grok")?;
                self.open_browser(login.url());
                self.event(Event::OpenLoginUrl(login.url().into()));
                self.state.account_loading = true;
                self.state.account_login_pending = true;
                self.state.account_error.clear();
                if !self.state.authenticated {
                    self.state.status = "Finish signing in in your Mac browser".into();
                }
                self.pending_login = Some(LoginAttempt {
                    login,
                    deadline: Instant::after(Duration::from_secs(180)),
                    next_poll: Instant::now(),
                });
                Ok(())
            }
            Command::CancelAccountLogin => {
                self.pending_login = None;
                self.state.account_loading = false;
                self.state.account_login_pending = false;
                self.state.account_error.clear();
                self.public.lock().login_url.clear();
                Ok(())
            }
            Command::LoadAccount => self.load_account(),
            Command::SwitchAccount { id } => {
                let client = match &self.client {
                    Some(client) => client.switch_account(&id)?,
                    None => Client::restore_account(&id)?,
                };
                self.install_account(client);
                self.load_account()
            }
            Command::RemoveAccount { id } => {
                match &self.client {
                    Some(client) => client.remove_account(&id)?,
                    None => Client::remove_saved_account(&id)?,
                };
                self.state.saved_accounts = Client::list_saved_accounts()?;
                if self.state.authenticated {
                    self.load_account()
                } else {
                    Ok(())
                }
            }
            Command::UpdateAccountName { name } => {
                self.client()?.update_account_name(&name)?;
                self.load_account()
            }
            Command::OpenAccountPage(page) => {
                self.open_browser(page.url());
                self.event(Event::OpenExternalUrl(page.url().into()));
                Ok(())
            }
            Command::SignOut => {
                self.pending_login = None;
                let warning = self.client()?.sign_out()?;
                self.watch.take();
                self.client.take();
                self.live_replies = LiveReplies::default();
                self.drafts.clear();
                self.revision = None;
                self.pending_transcript = None;
                self.sync = SyncSchedule::default();
                self.state = AppState {
                    account_generation: self.state.account_generation.saturating_add(1),
                    ..AppState::default()
                };
                let request_id = self.public.lock().browser_request_id;
                *self.public.lock() = PublicState {
                    browser_request_id: request_id,
                    ..PublicState::default()
                };
                self.state.saved_accounts = Client::list_saved_accounts()?;
                // Never replay account commands or old account data across sign-out.
                self.shared.commands.lock().retain(|command| {
                    matches!(
                        command,
                        Command::Login
                            | Command::AddAccount
                            | Command::SavePreferences { .. }
                            | Command::CloseAfterPending
                    )
                });
                self.shared.events.lock().retain(|event| {
                    matches!(event, Event::PreferencesSaved { .. } | Event::ReadyToClose)
                });
                if let Some(warning) = warning {
                    self.state.status =
                        format!("Signed out; credential cleanup needs a retry: {warning}");
                }
                Ok(())
            }
            Command::OrganizeSidebar(change) => {
                let settings = self.client()?.change_sidebar(change)?;
                self.state.sidebar = Some(settings);
                self.sync.sidebar.success(Instant::now(), SIDEBAR_INTERVAL);
                self.state.sync_error =
                    self.sync.visible_error(self.state.transcript_loaded).into();
                Ok(())
            }
            Command::LoadActivity { id } => {
                if self.state.selected_conversation.as_ref() == Some(&id) {
                    let deadline = Instant::after(Duration::from_secs(4));
                    let routines = self
                        .client()
                        .and_then(|client| client.read_bot_routines(&id, deadline))
                        .ok();
                    let has_saved_routines = self.state.activity.as_ref().is_some_and(|activity| {
                        activity.conversation_id == id && activity.routines.is_some()
                    });
                    if routines.is_some() || !has_saved_routines {
                        self.state.activity = Some(BotActivity {
                            conversation_id: id,
                            routines,
                        });
                    }
                }
                Ok(())
            }
            Command::SavePreferences { contents } => {
                crate::preferences::persist_settings(&contents)
            }
            Command::CloseAfterPending => Ok(()),
            Command::SelectConversation { id, request_id } => {
                self.state.selection_request = request_id;
                if !self
                    .state
                    .conversations
                    .iter()
                    .any(|conversation| conversation.id == id)
                {
                    return Err("This conversation is no longer available".into());
                }
                if self.state.selected_conversation.as_ref() != Some(&id) {
                    self.switch_to(Some(id));
                    self.state.sync_error =
                        self.sync.visible_error(self.state.transcript_loaded).into();
                }
                Ok(())
            }
            Command::Send { text } => {
                let conversation_id = String::from(self.selected()?);
                self.client()?
                    .send(&conversation_id, &text, &self.state.pending_attachments)?;
                self.state.pending_attachments.clear();
                self.state.turn = None;
                self.state.status = "Message sent".into();
                self.send_feedback = Some(self.state.status.clone());
                let now = Instant::now();
                self.sync.reply_until = now + Duration::from_secs(45);
                self.sync.transcript.next = now;
                self.event(Event::ClearComposer { conversation_id });
                Ok(())
            }
            Command::Upload { path } => {
                let draft_count = self.drafts.values().map(Vec::len).sum::<usize>();
                if draft_count + self.state.pending_attachments.len() >= 128 {
                    return Err("Remove a draft attachment before attaching another file".into());
                }
                let attachment = self.client()?.upload(self.selected()?, &path)?;
                self.state.pending_attachments.push(attachment);
                Ok(())
            }
            Command::RemovePendingAttachment { attachment_id } => {
                self.state
                    .pending_attachments
                    .retain(|item| item.id != attachment_id);
                Ok(())
            }
            Command::Download {
                attachment_id,
                path,
            } => {
                let attachment = self
                    .state
                    .attachments
                    .iter()
                    .find(|item| item.id == attachment_id)
                    .ok_or("Choose an attachment")?;
                self.client()?.download(attachment, &path)?;
                self.state.status = "File saved".into();
                Ok(())
            }
        }
    }
}

fn clear_send_feedback(state: &mut AppState, feedback: &mut Option<String>) {
    if feedback.as_deref() == Some(state.status.as_str()) {
        state.status.clear();
    }
    *feedback = None;
}

const SIDEBAR_INTERVAL: Duration = Duration::from_secs(60);
const TRANSCRIPT_INTERVAL: Duration = Duration::from_secs(8);
const TRANSCRIPT_CONTINUATION: Duration = Duration::from_millis(250);

#[derive(Debug, PartialEq, Eq)]
enum RosterSelection<'a> {
    Keep,
    Clear,
    Open(&'a str),
}

fn roster_selection<'a>(
    conversations: &'a [crate::Conversation],
    current: Option<&str>,
    initial_selection_done: bool,
) -> RosterSelection<'a> {
    match current {
        Some(id) if !conversations.iter().any(|item| item.id == id) => RosterSelection::Clear,
        None if !initial_selection_done => {
            conversations.first().map_or(RosterSelection::Keep, |item| {
                RosterSelection::Open(&item.id)
            })
        }
        _ => RosterSelection::Keep,
    }
}

#[derive(Clone, Copy)]
enum Poll {
    Roster,
    Sidebar,
    Transcript,
}

#[derive(Default)]
struct SyncSchedule {
    roster: PollSlot,
    sidebar: PollSlot,
    transcript: PollSlot,
    reply_until: Instant,
    initial_selection_done: bool,
    stream_connected: bool,
}

impl SyncSchedule {
    fn next(&self, has_conversation: bool) -> (Instant, Poll) {
        let next = if self.roster.next <= self.sidebar.next {
            (self.roster.next, Poll::Roster)
        } else {
            (self.sidebar.next, Poll::Sidebar)
        };
        if has_conversation && self.transcript.next <= next.0 {
            (self.transcript.next, Poll::Transcript)
        } else {
            next
        }
    }

    fn interval(&self, kind: Poll, now: Instant) -> Duration {
        match kind {
            Poll::Roster => Duration::from_secs(45),
            Poll::Sidebar => SIDEBAR_INTERVAL,
            Poll::Transcript if now < self.reply_until => Duration::from_secs(2),
            Poll::Transcript if self.stream_connected => Duration::from_secs(30),
            Poll::Transcript => TRANSCRIPT_INTERVAL,
        }
    }

    fn slot(&mut self, kind: Poll) -> &mut PollSlot {
        match kind {
            Poll::Roster => &mut self.roster,
            Poll::Sidebar => &mut self.sidebar,
            Poll::Transcript => &mut self.transcript,
        }
    }

    fn visible_error(&self, transcript_loaded: bool) -> &str {
        if transcript_loaded {
            self.transcript.error.as_deref().unwrap_or("")
        } else {
            self.error()
        }
    }

    fn error(&self) -> &str {
        self.transcript
            .error
            .as_deref()
            .or(self.roster.error.as_deref())
            .or(self.sidebar.error.as_deref())
            .unwrap_or("")
    }
}

#[derive(Default)]
struct PollSlot {
    next: Instant,
    last_attempt: Instant,
    retry_delay: Duration,
    error: Option<String>,
}

impl PollSlot {
    fn nudge(&mut self, now: Instant, spacing: Duration) {
        if self.error.is_none() {
            self.next = self.next.min(now.max(self.last_attempt + spacing));
        }
    }

    fn success(&mut self, now: Instant, interval: Duration) {
        *self = Self {
            next: now + interval,
            last_attempt: now,
            ..Self::default()
        };
    }

    fn failure(&mut self, now: Instant, error: String) {
        self.retry_delay =
            (self.retry_delay * 2).clamp(Duration::from_secs(4), Duration::from_secs(60));
        self.next = now + self.retry_delay;
        self.last_attempt = now;
        self.error = Some(error);
    }
}

#[path = "worker_watch.rs"]
mod watch_updates;

#[cfg(test)]
#[path = "worker_tests.rs"]
mod tests;
