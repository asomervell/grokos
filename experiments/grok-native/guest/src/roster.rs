//! Native bot navigation, search, pins, and named conversation groups.

use alloc::{
    collections::{BTreeMap, BTreeSet},
    string::String,
    vec::Vec,
};
use vibe_gfx::draw_text_elided;
use vibe_ui::{
    Align, Builder, ButtonStyle, CanvasDraw, Color, Icon, Insets, Justify, ListModel, PanelStyle,
    Point, Rect, Row, RowPaint, TextAlign, TextRole, Tone, Ui, WidgetId,
};

use crate::{
    Conversation,
    avatar::Avatar,
    model::AppState,
    roster_settings::{SidebarSettings, agent_id},
    ui::Msg,
};

#[path = "roster_actions.rs"]
mod actions;
use actions::GroupDialog;
pub(crate) use actions::RosterAction;

const SIDEBAR_WIDTH: i32 = 350;
const BOT_ROW_HEIGHT: i32 = 51;
const BOT_AVATAR_SIZE: i32 = 34;
const BOT_TEXT_INSET: i32 = 54;
const PROMINENT_PIN_COUNT: usize = 3;
const PIN_TILE_WIDTH: i32 = 102;
const PIN_TILE_HEIGHT: i32 = 96;
const PIN_AVATAR_SIZE: i32 = 64;

#[derive(Default)]
pub(crate) struct Roster {
    panel: WidgetId,
    menu: WidgetId,
    header: WidgetId,
    account_name: WidgetId,
    account_initials: WidgetId,
    search_open: bool,
    search: WidgetId,
    search_field: WidgetId,
    pinned_row: WidgetId,
    pin_buttons: Vec<WidgetId>,
    pin_avatars: Vec<WidgetId>,
    pinned: Vec<Conversation>,
    selected_pin: Option<usize>,
    list: WidgetId,
    empty: WidgetId,
    order: Vec<String>,
    rows: Vec<Entry>,
    edit: Option<GroupDialog>,
}

impl Roster {
    pub(crate) fn build(b: &mut Builder<'_, Msg>) -> Self {
        let mut roster = Self::default();
        roster.panel = b
            .column()
            .width(SIDEBAR_WIDTH)
            .style(PanelStyle::Sidebar)
            .insets(Insets::new(16, 0, 16, 12))
            .spacing(14)
            .children(|b| {
                b.row()
                    .height(56)
                    .spacing(10)
                    .bind(&mut roster.header)
                    .children(|b| {
                        b.spacer().width(88);
                        b.spacer().fill();
                        b.icon_button(Icon::Search)
                            .style(ButtonStyle::Secondary)
                            .size(36, 36)
                            .tooltip("Search conversations (Ctrl+F)")
                            .on_click(Msg::FocusSearch);
                        b.icon_button(Icon::Plus)
                            .style(ButtonStyle::Secondary)
                            .size(36, 36)
                            .tooltip("Add or organize conversations")
                            .on_click(Msg::Roster(RosterAction::Menu))
                            .bind(&mut roster.menu);
                    });
                roster.search = b.row().spacing(6).visible(false).children(|b| {
                    b.text_field("")
                        .fill()
                        .placeholder("Search conversations")
                        .tooltip("Search conversations (Ctrl+F)")
                        .on_change(Msg::SearchChanged)
                        .on_submit(Msg::Roster(RosterAction::SearchSubmit))
                        .bind(&mut roster.search_field);
                    b.icon_button(Icon::Close)
                        .flat()
                        .size(28, 28)
                        .tooltip("Close search")
                        .on_click(Msg::CloseSearch);
                });
                roster.pinned_row = b
                    .row()
                    .justify(Justify::Center)
                    .spacing(6)
                    .visible(false)
                    .id();
                b.list(Rows::default())
                    .fill()
                    .transparent()
                    .row_height(BOT_ROW_HEIGHT)
                    .on_select(|index| Msg::Roster(RosterAction::Select(index)))
                    .on_activate(|index| Msg::Roster(RosterAction::Activate(index)))
                    .on_context_menu(|index| Msg::Roster(RosterAction::Context(index)))
                    .visible(false)
                    .bind(&mut roster.list);
                b.caption("").wrap().visible(false).bind(&mut roster.empty);
                b.row().height(44).spacing(10).children(|b| {
                    b.stack().size(36, 36).children(|b| {
                        b.button("")
                            .size(36, 36)
                            .tooltip("Account settings")
                            .on_click(Msg::OpenPreferences);
                        b.label("?")
                            .align(Align::Center)
                            .bind(&mut roster.account_initials);
                    });
                    b.stack().fill().children(|b| {
                        b.row().children(|b| {
                            b.label("Account").bind(&mut roster.account_name);
                            b.spacer().fill();
                        });
                        b.button("")
                            .flat()
                            .tooltip("Account settings")
                            .on_click(Msg::OpenPreferences);
                    });
                    b.icon_button(Icon::Grid)
                        .size(36, 36)
                        .tooltip("Settings")
                        .on_click(Msg::OpenPreferences);
                });
            });
        roster
    }

