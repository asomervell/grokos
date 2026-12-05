//! The native conversation window. Service calls run on the background worker.

use alloc::{collections::BTreeMap, format, string::String};
use vibe_app::{
    Context, WindowOptions,
    dialogs::{DialogMsg, Dialogs, FileDialog},
};
use vibe_rt::{abi::signals, channel::Channel};
use vibe_ui::{Align, App, Color, Icon, Key, Request, Ui, WidgetId};

use crate::{
    Attachment,
    details::Details,
    feed::{self, Feed},
    model::{AppState, Command, Event, TurnState},
    navigation::Navigation,
    preferences::Preferences,
    roster::Roster,
};

#[path = "ui_account.rs"]
mod account_editor;
#[path = "ui_chat.rs"]
mod chat;
use self::{account_editor::reset_account_editor, chat::Chat};

const TRANSFER_DIR: &str = "/data/Transfer";
const BOTH_PANES_WIDTH: i32 = 1040;

/// Nonblocking UI side of the background protocol worker.
pub trait Backend {
    /// A readiness channel retained until the UI loop exits.
    fn notifications(&self) -> &Channel;

    /// Queue a command without doing network or file I/O on the UI thread.
    fn submit(&mut self, command: Command) -> Result<(), String>;

    /// Take one queued event, acknowledging notification bytes as appropriate.
    fn next_event(&mut self) -> Option<Event>;
}

#[derive(Clone, Debug)]
pub(crate) enum Msg {
    Login,
    SignOut,
    LoadAccount,
    AddAccount,
    SwitchAccount(String),
    RemoveAccount(String),
    CancelAccountLogin,
    EditAccountName,
    CancelAccountName,
    SaveAccountName,
    OpenAccountPage(crate::account::AccountPage),
    SelectConversation(usize),
    SearchChanged,
    Roster(crate::roster::RosterAction),
    ClockChanged(i32, bool),
    FocusSearch,
    CloseSearch,
    ToggleSidebar,
    ToggleDetails,
    CloseDetails,
    DetailsTab(usize),
    OpenPreferences,
    ClosePreferences,
    PreferencesSection(usize),
    SetCtrlEnterOnly(bool),
    SetAppearance(usize),
    ThemeChanged(bool),
    DraftChanged,
    Send,
    Attach,
    AttachChosen(Option<String>),
    RemoveAttachment(String),
    Save(Attachment),
    SaveChosen(Option<String>),
    Copy(String),
    Scroll,
    Jump,
    Resized,
    Network,
    Close,
    Dialog(DialogMsg),
}

impl From<DialogMsg> for Msg {
    fn from(message: DialogMsg) -> Self {
        Self::Dialog(message)
    }
}

struct Client<B> {
    backend: B,
    cx: Context<Msg>,
    dialogs: Dialogs<Msg>,
    state: AppState,
    drafts: BTreeMap<String, String>,
    navigation: Navigation,
    pending_download: Option<String>,
    pending_preferences: usize,
    closing: bool,
    restore_composer_focus: bool,
    show_sidebar: bool,
    show_details: bool,
    preferences: Preferences,
    roster: Roster,
    feed: Feed,
    details: Details,
    chat: Chat,
}

