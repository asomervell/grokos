//! Bot routines and attachments for the selected conversation.

use alloc::{collections::BTreeSet, string::String};
use vibe_ui::{Align, Builder, Color, Icon, Insets, Justify, PanelStyle, TextAlign, Ui, WidgetId};

use crate::{
    Attachment,
    activity::{BotActivity, BotRoutine},
    avatar::Avatar,
    model::AppState,
    roster::display_title,
    ui::Msg,
};

const PANE_WIDTH: i32 = 280;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum Tab {
    #[default]
    Activity,
    Library,
}

#[derive(Debug)]
pub(crate) struct Details {
    pane: WidgetId,
    title: WidgetId,
    avatar_canvas: WidgetId,
    avatar: Avatar,
    tabs: WidgetId,
    activity: WidgetId,
    library: WidgetId,
    tab: Tab,
    selected: Option<String>,
    reset_scroll: [bool; 2],
}

impl Details {
    pub(crate) fn build(b: &mut Builder<'_, Msg>) -> Self {
        let mut title = WidgetId::NONE;
        let mut avatar_canvas = WidgetId::NONE;
        let mut tabs = WidgetId::NONE;
        let mut activity = WidgetId::NONE;
        let mut library = WidgetId::NONE;
        let pane = b
            .row()
            .width(PANE_WIDTH)
            .align_items(Align::Stretch)
            .visible(false)
            .children(|b| {
                b.separator();
                b.column()
                    .fill()
                    .style(PanelStyle::Window)
                    .insets(Insets::new(16, 8, 16, 12))
                    .spacing(16)
                    .children(|b| {
                        b.row().justify(Justify::End).children(|b| {
                            b.icon_button(Icon::Close)
                                .tooltip("Close conversation details")
                                .on_click(Msg::CloseDetails);
                        });
                        b.column().padding(8).spacing(12).children(|b| {
                            b.canvas(Color::TRANSPARENT)
                                .size(64, 64)
                                .align(Align::Center)
                                .bind(&mut avatar_canvas);
                            b.heading("")
                                .max_lines(2)
                                .text_align(TextAlign::Center)
                                .bind(&mut title);
                        });
                        b.pill_tabs(&["Activity", "Library"], 0)
                            .align(Align::Center)
                            .on_select(Msg::DetailsTab)
                            .bind(&mut tabs);
                        b.scroll()
                            .fill()
                            .insets(Insets::new(0, 4, 10, 6))
                            .spacing(8)
                            .bind(&mut activity);
                        b.scroll()
                            .fill()
                            .insets(Insets::new(0, 4, 10, 6))
                            .spacing(6)
                            .visible(false)
                            .bind(&mut library);
                    });
            });
        Self {
            pane,
            title,
            avatar_canvas,
            avatar: Avatar::default(),
            tabs,
            activity,
            library,
            tab: Tab::Activity,
            selected: None,
            reset_scroll: [false; 2],
        }
    }

    pub(crate) fn clear(&mut self, ui: &mut Ui<Msg>) {
        self.selected = None;
        self.avatar = Avatar::default();
        self.tab = Tab::Activity;
        self.reset_scroll = [true; 2];
        ui.set_text(self.title, "");
        ui.set_selected(self.tabs, Some(0));
        ui.rebuild(self.activity, |_| {});
        ui.rebuild(self.library, |_| {});
        self.set_visible(ui, false);
    }

    pub(crate) fn set_visible(&self, ui: &mut Ui<Msg>, visible: bool) {
        ui.set_visible(self.pane, visible);
    }

    pub(crate) fn redraw_avatar(&self, ui: &mut Ui<Msg>) {
        if ui.is_visible(self.pane) {
            self.avatar.draw_widget(ui, self.avatar_canvas, false);
        }
    }