    pub(crate) fn render(&mut self, ui: &mut Ui<Msg>, state: &AppState) {
        let name = state
            .account
            .as_ref()
            .map(|account| {
                if account.identity.name.is_empty() {
                    account.identity.email.as_str()
                } else {
                    account.identity.name.as_str()
                }
            })
            .filter(|value| !value.is_empty())
            .unwrap_or("Account");
        ui.set_text(self.account_name, name);
        let initials = state
            .account
            .as_ref()
            .map(|account| {
                crate::preferences::account_initials(
                    &account.identity.name,
                    &account.identity.email,
                )
            })
            .unwrap_or_else(|| String::from("?"));
        ui.set_text(self.account_initials, &initials);
        if !state.authenticated {
            ui.set_text(self.search_field, "");
            self.edit = None;
        }
        if !state.authenticated {
            self.search_open = false;
        }
        ui.set_visible(self.search, state.authenticated && self.search_open);
        ui.set_visible(self.menu, state.authenticated && state.sidebar.is_some());
        ui.set_enabled(self.menu, !state.busy);
        let ordered = keep_order(&self.order, &state.conversations);
        self.order = ordered
            .iter()
            .map(|conversation| conversation.id.clone())
            .collect();
        let query = if self.search_open {
            ui.text(self.search_field).trim().to_lowercase()
        } else {
            String::new()
        };
        let mut rows = roster_entries(ordered, &query, state.sidebar.as_ref());
        let pinned = if query.is_empty() {
            promoted_pins(&mut rows)
        } else {
            Vec::new()
        };
        self.render_pins(ui, state, pinned);
        if self.rows != rows {
            if let Some(model) = ui.list_model_mut::<Rows>(self.list) {
                model.0 = rows.iter().map(RowDisplay::from).collect();
            }
            self.rows = rows;
        }
        let empty = self.rows.is_empty();
        ui.set_visible(self.list, state.authenticated && !empty);
        let selected = state.selected_conversation.as_ref().and_then(|id| {
            self.rows
                .iter()
                .position(|entry| entry.conversation_id() == Some(id.as_str()))
        });
        // Reasserting the same list selection would scroll it back into view during sync.
        if ui.selected(self.list) != selected && !ui.popup_open() {
            ui.rect(self.list);
            ui.set_selected(self.list, selected);
        }

        ui.set_visible(
            self.empty,
            state.authenticated && empty && self.pinned.is_empty(),
        );
        if empty {
            let label = if query.is_empty() {
                "No conversations yet"
            } else {
                "No matching conversations"
            };
            ui.set_text(self.empty, label);
        }
    }

    pub(crate) fn id_at(&self, index: usize) -> Option<&str> {
        self.rows.get(index)?.conversation_id()
    }

    pub(crate) fn set_visible(&self, ui: &mut Ui<Msg>, visible: bool) {
        let showing = visible && !ui.is_visible(self.panel);
        ui.set_visible(self.panel, visible);
        if showing {
            self.redraw_avatars(ui);
        }
    }