impl<B: Backend + 'static> Client<B> {
    fn new(ui: &mut Ui<Msg>, cx: &Context<Msg>, backend: B) -> Self {
        let mut views = None;
        ui.build(|b| {
            b.row().fill().align_items(Align::Stretch).children(|b| {
                views = Some((Roster::build(b), Chat::build(b), Details::build(b)));
            });
        });
        let (roster, chat, details) =
            views.expect("the root row builds the three conversation panes");
        let preferences = Preferences::load();
        preferences.apply_appearance(ui, cx.dark());
        cx.on_theme_change(Msg::ThemeChanged);
        cx.watch_settings(|s| Msg::ClockChanged(s.tz_minutes, s.clock_24h));
        ui.set_text_submit_requires_ctrl(chat.composer, preferences.ctrl_enter_only());
        ui.on_close_requested(Msg::Close);
        ui.on_resize(|_| Msg::Resized);
        let composer = chat.composer;
        ui.on_key(move |key, mods, focused| match key {
            Key::Char('f') if mods.ctrl && !mods.alt => Some(Msg::FocusSearch),
            Key::Char(',') if mods.ctrl && !mods.alt => Some(Msg::OpenPreferences),
            Key::End if mods.ctrl && focused != Some(composer) => Some(Msg::Jump),
            _ => None,
        });
        let mut client = Self {
            backend,
            cx: cx.clone(),
            dialogs: Dialogs::new(),
            state: AppState::default(),
            drafts: BTreeMap::new(),
            navigation: Navigation::default(),
            pending_download: None,
            pending_preferences: 0,
            closing: false,
            restore_composer_focus: false,
            show_sidebar: true,
            show_details: false,
            preferences,
            roster,
            feed: Feed::default(),
            details,
            chat,
        };
        client.roster.set_visible(ui, false);
        if let Err(error) = cx.watch(
            client.backend.notifications(),
            signals::READABLE | signals::PEER_CLOSED,
            |_| Msg::Network,
        ) {
            show_message(
                ui,
                client.chat.status,
                &format!("Cannot watch service updates: {error}"),
            );
        }
        client.drain_events(ui);
        client.update_controls(ui);
        client.sync_window_palette(ui);
        client
    }

    fn ready(&self) -> bool {
        self.state.authenticated && !self.state.busy
    }

    fn can_compose(&self) -> bool {
        self.ready() && !self.navigation.pending() && self.state.selected_conversation.is_some()
    }

    fn can_send(&self, ui: &Ui<Msg>) -> bool {
        self.can_compose()
            && (!ui.text(self.chat.composer).trim().is_empty()
                || !self.state.pending_attachments.is_empty())
    }

    fn update_controls(&self, ui: &mut Ui<Msg>) {
        let selected = self.state.selected_conversation.is_some();
        ui.set_visible(self.chat.landing, !self.state.authenticated);
        // The production API does not supply privacy metadata. Only the offline
        // fixture is known private; do not imply privacy for unknown accounts.
        ui.set_visible(self.chat.privacy, selected && self.state.demo);
        ui.set_visible(self.chat.composer_card, selected);
        ui.set_enabled(self.chat.login, !self.state.busy);
        ui.set_enabled(self.chat.composer, self.can_compose());
        ui.set_enabled(self.chat.attach, self.can_compose());
        ui.set_enabled(self.chat.pending, self.can_compose());
        ui.set_enabled(self.chat.send, self.can_send(ui));
        let has_draft = !ui.text(self.chat.composer).trim().is_empty()
            || !self.state.pending_attachments.is_empty();
        ui.set_visible(self.chat.send, has_draft);
        ui.set_visible(self.chat.voice, !has_draft);
        ui.set_enabled(self.chat.details, selected);
        self.layout_panes(ui);
    }

    fn layout_panes(&self, ui: &mut Ui<Msg>) {
        let details = self.show_details && self.state.selected_conversation.is_some();
        let room_for_both = ui.size().w >= ui.px(BOTH_PANES_WIDTH);
        let sidebar = self.show_sidebar && self.state.authenticated && (!details || room_for_both);
        self.roster.set_visible(ui, sidebar);
        self.details.set_visible(ui, details);
        ui.set_visible(self.chat.sidebar_toggle, !sidebar);
        self.sync_drag_regions(ui);
    }

    fn sync_drag_regions(&self, ui: &mut Ui<Msg>) {
        let mut regions = alloc::vec::Vec::new();
        if !ui.modal_open() {
            if let Some(region) = self.roster.drag_region(ui) {
                regions.push(region);
            }
            let header = ui.rect(self.chat.header);
            let center = ui.rect(self.chat.header_center);
            let left = header.x + ui.px(120);
            let right = header.right() - ui.px(120);
            if center.x > left {
                regions.push(vibe_ui::Rect::new(
                    left,
                    header.y,
                    center.x - left,
                    header.h,
                ));
            }
            if right > center.right() {
                regions.push(vibe_ui::Rect::new(
                    center.right(),
                    header.y,
                    right - center.right(),
                    header.h,
                ));
            }
        }
        let scale = ui.scale();
        let logical: alloc::vec::Vec<_> = regions
            .iter()
            .map(|r| {
                vibe_ui::Rect::new(
                    scale.logical(r.x),
                    scale.logical(r.y),
                    scale.logical(r.w),
                    scale.logical(r.h),
                )
            })
            .collect();
        if let Err(error) = self.cx.set_window_drag_regions(&logical) {
            show_message(
                ui,
                self.chat.status,
                &format!("Cannot update window dragging: {error}"),
            );
        }
    }

    fn dispatch(&mut self, ui: &mut Ui<Msg>, command: Command) {
        if let Command::SelectConversation { id, .. } = &command {
            let id = id.clone();
            let command = Command::SelectConversation {
                id: id.clone(),
                request_id: self.navigation.next_request(),
            };
            match self.backend.submit(command) {
                Ok(()) => {
                    let next = self.navigation.select(&self.state, id);
                    self.render(ui, next);
                }
                Err(error) => show_message(ui, self.chat.status, &error),
            }
            return;
        }
        let refocus =
            ui.focused() == Some(self.chat.composer) || matches!(command, Command::Send { .. });
        match self.backend.submit(command) {
            Ok(()) => {
                self.restore_composer_focus = refocus;
                self.state.busy = true;
                self.update_controls(ui);
            }
            Err(error) => show_message(ui, self.chat.status, &error),
        }
    }

    fn switch_draft(&mut self, ui: &mut Ui<Msg>, next: Option<&str>) {
        if let Some(current) = &self.state.selected_conversation {
            let text = ui.text(self.chat.composer);
            if !text.is_empty() {
                self.drafts.insert(current.clone(), String::from(text));
            }
        }
        let saved = next
            .and_then(|id| self.drafts.remove(id))
            .unwrap_or_default();
        ui.load_text(self.chat.composer, saved);
    }

    fn render(&mut self, ui: &mut Ui<Msg>, state: AppState) {
        let account_changed = self.state.account_generation != state.account_generation;
        let switched =
            account_changed || self.state.selected_conversation != state.selected_conversation;
        let viewport = self.feed.capture(ui, self.chat.history);
        let reset_editor = reset_account_editor(
            ui,
            self.chat.composer,
            &mut self.drafts,
            &mut self.pending_download,
            &self.state,
            &state,
        );
        if reset_editor {
            self.dialogs.cancel(ui);
            self.restore_composer_focus = false;
            self.show_details = false;
            self.details.clear(ui);
        } else if switched {
            self.switch_draft(ui, state.selected_conversation.as_deref());
        }
        let conversation = state
            .conversations
            .iter()
            .find(|item| Some(&item.id) == state.selected_conversation.as_ref());
        let title = conversation.map_or_else(
            || String::from("Grok Bot"),
            |item| crate::roster::display_title(&item.title),
        );
        ui.set_text(self.chat.title, &title);
        self.chat.avatar = conversation
            .map(crate::avatar::Avatar::for_bot)
            .unwrap_or_default();
        let accent_changed = self.apply_bot_accent(ui);
        self.chat
            .avatar
            .draw_widget(ui, self.chat.avatar_canvas, false);
        ui.set_placeholder(self.chat.composer, &format!("Message {title}"));
        let empty = if !state.authenticated {
            ""
        } else if state.conversations.is_empty() {
            "No conversations"
        } else if state.selected_conversation.is_none() {
            "Choose a conversation"
        } else if !state.transcript_loaded
            && state.messages.is_empty()
            && state.sync_error.is_empty()
        {
            "Loading…"
        } else if state.messages.is_empty() && state.sync_error.is_empty() {
            "No messages yet"
        } else {
            ""
        };
        show_message(ui, self.chat.empty, empty);
        show_message(ui, self.chat.status, &state.status);
        show_message(ui, self.chat.sync_status, &state.sync_error);
        let turn_text = match state.turn.as_ref() {
            Some(TurnState::Working) => "Working…",
            Some(TurnState::Composing) => "Writing a reply…",
            Some(TurnState::Retrying) => "Retrying…",
            Some(TurnState::Failed { summary }) => summary,
            None => "",
        };
        show_message(ui, self.chat.turn_status, turn_text);
        if account_changed || self.state.pending_attachments != state.pending_attachments {
            self.chat.render_pending(ui, &state.pending_attachments);
        }
        self.roster.render(ui, &state);
        self.preferences.update_account(ui, &state);
        if accent_changed {
            self.roster.redraw_avatars(ui);
            self.details.redraw_avatar(ui);
        }
        if self.show_details
            && (switched
                || self.state.activity != state.activity
                || self.state.attachments != state.attachments
                || self.state.conversations != state.conversations)
        {
            self.details.render(ui, &state);
        }
        let first_selection = self.state.selected_conversation.is_none() && switched;
        let previous = core::mem::replace(&mut self.state, state);
        self.update_controls(ui);
        self.feed.update(
            ui,
            self.chat.history,
            &previous.messages,
            &self.state.messages,
            switched,
            viewport,
        );
        update_jump(ui, &self.chat);
        if self.can_compose()
            && (first_selection || core::mem::take(&mut self.restore_composer_focus))
        {
            ui.focus(self.chat.composer);
        }
        if switched && self.show_details {
            self.load_activity(ui);
        }
    }

    fn receive_state(&mut self, ui: &mut Ui<Msg>, state: AppState) {
        if let Some(state) = self.navigation.accept(state) {
            self.render(ui, state);
        }
    }

    fn drain_events(&mut self, ui: &mut Ui<Msg>) {
        let mut latest = None;
        for _ in 0..16 {
            match self.backend.next_event() {
                Some(Event::State(state)) => latest = Some(*state),
                event => {
                    if let Some(state) = latest.take() {
                        self.receive_state(ui, state);
                    }
                    match event {
                        Some(Event::OpenLoginUrl(_)) => show_message(
                            ui,
                            self.chat.status,
                            "Complete sign-in in your Mac browser.",
                        ),
                        Some(Event::OpenExternalUrl(_)) => {}
                        Some(Event::ClearComposer { conversation_id }) => {
                            self.drafts.remove(&conversation_id);
                            if self.state.selected_conversation.as_ref() == Some(&conversation_id) {
                                ui.wipe_text(self.chat.composer);
                            }
                        }
                        Some(Event::PreferencesSaved { success }) => {
                            self.pending_preferences = self.pending_preferences.saturating_sub(1);
                            if !success {
                                self.closing = false;
                            }
                        }
                        Some(Event::ReadyToClose) if self.closing => self.cx.quit(0),
                        Some(Event::ReadyToClose) => {}
                        None => break,
                        Some(Event::State(_)) => unreachable!(),
                    }
                }
            }
        }
        if let Some(state) = latest {
            self.receive_state(ui, state);
        }
    }

    fn persist_preferences(&mut self, ui: &mut Ui<Msg>) {
        match self.backend.submit(Command::SavePreferences {
            contents: self.preferences.encoded(),
        }) {
            Ok(()) => self.pending_preferences += 1,
            Err(error) => show_message(ui, self.chat.status, &error),
        }
    }

    fn choose_download(&mut self, ui: &mut Ui<Msg>, attachment: Attachment) {
        let name = attachment
            .name
            .rsplit('/')
            .next()
            .filter(|name| !name.is_empty())
            .unwrap_or("download");
        self.pending_download = Some(attachment.id);
        self.dialogs.file(
            ui,
            FileDialog::save(name).dir(TRANSFER_DIR),
            Msg::SaveChosen,
        );
    }

    fn details_visible(&mut self, ui: &mut Ui<Msg>, visible: bool) {
        let viewport = self.feed.capture(ui, self.chat.history);
        self.show_details = visible;
        self.layout_panes(ui);
        if visible {
            self.details.render(ui, &self.state);
            self.load_activity(ui);
        }
        self.feed.update(
            ui,
            self.chat.history,
            &self.state.messages,
            &self.state.messages,
            false,
            viewport,
        );
        update_jump(ui, &self.chat);
    }

    fn sidebar_visible(&mut self, ui: &mut Ui<Msg>, visible: bool) {
        let viewport = self.feed.capture(ui, self.chat.history);
        self.show_sidebar = visible;
        self.layout_panes(ui);
        self.feed.update(
            ui,
            self.chat.history,
            &self.state.messages,
            &self.state.messages,
            false,
            viewport,
        );
        update_jump(ui, &self.chat);
    }

    fn load_activity(&mut self, ui: &mut Ui<Msg>) {
        if let Some(id) = self.state.selected_conversation.clone()
            && let Err(error) = self.backend.submit(Command::LoadActivity { id })
        {
            show_message(ui, self.chat.status, &error);
        }
    }

    fn sync_window_palette(&self, ui: &mut Ui<Msg>) {
        let colors = ui.theme().colors;
        if let Err(error) = self
            .cx
            .set_window_palette(colors.bg, colors.text, colors.border)
        {
            show_message(
                ui,
                self.chat.status,
                &format!("Cannot update window appearance: {error}"),
            );
        }
    }

    fn apply_bot_accent(&self, ui: &mut Ui<Msg>) -> bool {
        let mut colors = ui.theme().colors;
        let accent = self
            .chat
            .avatar
            .user_bubble_color(ui.theme().dark)
            .unwrap_or(if ui.theme().dark {
                Color::hex(0x3B3B3B)
            } else {
                Color::hex(0x1C1C1C)
            });
        let on_accent = Color::hex(0xF5F5F5);
        if colors.accent == accent && colors.on_accent == on_accent {
            return false;
        }
        colors.accent = accent;
        colors.accent_hover = accent.lerp(Color::WHITE, 26);
        colors.accent_pressed = accent.lerp(Color::BLACK, 30);
        colors.on_accent = on_accent;
        ui.set_palette(colors);
        true
    }
}