    pub(crate) fn set_tab(&mut self, ui: &mut Ui<Msg>, index: usize, state: &AppState) {
        self.tab = match index {
            0 => Tab::Activity,
            1 => Tab::Library,
            _ => return,
        };
        ui.set_selected(self.tabs, Some(index));
        self.render(ui, state);
    }

    pub(crate) fn render(&mut self, ui: &mut Ui<Msg>, state: &AppState) {
        let selected = state.selected_conversation.as_ref();
        let bot = state.conversations.iter().find(|c| Some(&c.id) == selected);
        let title = bot
            .map(|c| display_title(&c.title))
            .filter(|name| !name.is_empty());
        let title = title.as_deref().unwrap_or("Conversation");
        ui.set_text(self.title, title);
        self.avatar = bot.map(Avatar::for_bot).unwrap_or_default();
        self.redraw_avatar(ui);
        if self.selected.as_ref() != selected {
            self.selected = selected.cloned();
            self.reset_scroll = [true; 2];
        }

        ui.set_visible(self.activity, self.tab == Tab::Activity);
        ui.set_visible(self.library, self.tab == Tab::Library);
        let (index, scroll) = match self.tab {
            Tab::Activity => {
                let data = state
                    .activity
                    .as_ref()
                    .filter(|data| Some(&data.conversation_id) == selected);
                ui.rebuild(self.activity, |b| activity(b, data));
                (0, self.activity)
            }
            Tab::Library => {
                ui.rebuild(self.library, |b| library(b, &state.attachments));
                (1, self.library)
            }
        };
        if self.reset_scroll[index] && ui.is_visible(self.pane) {
            ui.scroll_to(scroll, 0);
            self.reset_scroll[index] = false;
        }
    }
}

fn activity(b: &mut Builder<'_, Msg>, data: Option<&BotActivity>) {
    b.caption("Routines");
    match data.map(|data| data.routines.as_deref()) {
        None => {
            b.caption("Loading routines…");
        }
        Some(None) => {
            b.caption("Couldn't load routines");
        }
        Some(Some([])) => {
            b.caption("No routines yet");
        }
        Some(Some(routines)) => {
            for routine in routines {
                routine_card(b, routine);
            }
        }
    }
}

fn routine_card(b: &mut Builder<'_, Msg>, routine: &BotRoutine) {
    b.row()
        .style(PanelStyle::Card)
        .insets(Insets::new(10, 8, 10, 8))
        .spacing(8)
        .children(|b| {
            b.icon(Icon::Clock, 16);
            b.column().fill().spacing(3).children(|b| {
                b.label(&routine.name).max_lines(2);
                if let Some(trigger) = &routine.trigger {
                    b.caption(trigger).max_lines(2);
                }
            });
            b.switch(routine.enabled)
                .enabled(false)
                .tooltip(if routine.enabled {
                    "Routine enabled"
                } else {
                    "Routine disabled"
                });
        });
}