    pub(crate) fn redraw_avatars(&self, ui: &mut Ui<Msg>) {
        if ui.is_visible(self.pinned_row) {
            for (index, (&id, bot)) in self.pin_avatars.iter().zip(&self.pinned).enumerate() {
                Avatar::for_bot(bot).draw_widget(ui, id, Some(index) == self.selected_pin);
            }
        }
    }

    pub(crate) fn focus_search(&mut self, ui: &mut Ui<Msg>) {
        self.search_open = true;
        ui.set_visible(self.search, true);
        if ui.is_visible(self.search_field) {
            ui.focus(self.search_field);
            let length = ui.text(self.search_field).len();
            ui.select_text(self.search_field, 0..length);
        }
    }

    pub(crate) fn close_search(&mut self, ui: &mut Ui<Msg>, state: &AppState) {
        self.search_open = false;
        ui.set_text(self.search_field, "");
        self.render(ui, state);
    }

    pub(crate) fn drag_region(&self, ui: &mut Ui<Msg>) -> Option<Rect> {
        if !ui.is_visible(self.panel) {
            return None;
        }
        let r = ui.rect(self.header);
        Some(Rect::new(
            r.x + ui.px(72),
            r.y,
            (r.w - ui.px(160)).max(0),
            r.h,
        ))
    }

    fn render_pins(&mut self, ui: &mut Ui<Msg>, state: &AppState, pinned: Vec<Conversation>) {
        ui.set_visible(self.pinned_row, state.authenticated && !pinned.is_empty());
        let selected = pinned.iter().position(|conversation| {
            Some(&conversation.id) == state.selected_conversation.as_ref()
        });
        let content_changed = self.pinned.len() != pinned.len()
            || self.pinned.iter().zip(&pinned).any(|(before, after)| {
                before.id != after.id
                    || before.title != after.title
                    || before.avatar != after.avatar
            });
        let selection_changed = self.selected_pin != selected;
        if content_changed {
            let focused = ui
                .focused()
                .and_then(|focused| {
                    self.pin_buttons
                        .iter()
                        .position(|&button| button == focused)
                })
                .and_then(|index| self.pinned.get(index))
                .and_then(|previous| pinned.iter().position(|current| current.id == previous.id));
            self.pin_buttons.clear();
            self.pin_avatars.clear();
            ui.rebuild(self.pinned_row, |b| {
                for (index, conversation) in pinned.iter().enumerate() {
                    let (button, avatar) = pinned_bot(b, conversation, Some(index) == selected);
                    self.pin_buttons.push(button);
                    self.pin_avatars.push(avatar);
                }
            });
            if let Some(index) = focused {
                ui.focus(self.pin_buttons[index]);
            }
        } else if selection_changed {
            for (index, &button) in self.pin_buttons.iter().enumerate() {
                ui.set_button_style(
                    button,
                    ButtonStyle::Tile {
                        selected: Some(index) == selected,
                    },
                );
            }
        }
        self.pinned = pinned;
        self.selected_pin = selected;
        if content_changed || selection_changed {
            self.redraw_avatars(ui);
        }
    }
}

fn pinned_bot(
    b: &mut Builder<'_, Msg>,
    conversation: &Conversation,
    selected: bool,
) -> (WidgetId, WidgetId) {
    let mut id = WidgetId::NONE;
    let mut avatar = WidgetId::NONE;
    b.stack()
        .size(PIN_TILE_WIDTH, PIN_TILE_HEIGHT)
        .children(|b| {
            // Paint the native tile behind its content, keeping one hit target and tab stop.
            b.button("")
                .tile(selected)
                .on_click(Msg::Roster(RosterAction::OpenPinned(
                    conversation.id.clone(),
                )))
                .bind(&mut id);
            b.column()
                .align(Align::Center)
                .align_items(Align::Center)
                .spacing(6)
                .children(|b| {
                    b.canvas(Color::TRANSPARENT)
                        .passive()
                        .size(PIN_AVATAR_SIZE, PIN_AVATAR_SIZE)
                        .bind(&mut avatar);
                    b.label(&conversation.title)
                        .small()
                        .width(PIN_TILE_WIDTH - 10)
                        .text_align(TextAlign::Center);
                });
        });
    (id, avatar)
}

