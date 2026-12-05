//! Locally stored appearance and composer preferences for native Grok.

use alloc::{format, string::String};
use vibe_gfx::draw_text_elided;
use vibe_rt::{
    fs::{self, File},
    process,
};
use vibe_ui::{
    Align, Builder, Icon, Insets, ListModel, PanelStyle, Point, Rect, Row, RowPaint, TextRole,
    Tone, Ui, WidgetId,
};

use crate::{model::AppState, ui::Msg};

#[path = "preferences_account.rs"]
mod account_view;
pub(crate) use account_view::initials as account_initials;

const PATH: &str = "/data/grok-ui.conf";
const SECTIONS: [(&str, Icon); 6] = [
    ("General", Icon::Settings),
    ("Computer", Icon::Monitor),
    ("Permissions", Icon::Shield),
    ("Vault", Icon::Lock),
    ("Usage & billing", Icon::ChartBars),
    ("Updates", Icon::Download),
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum SendKey {
    #[default]
    Enter,
    CtrlEnter,
}

impl SendKey {
    fn name(self) -> &'static str {
        match self {
            Self::Enter => "enter",
            Self::CtrlEnter => "ctrl-enter",
        }
    }

    fn help(self) -> &'static str {
        match self {
            Self::Enter => "Shift+Enter starts a new line.",
            Self::CtrlEnter => "Enter starts a new line.",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Appearance {
    #[default]
    System,
    Light,
    Dark,
}

impl Appearance {
    const OPTIONS: [Self; 3] = [Self::System, Self::Light, Self::Dark];
    const LABELS: [&str; 3] = ["Follow system", "Paper", "Stone"];

    fn name(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }

    fn index(self) -> usize {
        match self {
            Self::System => 0,
            Self::Light => 1,
            Self::Dark => 2,
        }
    }

    fn dark(self, desktop_dark: bool) -> bool {
        match self {
            Self::System => desktop_dark,
            Self::Light => false,
            Self::Dark => true,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Settings {
    send_key: SendKey,
    appearance: Appearance,
}

impl Settings {
    fn parse(bytes: &[u8]) -> Option<Self> {
        let (shortcut, appearance) = core::str::from_utf8(bytes).ok()?.split_once('\n')?;
        let send_key = match shortcut {
            "enter" => SendKey::Enter,
            "ctrl-enter" => SendKey::CtrlEnter,
            _ => return None,
        };
        let appearance = match appearance {
            "" | "system\n" => Appearance::System,
            "light\n" => Appearance::Light,
            "dark\n" => Appearance::Dark,
            _ => return None,
        };
        Some(Self {
            send_key,
            appearance,
        })
    }

    fn encode(self) -> String {
        format!("{}\n{}\n", self.send_key.name(), self.appearance.name())
    }
}

#[derive(Debug, Default)]
pub(crate) struct Preferences {
    settings: Settings,
    control: Option<PreferenceWidgets>,
    account_snapshot: Option<account_view::Snapshot>,
    account_view: account_view::AccountView,
    editing_name: bool,
}

#[derive(Debug, Default)]
struct PreferenceWidgets {
    navigation: WidgetId,
    title: WidgetId,
    body: WidgetId,
    groups: [WidgetId; 2],
    headings: [WidgetId; 2],
    appearance: WidgetId,
    toggle: WidgetId,
    help: WidgetId,
    error: WidgetId,
    section_note: WidgetId,
    account: WidgetId,
    usage: WidgetId,
}

impl Preferences {
    pub(crate) fn load() -> Self {
        Self {
            settings: read_settings().unwrap_or_default(),
            control: None,
            account_snapshot: None,
            account_view: account_view::AccountView::default(),
            editing_name: false,
        }
    }

    pub(crate) fn ctrl_enter_only(&self) -> bool {
        self.settings.send_key == SendKey::CtrlEnter
    }

    pub(crate) fn open(&mut self, ui: &mut Ui<Msg>, state: &AppState) {
        self.editing_name = false;
        let mut widgets = PreferenceWidgets::default();
        let mut account = account_view::AccountView::default();
        ui.open_modal(|b| {
            b.stack().fill().padding(22).children(|b| {
                // The spacer gives the centered modal its preferred size. The card
                // stretches to the space the layout can actually fit after a resize.
                b.spacer().size(900, 690).align(Align::Center);
                b.card().style(PanelStyle::Modal).padding(0).children(|b| {
                    b.row().fill().align_items(Align::Stretch).children(|b| {
                        preferences_navigation(b, &mut widgets);
                        b.separator();
                        preferences_content(b, self.settings, state, &mut widgets, &mut account);
                    });
                });
            });
        });
        ui.set_selected(widgets.navigation, Some(0));
        ui.focus(widgets.navigation);
        self.control = Some(widgets);
        self.account_snapshot = Some(account_view::Snapshot::from_state(state));
        self.account_view = account;
        self.account_view.paint(ui);
    }

    pub(crate) fn update_account(&mut self, ui: &mut Ui<Msg>, state: &AppState) {
        let Some(widgets) = &self.control else {
            return;
        };
        if self
            .account_snapshot
            .as_ref()
            .is_some_and(|snapshot| snapshot.matches(state))
        {
            return;
        }
        if self
            .account_snapshot
            .as_ref()
            .is_some_and(|snapshot| snapshot.identity_changed(state))
        {
            self.editing_name = false;
        }
        let editing_text = (self.editing_name && self.account_view.name_input != WidgetId::NONE)
            .then(|| String::from(ui.text(self.account_view.name_input)));
        let editing_focused = ui.focused() == Some(self.account_view.name_input);
        let mut account = account_view::AccountView::default();
        ui.rebuild(widgets.account, |b| {
            account = account_view::AccountView::build(b, state, self.editing_name)
        });
        self.account_snapshot = Some(account_view::Snapshot::from_state(state));
        self.account_view = account;
        if let Some(text) = editing_text {
            ui.set_text(self.account_view.name_input, &text);
            if editing_focused {
                ui.focus(self.account_view.name_input);
            }
        }
        self.account_view.paint(ui);
        ui.rebuild(widgets.usage, |b| account_view::usage(b, state));
    }

    pub(crate) fn edit_name(&mut self, ui: &mut Ui<Msg>, state: &AppState, editing: bool) {
        self.editing_name = editing;
        self.account_snapshot = None;
        self.update_account(ui, state);
        if editing {
            ui.focus(self.account_view.name_input);
            let len = ui.text(self.account_view.name_input).len();
            ui.select_text(self.account_view.name_input, 0..len);
        }
    }

    pub(crate) fn edited_name(&self, ui: &Ui<Msg>) -> String {
        ui.text(self.account_view.name_input).trim().into()
    }

    pub(crate) fn redraw_account(&self, ui: &mut Ui<Msg>) {
        self.account_view.paint(ui);
    }

    pub(crate) fn select_section(&self, ui: &mut Ui<Msg>, index: usize) {
        let (Some(widgets), Some(&(title, _))) = (&self.control, SECTIONS.get(index)) else {
            return;
        };
        ui.set_text(widgets.title, title);
        for (&panel, &heading) in widgets.groups.iter().zip(&widgets.headings) {
            ui.set_visible(panel, index == 0);
            ui.set_visible(heading, index == 0);
        }
        let note = match index {
            1 => "Open a bot’s Activity panel to view its computer.",
            2 => "Permissions are managed by your Grok account.",
            3 => "Vault items are managed by your Grok account.",
            4 => "Usage and billing are managed by your Grok account.",
            5 => "Install the latest GrokOS release to update the native app.",
            _ => "",
        };
        ui.set_text(widgets.section_note, note);
        ui.set_visible(widgets.section_note, index != 0 && index != 4);
        ui.set_visible(widgets.usage, index == 4);
        ui.scroll_to(widgets.body, 0);
    }

    pub(crate) fn set_ctrl_enter_only(&mut self, value: bool) -> Result<(), String> {
        let key = if value {
            SendKey::CtrlEnter
        } else {
            SendKey::Enter
        };
        self.settings = Settings {
            send_key: key,
            ..self.settings
        };
        Ok(())
    }

    pub(crate) fn set_appearance(&mut self, index: usize) -> Result<(), String> {
        let appearance = *Appearance::OPTIONS
            .get(index)
            .ok_or("Choose a valid appearance.")?;
        self.settings = Settings {
            appearance,
            ..self.settings
        };
        Ok(())
    }

    pub(crate) fn encoded(&self) -> String {
        self.settings.encode()
    }

    pub(crate) fn apply_appearance(&self, ui: &mut Ui<Msg>, desktop_dark: bool) {
        let dark = self.settings.appearance.dark(desktop_dark);
        let theme = vibe_app::theme(ui.theme().fonts, dark).scaled(ui.scale());
        if ui.theme().dark != dark {
            ui.set_theme(theme);
        } else {
            // A desktop theme event may arrive after the toolkit has already switched.
            // Reapply all colour roles without discarding unchanged text-layout caches.
            ui.set_palette(theme.colors);
        }
    }

    pub(crate) fn refresh(&self, ui: &mut Ui<Msg>, error: Option<&str>) {
        if let Some(widgets) = &self.control {
            ui.set_selected(widgets.appearance, Some(self.settings.appearance.index()));
            ui.set_checked(widgets.toggle, self.ctrl_enter_only());
            ui.set_text(widgets.help, self.settings.send_key.help());
            ui.set_text(widgets.error, error.unwrap_or_default());
            ui.set_visible(widgets.error, error.is_some());
        }
    }

    pub(crate) fn close(&mut self, ui: &mut Ui<Msg>) {
        self.control = None;
        ui.close_modal();
    }
}

struct SettingsNavigation;

impl ListModel for SettingsNavigation {
    fn len(&self) -> usize {
        SECTIONS.len()
    }
    fn row<'a>(&'a self, index: usize, row: &mut Row<'a>) {
        row.cell(SECTIONS[index].0);
    }
    fn paint_row(&self, index: usize, cx: &mut RowPaint<'_, '_>) -> bool {
        let t = cx.theme;
        let r = cx.rect;
        cx.canvas.fill_rect(r, t.colors.bg);
        if cx.selected || cx.hovered {
            cx.canvas
                .fill_rounded_rect(r.inset(t.px(1), t.px(2)), t.pxf(9.0), t.colors.control);
        }
        let icon = Rect::new(
            r.x + t.px(10),
            r.y + (r.h - t.px(20)) / 2,
            t.px(20),
            t.px(20),
        );
        cx.icons
            .draw_centered(cx.canvas, SECTIONS[index].1, icon, t.px(20), t.colors.text);
        let style = TextRole::Body.style(t, t.colors.text);
        let metrics = style.line_metrics();
        let baseline = r.y as f32 + (r.h as f32 + metrics.ascent - metrics.descent) * 0.5;
        draw_text_elided(
            cx.canvas,
            cx.glyphs,
            &style,
            Point::new(r.x + t.px(44), baseline as i32),
            SECTIONS[index].0,
            (r.w - t.px(50)) as f32,
        );
        true
    }
}

fn preferences_navigation(b: &mut Builder<'_, Msg>, widgets: &mut PreferenceWidgets) {
    b.column()
        .width(196)
        .insets(Insets::new(12, 14, 12, 16))
        .children(|b| {
            b.list(SettingsNavigation)
                .transparent()
                .row_height(35)
                .fill()
                .on_select(Msg::PreferencesSection)
                .bind(&mut widgets.navigation);
        });
}

fn preferences_content(
    b: &mut Builder<'_, Msg>,
    settings: Settings,
    state: &AppState,
    widgets: &mut PreferenceWidgets,
    account: &mut account_view::AccountView,
) {
    b.column()
        .fill()
        .insets(Insets::new(32, 24, 24, 20))
        .spacing(24)
        .children(|b| {
            b.row().spacing(8).children(|b| {
                b.heading(SECTIONS[0].0).fill().bind(&mut widgets.title);
                b.icon_button(Icon::Close)
                    .flat()
                    .tooltip("Close settings (Escape)")
                    .cancel_button()
                    .on_click(Msg::ClosePreferences);
            });
            b.scroll()
                .fill()
                .insets(Insets::new(0, 0, 8, 0))
                .spacing(24)
                .bind(&mut widgets.body)
                .children(|b| {
                    b.label("")
                        .wrap()
                        .visible(false)
                        .bind(&mut widgets.section_note);
                    account_group(b, state, widgets, account);
                    appearance_group(b, settings, widgets);
                    b.column()
                        .visible(false)
                        .bind(&mut widgets.usage)
                        .children(|b| account_view::usage(b, state));
                    b.label("")
                        .tone(Tone::Danger)
                        .wrap()
                        .visible(false)
                        .bind(&mut widgets.error);
                });
        });
}

fn account_group(
    b: &mut Builder<'_, Msg>,
    state: &AppState,
    widgets: &mut PreferenceWidgets,
    account: &mut account_view::AccountView,
) {
    b.column()
        .spacing(8)
        .bind(&mut widgets.groups[0])
        .children(|b| {
            b.caption("Account").bind(&mut widgets.headings[0]);
            b.column().bind(&mut widgets.account).children(|b| {
                *account = account_view::AccountView::build(b, state, false);
            });
        });
}

fn appearance_group(b: &mut Builder<'_, Msg>, settings: Settings, widgets: &mut PreferenceWidgets) {
    b.column()
        .spacing(6)
        .bind(&mut widgets.groups[1])
        .children(|b| {
            b.caption("Appearance").bind(&mut widgets.headings[1]);
            b.card().padding(16).spacing(20).children(|b| {
                b.row().height(42).spacing(10).children(|b| {
                    b.label("Theme").fill();
                    b.dropdown(&Appearance::LABELS, settings.appearance.index())
                        .on_select(Msg::SetAppearance)
                        .bind(&mut widgets.appearance);
                });
                b.row().spacing(14).children(|b| {
                    b.column().fill().spacing(4).children(|b| {
                        b.label("Send with Ctrl+Enter");
                        b.caption(settings.send_key.help())
                            .wrap()
                            .bind(&mut widgets.help);
                    });
                    b.switch(settings.send_key == SendKey::CtrlEnter)
                        .on_toggle(Msg::SetCtrlEnterOnly)
                        .bind(&mut widgets.toggle);
                });
            });
        });
}

fn read_settings() -> Option<Settings> {
    let file = File::open(PATH).ok()?;
    let metadata = file.metadata().ok()?;
    // Read one byte beyond the longest valid encoding to reject oversized files.
    let mut bytes = [0; b"ctrl-enter\nsystem\n".len() + 1];
    let len = usize::try_from(metadata.len()).ok()?;
    if !metadata.is_file() || len >= bytes.len() {
        return None;
    }
    file.read_exact(&mut bytes[..len]).ok()?;
    if file.read(&mut bytes[len..len + 1]).ok()? != 0 {
        return None;
    }
    Settings::parse(&bytes[..len])
}

pub(crate) fn persist_settings(contents: &str) -> Result<(), String> {
    let settings = Settings::parse(contents.as_bytes()).ok_or("Invalid UI settings.")?;
    save_settings(settings).map_err(|error| {
        vibe_rt::println!("grok: could not persist UI settings ({error:?})");
        "Settings could not be saved.".into()
    })
}

fn save_settings(settings: Settings) -> vibe_rt::Result<()> {
    // Separate scratch files keep writes from different windows atomic.
    let temporary = format!("{PATH}.{}.tmp", process::pid());
    let file = File::create(&temporary)?;
    let written = file.write_all(settings.encode().as_bytes());
    drop(file);
    let renamed = written.and_then(|()| fs::rename(&temporary, PATH));
    if let Err(error) = renamed {
        let _ = fs::remove_file(&temporary);
        return Err(error);
    }
    fs::sync()
}

#[cfg(test)]
mod tests {
    use vibe_ui::{Event, Fonts, Key, Modifiers, Size, Theme, Ui, leak_font};

    use super::{Appearance, Preferences, SendKey, Settings, persist_settings};
    use crate::ui::Msg;

    #[test]
    fn settings_keeps_selection_and_focus_when_resizing_to_the_minimum_window_size() {
        let font = leak_font(include_bytes!("../../../../assets/fonts/Lato-Regular.ttf"))
            .expect("bundled font parses");
        let theme = Theme::dark(Fonts {
            ui: font,
            light: font,
            mono: font,
        });
        let mut ui = Ui::new(theme, Size::new(1120, 730));
        let mut preferences = Preferences::default();
        preferences.open(
            &mut ui,
            &crate::model::AppState {
                authenticated: true,
                ..Default::default()
            },
        );

        let widgets = preferences.control.as_ref().expect("settings dialog");
        let navigation = ui.rect(widgets.navigation);
        let body = ui.rect(widgets.body);
        assert!(navigation.right() < body.x);
        assert!(body.bottom() <= ui.size().h);
        assert_eq!(ui.focused(), Some(widgets.navigation));
        assert_eq!(ui.selected(widgets.navigation), Some(0));
        assert!(widgets.groups.iter().all(|&group| ui.is_visible(group)));

        ui.handle_event(
            Event::KeyDown {
                key: Key::Down,
                mods: Modifiers::NONE,
            },
            10,
        );
        let Some(Msg::PreferencesSection(index)) = ui.next_message() else {
            panic!("the down arrow should select the Computer section");
        };
        assert_eq!(index, 1);
        preferences.select_section(&mut ui, index);
        assert_eq!(ui.text(widgets.title), "Computer");
        assert!(!ui.is_visible(widgets.appearance));
        assert!(ui.is_visible(widgets.section_note));
        preferences.select_section(&mut ui, 0);
        ui.set_selected(widgets.navigation, Some(0));

        ui.focus(widgets.appearance);
        ui.handle_event(Event::Resize(Size::new(665, 420)), 20);
        let shrunk_body = ui.rect(widgets.body);
        assert!(shrunk_body.w < body.w && shrunk_body.h < body.h);
        assert!(shrunk_body.right() < ui.size().w);
        assert!(shrunk_body.bottom() < ui.size().h);
        assert_eq!(ui.selected(widgets.navigation), Some(0));
        assert_eq!(ui.focused(), Some(widgets.appearance));
        assert_eq!(ui.text(widgets.title), "General");

        ui.handle_event(
            Event::KeyDown {
                key: Key::Escape,
                mods: Modifiers::NONE,
            },
            30,
        );
        assert!(matches!(ui.next_message(), Some(Msg::ClosePreferences)));
        preferences.close(&mut ui);
        assert!(!ui.modal_open());
    }

    #[test]
    fn appearance_rebuilds_surface_roles_even_when_mode_already_matches() {
        let font = leak_font(include_bytes!("../../../../assets/fonts/Lato-Regular.ttf"))
            .expect("bundled font parses");
        let fonts = Fonts {
            ui: font,
            light: font,
            mono: font,
        };
        let mut theme = Theme::dark(fonts);
        theme.colors.sidebar = vibe_ui::Color::WHITE;
        theme.colors.accent = vibe_ui::Color::BLACK;
        let mut ui = Ui::<Msg>::new(theme, Size::new(320, 240));
        let mut preferences = Preferences::default();
        preferences.apply_appearance(&mut ui, true);
        assert_eq!(ui.theme().colors, vibe_app::theme(fonts, true).colors);
        preferences.set_appearance(1).expect("light option");
        preferences.apply_appearance(&mut ui, true);
        assert!(!ui.theme().dark);
        assert_eq!(ui.theme().colors, vibe_app::theme(fonts, false).colors);
        preferences.set_appearance(2).expect("dark option");
        preferences.apply_appearance(&mut ui, false);
        assert_eq!(ui.theme().colors, vibe_app::theme(fonts, true).colors);
    }

    #[test]
    fn appearance_and_send_shortcut_round_trip() {
        for appearance in Appearance::OPTIONS {
            for send_key in [SendKey::Enter, SendKey::CtrlEnter] {
                let settings = Settings {
                    send_key,
                    appearance,
                };
                assert_eq!(
                    Settings::parse(settings.encode().as_bytes()),
                    Some(settings)
                );
            }
        }
    }

    #[test]
    fn preference_changes_update_memory_before_persistence() {
        let mut preferences = Preferences::default();
        preferences
            .set_ctrl_enter_only(true)
            .expect("valid shortcut");
        preferences.set_appearance(2).expect("valid appearance");
        assert!(preferences.ctrl_enter_only());
        assert_eq!(preferences.encoded(), "ctrl-enter\ndark\n");

        assert!(preferences.set_appearance(3).is_err());
        assert_eq!(preferences.encoded(), "ctrl-enter\ndark\n");

        preferences
            .set_ctrl_enter_only(false)
            .expect("valid shortcut");
        preferences.set_appearance(1).expect("valid appearance");
        assert_eq!(preferences.encoded(), "enter\nlight\n");
    }

    #[test]
    fn persistence_rejects_invalid_settings_before_opening_a_file() {
        for contents in ["", "enter", "enter\nunknown\n", "enter\ndark\nextra", "\0"] {
            assert_eq!(
                persist_settings(contents).unwrap_err(),
                "Invalid UI settings."
            );
        }
    }

    #[test]
    fn an_older_shortcut_setting_inherits_the_desktop_appearance() {
        assert_eq!(
            Settings::parse(b"ctrl-enter\n"),
            Some(Settings {
                send_key: SendKey::CtrlEnter,
                appearance: Appearance::System,
            }),
        );
        assert_eq!(Settings::parse(b"ctrl-enter\nenter\n"), None);
        assert_eq!(Settings::parse(b"ctrl"), None);
    }

    fn account_ui() -> (Ui<Msg>, Preferences, crate::model::AppState) {
        let font = leak_font(include_bytes!("../../../../assets/fonts/Lato-Regular.ttf"))
            .expect("bundled font parses");
        let mut ui = Ui::new(
            Theme::dark(Fonts {
                ui: font,
                light: font,
                mono: font,
            }),
            Size::new(1120, 730),
        );
        let mut preferences = Preferences::default();
        let state = crate::model::AppState {
            authenticated: true,
            account_loading: true,
            ..Default::default()
        };
        preferences.open(&mut ui, &state);
        (ui, preferences, state)
    }

    fn loaded_account() -> crate::account::AccountSettings {
        crate::account::AccountSettings {
            identity: crate::account::AccountIdentity {
                id: "account-one".into(),
                name: "Avery Brooks".into(),
                email: "avery@example.test".into(),
                team: Some("Studio".into()),
            },
            ..Default::default()
        }
    }

    #[test]
    fn account_identity_updates_in_open_settings_without_losing_other_control_focus() {
        let (mut ui, mut preferences, mut state) = account_ui();
        let appearance = preferences.control.as_ref().unwrap().appearance;
        ui.focus(appearance);
        state.account_loading = false;
        state.account = Some(loaded_account());
        preferences.update_account(&mut ui, &state);
        assert!(ui.modal_open());
        assert_eq!(ui.text(preferences.account_view.name_label), "Avery Brooks");
        assert_eq!(
            ui.text(preferences.account_view.email_label),
            "avery@example.test"
        );
        assert_eq!(ui.focused(), Some(appearance));
        let add = ui.rect(preferences.account_view.add_account);
        let pos = vibe_ui::Point::new(add.x + add.w / 2, add.y + add.h / 2);
        ui.handle_event(
            Event::PointerDown {
                pos,
                button: vibe_ui::MouseButton::Left,
                mods: Modifiers::NONE,
            },
            1,
        );
        ui.handle_event(
            Event::PointerUp {
                pos,
                button: vibe_ui::MouseButton::Left,
            },
            2,
        );
        assert!(matches!(ui.next_message(), Some(Msg::AddAccount)));
        state.account.as_mut().unwrap().identity.name = "Avery Lake".into();
        preferences.update_account(&mut ui, &state);
        assert_eq!(ui.text(preferences.account_view.name_label), "Avery Lake");
    }

    #[test]
    fn account_name_draft_survives_background_account_state_updates() {
        let (mut ui, mut preferences, mut state) = account_ui();
        state.account_loading = false;
        state.account = Some(loaded_account());
        preferences.update_account(&mut ui, &state);
        preferences.edit_name(&mut ui, &state, true);
        ui.set_text(preferences.account_view.name_input, "Avery New");
        state.account_loading = true;
        preferences.update_account(&mut ui, &state);
        assert_eq!(preferences.edited_name(&ui), "Avery New");
        assert_eq!(ui.focused(), Some(preferences.account_view.name_input));
        preferences.edit_name(&mut ui, &state, false);
        assert_eq!(ui.text(preferences.account_view.name_label), "Avery Brooks");
    }

    #[test]
    fn switching_accounts_discards_a_name_draft_for_the_previous_identity() {
        let (mut ui, mut preferences, mut state) = account_ui();
        state.account_loading = false;
        state.account = Some(loaded_account());
        preferences.update_account(&mut ui, &state);
        preferences.edit_name(&mut ui, &state, true);
        ui.set_text(preferences.account_view.name_input, "Old account draft");
        state.account_generation += 1;
        let identity = &mut state.account.as_mut().unwrap().identity;
        identity.id = "account-two".into();
        identity.name = "Morgan Lee".into();
        preferences.update_account(&mut ui, &state);
        assert!(!preferences.editing_name);
        assert_eq!(ui.text(preferences.account_view.name_label), "Morgan Lee");
        assert_eq!(preferences.account_view.name_input, vibe_ui::WidgetId::NONE);
    }
}