fn library(b: &mut Builder<'_, Msg>, attachments: &[Attachment]) {
    if attachments.is_empty() {
        b.caption("No attachments yet");
    }
    let mut seen = BTreeSet::new();
    for file in attachments
        .iter()
        .rev()
        .filter(|file| seen.insert(&file.id))
    {
        let name = display_title(&file.name);
        let name = if name.is_empty() { "Attachment" } else { &name };
        b.row().spacing(7).children(|b| {
            b.icon(Icon::File, 16);
            b.label(name).fill().tooltip(name);
            b.icon_button(Icon::Download)
                .tooltip("Save attachment")
                .on_click(Msg::Save(file.clone()));
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Message;
    use alloc::{format, vec};
    use vibe_ui::{Event, Fonts, Key, Modifiers, Size, Theme, leak_font};

    #[test]
    fn details_tabs_keep_independent_offsets_and_reset_for_another_conversation() {
        let font = leak_font(include_bytes!("../../../../assets/fonts/Lato-Regular.ttf"))
            .expect("bundled desktop font parses");
        let theme = Theme::light(Fonts {
            ui: font,
            light: font,
            mono: font,
        });
        let mut ui = Ui::new(theme, Size::new(480, 300));
        let mut pane = None;
        ui.build(|b| {
            b.row().fill().align_items(Align::Stretch).children(|b| {
                pane = Some(Details::build(b));
            });
        });
        let mut pane = pane.expect("details widgets built");
        pane.set_visible(&mut ui, true);

        let mut state = AppState {
            selected_conversation: Some("one".into()),
            conversations: vec![
                crate::Conversation {
                    id: "one".into(),
                    title: "Service One".into(),
                    ..crate::Conversation::default()
                },
                crate::Conversation {
                    id: "two".into(),
                    title: "Operations".into(),
                    ..crate::Conversation::default()
                },
            ],
            messages: (0..20)
                .map(|index| Message {
                    role: "assistant".into(),
                    text: format!("Message {index}"),
                    ..Message::default()
                })
                .collect(),
            attachments: (0..20)
                .map(|index| Attachment {
                    id: format!("{index}"),
                    name: format!("Attachment {index}"),
                })
                .collect(),
            ..AppState::default()
        };
        pane.render(&mut ui, &state);
        assert_eq!(ui.text(pane.title), "Service One");
        assert_eq!(pane.avatar, Avatar::for_bot(&state.conversations[0]));
        assert_eq!(ui.scroll_position(pane.activity), Some((0, 0)));

        state.activity = Some(BotActivity {
            conversation_id: "one".into(),
            routines: Some(
                (0..20)
                    .map(|index| BotRoutine {
                        name: format!("Routine {index}"),
                        trigger: Some("Every day at 6:00".into()),
                        enabled: index % 2 == 0,
                    })
                    .collect(),
            ),
        });
        pane.render(&mut ui, &state);
        ui.scroll_to(pane.activity, 100);
        assert_eq!(ui.scroll_position(pane.activity).unwrap().0, 100);

        pane.set_tab(&mut ui, 1, &state);
        assert!(!ui.is_visible(pane.activity));
        assert_eq!(ui.scroll_position(pane.library).unwrap().0, 0);
        ui.focus(pane.tabs);
        for (now, key) in [(10, Key::Tab), (20, Key::Enter)] {
            ui.handle_event(
                Event::KeyDown {
                    key,
                    mods: Modifiers::NONE,
                },
                now,
            );
        }
        assert!(matches!(
            ui.next_message(),
            Some(Msg::Save(file)) if file.name == "Attachment 19"
        ));
        ui.scroll_to(pane.library, 150);
        assert_eq!(ui.scroll_position(pane.library).unwrap().0, 150);

        pane.set_tab(&mut ui, 0, &state);
        assert!(!ui.is_visible(pane.library));
        assert_eq!(ui.scroll_position(pane.activity).unwrap().0, 100);

        state.selected_conversation = Some("two".into());
        pane.render(&mut ui, &state);
        assert_eq!(ui.text(pane.title), "Operations");
        assert_eq!(pane.avatar, Avatar::for_bot(&state.conversations[1]));
        assert_eq!(ui.scroll_position(pane.activity), Some((0, 0)));
        pane.set_tab(&mut ui, 1, &state);
        assert_eq!(ui.scroll_position(pane.library).unwrap().0, 0);

        pane.clear(&mut ui);
        assert_eq!(pane.selected, None);
        assert_eq!(pane.tab, Tab::Activity);
        assert_eq!(ui.text(pane.title), "");
        assert!(!ui.is_visible(pane.pane));
        // Hidden scroll containers retain layout extents until shown again.
        pane.set_visible(&mut ui, true);
        ui.set_visible(pane.activity, true);
        ui.set_visible(pane.library, true);
        assert_eq!(ui.scroll_position(pane.activity), Some((0, 0)));
        assert_eq!(ui.scroll_position(pane.library), Some((0, 0)));
    }
}