fn promoted_pins(rows: &mut Vec<Entry>) -> Vec<Conversation> {
    if !matches!(rows.first(), Some(Entry::Pinned)) {
        return Vec::new();
    }
    let count = rows[1..]
        .iter()
        .take(PROMINENT_PIN_COUNT)
        .take_while(|entry| entry.conversation_id().is_some())
        .count();
    let pinned = rows
        .drain(1..1 + count)
        .filter_map(|entry| match entry {
            Entry::Bot { conversation, .. } => Some(conversation),
            _ => None,
        })
        .collect();
    if rows.get(1).and_then(Entry::conversation_id).is_none() {
        rows.remove(0);
    }
    pinned
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Entry {
    Pinned,
    Group {
        id: String,
        name: String,
    },
    Other,
    Bot {
        conversation: Conversation,
        agent: Option<String>,
    },
}

impl Entry {
    fn conversation_id(&self) -> Option<&str> {
        match self {
            Self::Bot { conversation, .. } => Some(&conversation.id),
            _ => None,
        }
    }
}

fn roster_entries(
    ordered: Vec<Conversation>,
    query: &str,
    settings: Option<&SidebarSettings>,
) -> Vec<Entry> {
    let bots: Vec<_> = ordered
        .into_iter()
        .filter_map(|mut conversation| {
            conversation.title = display_title(&conversation.title);
            if query.is_empty() || conversation.title.to_lowercase().contains(query) {
                let agent = agent_id(&conversation.id);
                Some(Entry::Bot {
                    conversation,
                    agent,
                })
            } else {
                None
            }
        })
        .collect();
    let Some(settings) = settings else {
        return bots;
    };
    let mut by_agent: BTreeMap<&str, Vec<&Entry>> = BTreeMap::new();
    for bot in &bots {
        if let Entry::Bot {
            agent: Some(agent), ..
        } = bot
        {
            by_agent.entry(agent).or_default().push(bot);
        }
    }
    let mut assigned = BTreeSet::new();
    let mut rows = Vec::new();
    let pinned = listed_bots(&mut by_agent, &settings.pinned_agent_ids, &mut assigned);
    if !pinned.is_empty() {
        rows.push(Entry::Pinned);
        rows.extend(pinned);
    }
    for section in &settings.sections {
        let members = listed_bots(&mut by_agent, &section.agent_ids, &mut assigned);
        if query.is_empty() || !members.is_empty() {
            rows.push(Entry::Group {
                id: section.id.clone(),
                name: display_title(&section.name),
            });
            rows.extend(members);
        }
    }
    let has_other = bots.iter().any(|bot| {
        bot.conversation_id()
            .is_some_and(|id| !assigned.contains(id))
    });
    if !rows.is_empty() && has_other {
        rows.push(Entry::Other);
    }
    rows.extend(
        bots.iter()
            .filter(|bot| {
                bot.conversation_id()
                    .is_some_and(|id| !assigned.contains(id))
            })
            .cloned(),
    );
    rows
}

fn listed_bots<'a>(
    by_agent: &mut BTreeMap<&str, Vec<&'a Entry>>,
    ids: &[String],
    assigned: &mut BTreeSet<&'a str>,
) -> Vec<Entry> {
    ids.iter()
        .filter_map(|id| by_agent.remove(id.as_str()))
        .flatten()
        .filter(|entry| {
            entry
                .conversation_id()
                .is_some_and(|id| assigned.insert(id))
        })
        .cloned()
        .collect()
}

#[derive(Default)]
struct Rows(Vec<RowDisplay>);

enum RowDisplay {
    Section(String),
    Bot {
        title: String,
        preview: Option<String>,
        avatar: Avatar,
    },
}