fn show_message(ui: &mut Ui<Msg>, widget: WidgetId, message: &str) {
    ui.set_text(widget, message);
    ui.set_visible(widget, !message.is_empty());
}

fn update_jump(ui: &mut Ui<Msg>, chat: &Chat) {
    let visible = !feed::at_tail(ui, chat.history);
    ui.set_visible(chat.jump, visible);
}

impl<B: Backend + 'static> App for Client<B> {
    type Msg = Msg;

    fn update(&mut self, ui: &mut Ui<Msg>, message: Msg) {
        if self.closing && !matches!(message, Msg::Network) {
            return;
        }
        match message {
            Msg::Login if !self.state.authenticated && !self.state.busy => {
                self.preferences.close(ui);
                self.dispatch(ui, Command::Login);
            }
            Msg::LoadAccount if self.state.authenticated && !self.state.account_loading => {
                self.dispatch(ui, Command::LoadAccount)
            }
            Msg::AddAccount if self.ready() => self.dispatch(ui, Command::AddAccount),
            Msg::SwitchAccount(id) if !self.state.busy && !self.state.account_loading => {
                self.dispatch(ui, Command::SwitchAccount { id })
            }
            Msg::RemoveAccount(id) if !self.state.busy && !self.state.account_loading => {
                self.dispatch(ui, Command::RemoveAccount { id })
            }
            Msg::CancelAccountLogin => self.dispatch(ui, Command::CancelAccountLogin),
            Msg::EditAccountName => self.preferences.edit_name(ui, &self.state, true),
            Msg::CancelAccountName => self.preferences.edit_name(ui, &self.state, false),
            Msg::SaveAccountName if self.ready() => {
                let name = self.preferences.edited_name(ui);
                self.preferences.edit_name(ui, &self.state, false);
                self.dispatch(ui, Command::UpdateAccountName { name });
            }
            Msg::OpenAccountPage(page) => self.dispatch(ui, Command::OpenAccountPage(page)),
            Msg::SignOut if self.state.authenticated && !self.state.busy => {
                self.preferences.close(ui);
                self.dispatch(ui, Command::SignOut);
            }
            Msg::SelectConversation(index) => {
                let id = self.roster.id_at(index);
                if self.state.authenticated
                    && id.is_some()
                    && id != self.state.selected_conversation.as_deref()
                {
                    if let Some(id) = id {
                        self.dispatch(
                            ui,
                            Command::SelectConversation {
                                id: String::from(id),
                                request_id: 0,
                            },
                        );
                    }
                } else {
                    self.roster.render(ui, &self.state);
                }
            }
            Msg::SearchChanged => self.roster.render(ui, &self.state),
            Msg::CloseSearch => self.roster.close_search(ui, &self.state),
            Msg::Roster(action) => match self.roster.action(ui, &self.state, action) {
                Ok(Some(command))
                    if self.ready()
                        || (self.state.authenticated
                            && matches!(command, Command::SelectConversation { .. })) =>
                {
                    self.dispatch(ui, command)
                }
                Err(error) => show_message(ui, self.chat.status, &error),
                _ => {}
            },
            Msg::ClockChanged(tz_minutes, clock_24h) => {
                self.feed.set_clock(
                    ui,
                    self.chat.history,
                    &self.state.messages,
                    vibe_app::format::Clock::new(0, tz_minutes).with_24h(clock_24h),
                );
                update_jump(ui, &self.chat);
            }
            Msg::FocusSearch if self.state.authenticated => {
                if ui.size().w < ui.px(BOTH_PANES_WIDTH) {
                    self.details_visible(ui, false);
                }
                self.sidebar_visible(ui, true);
                self.roster.focus_search(ui);
            }
            Msg::ToggleSidebar => {
                if self.show_details && ui.size().w < ui.px(BOTH_PANES_WIDTH) {
                    self.details_visible(ui, false);
                    self.sidebar_visible(ui, true);
                } else {
                    self.sidebar_visible(ui, !self.show_sidebar);
                }
            }
            Msg::ToggleDetails if self.state.selected_conversation.is_some() => {
                self.details_visible(ui, !self.show_details);
            }
            Msg::CloseDetails => self.details_visible(ui, false),
            Msg::DetailsTab(index) => self.details.set_tab(ui, index, &self.state),
            Msg::OpenPreferences => {
                self.preferences.open(ui, &self.state);
                if self.state.authenticated && !self.state.account_loading {
                    self.dispatch(ui, Command::LoadAccount);
                }
                self.sync_drag_regions(ui);
            }
            Msg::ClosePreferences => {
                self.preferences.close(ui);
                self.sync_drag_regions(ui);
            }
            Msg::PreferencesSection(index) => self.preferences.select_section(ui, index),
            Msg::SetCtrlEnterOnly(value) => {
                let result = self.preferences.set_ctrl_enter_only(value);
                self.preferences
                    .refresh(ui, result.as_ref().err().map(String::as_str));
                ui.set_text_submit_requires_ctrl(
                    self.chat.composer,
                    self.preferences.ctrl_enter_only(),
                );
                if result.is_ok() {
                    self.persist_preferences(ui);
                }
            }
            Msg::SetAppearance(index) => {
                let result = self.preferences.set_appearance(index);
                self.preferences
                    .refresh(ui, result.as_ref().err().map(String::as_str));
                self.preferences.apply_appearance(ui, self.cx.dark());
                self.apply_bot_accent(ui);
                self.preferences.redraw_account(ui);
                self.sync_window_palette(ui);
                self.roster.redraw_avatars(ui);
                self.details.redraw_avatar(ui);
                self.chat
                    .avatar
                    .draw_widget(ui, self.chat.avatar_canvas, false);
                if result.is_ok() {
                    self.persist_preferences(ui);
                }
            }
            Msg::ThemeChanged(dark) => {
                self.preferences.apply_appearance(ui, dark);
                self.apply_bot_accent(ui);
                self.preferences.redraw_account(ui);
                self.sync_window_palette(ui);
                self.roster.redraw_avatars(ui);
                self.details.redraw_avatar(ui);
                self.chat
                    .avatar
                    .draw_widget(ui, self.chat.avatar_canvas, false);
            }
            Msg::Send if self.can_send(ui) => {
                self.dispatch(
                    ui,
                    Command::Send {
                        text: String::from(ui.text(self.chat.composer)),
                    },
                );
            }
            Msg::Attach if self.can_compose() => {
                self.dialogs
                    .file(ui, FileDialog::open().dir(TRANSFER_DIR), Msg::AttachChosen);
            }
            Msg::AttachChosen(Some(path)) if self.can_compose() => {
                self.dispatch(ui, Command::Upload { path })
            }
            Msg::RemoveAttachment(attachment_id) if self.can_compose() => {
                self.dispatch(ui, Command::RemovePendingAttachment { attachment_id });
            }
            Msg::Save(attachment) if self.ready() => self.choose_download(ui, attachment),
            Msg::SaveChosen(path) => {
                if let (Some(path), Some(attachment_id)) = (path, self.pending_download.take()) {
                    self.dispatch(
                        ui,
                        Command::Download {
                            attachment_id,
                            path,
                        },
                    );
                }
            }
            Msg::Copy(text) => ui.request(Request::SetClipboard(text)),
            Msg::Jump => {
                feed::jump(ui, self.chat.history);
                update_jump(ui, &self.chat);
            }
            Msg::Scroll => update_jump(ui, &self.chat),
            Msg::Resized => {
                let following = !ui.is_visible(self.chat.jump);
                self.layout_panes(ui);
                self.preferences.redraw_account(ui);
                self.roster.redraw_avatars(ui);
                self.details.redraw_avatar(ui);
                self.chat
                    .avatar
                    .draw_widget(ui, self.chat.avatar_canvas, false);
                if following {
                    feed::jump(ui, self.chat.history);
                }
                update_jump(ui, &self.chat);
            }
            Msg::Network => self.drain_events(ui),
            Msg::DraftChanged => self.update_controls(ui),
            Msg::Close if !self.closing => {
                if self.pending_preferences == 0 {
                    self.cx.quit(0);
                } else {
                    match self.backend.submit(Command::CloseAfterPending) {
                        Ok(()) => self.closing = true,
                        Err(error) => show_message(ui, self.chat.status, &error),
                    }
                }
            }
            Msg::Dialog(message) => self.dialogs.update(ui, message),
            _ => {}
        }
    }
}

/// Show the native guest window, using the vibeOS compositor for pixels and input.
pub fn run<B: Backend + 'static>(backend: B) -> i32 {
    vibe_app::run(
        WindowOptions::new("Grok Bot", 1120, 730)
            .min_size(665, 420)
            .integrated_titlebar()
            .app("Grok Bot", Icon::Grok),
        move |ui, context| Client::new(ui, context, backend),
    )
}

#[cfg(test)]
#[path = "ui_tests.rs"]
mod tests;