impl From<&Entry> for RowDisplay {
    fn from(entry: &Entry) -> Self {
        match entry {
            Entry::Pinned => Self::Section("PINNED".into()),
            Entry::Group { name, .. } => Self::Section(name.to_uppercase()),
            Entry::Other => Self::Section("OTHER".into()),
            Entry::Bot { conversation, .. } => Self::Bot {
                title: conversation.title.clone(),
                preview: conversation
                    .preview
                    .as_ref()
                    .filter(|preview| !preview.trim().is_empty())
                    .cloned(),
                avatar: Avatar::for_bot(conversation),
            },
        }
    }
}

impl ListModel for Rows {
    fn len(&self) -> usize {
        self.0.len()
    }

    fn selectable(&self, index: usize) -> bool {
        matches!(self.0[index], RowDisplay::Bot { .. })
    }

    fn row<'a>(&'a self, index: usize, row: &mut Row<'a>) {
        match &self.0[index] {
            RowDisplay::Section(title) => {
                row.cell_tone(title, Tone::Dim);
            }
            RowDisplay::Bot { title, .. } => {
                row.cell(title);
            }
        }
    }

    fn paint_row(&self, index: usize, cx: &mut RowPaint<'_, '_>) -> bool {
        let t = cx.theme;
        let RowDisplay::Bot {
            title,
            preview,
            avatar,
        } = &self.0[index]
        else {
            return false;
        };
        let size = t.px(BOT_AVATAR_SIZE);
        let badge = Rect::new(
            cx.rect.x + t.px(11),
            cx.rect.y + (cx.rect.h - size) / 2,
            size,
            size,
        );
        let mut paint = CanvasDraw {
            canvas: cx.canvas.sub(badge),
            theme: t,
            glyphs: cx.glyphs,
            icons: cx.icons,
        };
        avatar.paint(&mut paint, size, cx.selected);
        paint_bot_text(cx, title, preview.as_deref());
        true
    }
}

fn paint_bot_text(cx: &mut RowPaint<'_, '_>, title: &str, preview: Option<&str>) {
    let theme = cx.theme;
    let x = cx.rect.x + theme.px(BOT_TEXT_INSET);
    let width = (cx.rect.right() - theme.px(14) - x).max(0);
    let title_height = TextRole::Body.line_height(theme);
    let preview_top = title_height + theme.px(2);
    let block_height = if preview.is_some() {
        preview_top + TextRole::Small.line_height(theme)
    } else {
        title_height
    };
    let top = cx.rect.y + (cx.rect.h - block_height) / 2;
    let mut draw_line = |role: TextRole, text, color, y| {
        let baseline = role.first_baseline(theme, y);
        draw_text_elided(
            cx.canvas,
            cx.glyphs,
            &role.style(theme, color),
            Point::new(x, baseline),
            text,
            width as f32,
        );
    };
    draw_line(TextRole::Body, title, theme.colors.text, top);
    if let Some(preview) = preview {
        draw_line(
            TextRole::Small,
            preview,
            theme.colors.text_dim,
            top + preview_top,
        );
    }
}

pub(crate) fn display_title(title: &str) -> String {
    let visible: String = title
        .chars()
        .filter(|character| !character.is_control())
        .take(160)
        .collect();
    if visible.trim().is_empty() {
        "Conversation".into()
    } else {
        visible
    }
}

fn keep_order(existing: &[String], received: &[Conversation]) -> Vec<Conversation> {
    let mut by_id: BTreeMap<_, _> = received
        .iter()
        .map(|conversation| (conversation.id.as_str(), conversation))
        .collect();
    let mut ordered: Vec<_> = existing
        .iter()
        .filter_map(|id| by_id.remove(id.as_str()).cloned())
        .collect();
    ordered.extend(
        received
            .iter()
            .filter_map(|conversation| by_id.remove(conversation.id.as_str()).cloned()),
    );
    ordered
}

#[cfg(test)]
#[path = "roster_tests.rs"]
mod tests;
