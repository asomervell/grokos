use super::*;
use alloc::{string::ToString, vec};
use vibe_gfx::{GlyphCache, Surface};
use vibe_ui::{Event, Fonts, IconCache, Key, Modifiers, MouseButton, Size, Theme, leak_font};

use crate::roster_settings::SidebarSection;

fn roster_window(height: i32) -> (Ui<Msg>, Roster) {
    let font = leak_font(include_bytes!("../../../../assets/fonts/Lato-Regular.ttf"))
        .expect("bundled desktop font parses");
    let theme = Theme::light(Fonts {
        ui: font,
        light: font,
        mono: font,
    });
    let mut ui = Ui::new(theme, Size::new(SIDEBAR_WIDTH, height));
    let mut roster = Roster::default();
    ui.build(|builder| roster = Roster::build(builder));
    (ui, roster)
}

fn click(ui: &mut Ui<Msg>, pos: Point, button: MouseButton, time: u64) {
    ui.handle_event(
        Event::PointerDown {
            pos,
            button,
            mods: Modifiers::NONE,
        },
        time,
    );
    ui.handle_event(Event::PointerUp { pos, button }, time + 1);
}

#[test]
fn preview_is_painted_beneath_title_and_stays_inside_one_native_row() {
    let (mut ui, mut roster) = roster_window(270);
    let preview = "Fresh reply with extra text".repeat(15);
    let state = AppState {
        authenticated: true,
        conversations: vec![Conversation {
            id: "first".into(),
            title: "First Bot".into(),
            preview: Some(preview.clone()),
            ..Conversation::default()
        }],
        ..AppState::default()
    };
    roster.render(&mut ui, &state);
    let rows = ui
        .list_model::<Rows>(roster.list)
        .expect("conversation list model");
    let index = rows
        .0
        .iter()
        .position(
            |row| matches!(row, RowDisplay::Bot { preview: Some(text), .. } if text == &preview),
        )
        .expect("service preview reaches its bot row");
    let mut surface = Surface::new(210, BOT_ROW_HEIGHT + 14);
    let mut canvas = surface.canvas();
    let mut glyphs = GlyphCache::new(16 * 1024);
    let mut icons = IconCache::new();
    let mut paint = RowPaint {
        canvas: &mut canvas,
        rect: Rect::new(0, 0, 180, BOT_ROW_HEIGHT),
        selected: false,
        hovered: false,
        theme: ui.theme(),
        glyphs: &mut glyphs,
        icons: &mut icons,
    };
    assert!(rows.paint_row(index, &mut paint));
    let pixels = surface.pixels();
    let line = |y: usize| &pixels[y * 210..(y + 1) * 210];
    assert!((33..45).any(|y| {
        line(y)[BOT_TEXT_INSET as usize..166]
            .iter()
            .any(|&pixel| pixel != 0)
    }));
    assert!((0..BOT_ROW_HEIGHT as usize).all(|y| line(y)[167..].iter().all(|&pixel| pixel == 0)));
    assert!(
        pixels[BOT_ROW_HEIGHT as usize * 210..]
            .iter()
            .all(|&pixel| pixel == 0)
    );
}

#[test]
fn prominent_pins_open_by_id_and_extra_pins_remain_searchable() {
    let (mut ui, mut roster) = roster_window(390);
    let agents = ["Chief", "Sam", "Rando", "Supa"];
    let conversations: Vec<_> = agents
        .iter()
        .map(|name| Conversation {
            id: serde_json::json!([name, "session"]).to_string(),
            title: (*name).into(),
            ..Conversation::default()
        })
        .collect();
    let state = AppState {
        authenticated: true,
        selected_conversation: Some(conversations[0].id.clone()),
        conversations: conversations.clone(),
        sidebar: Some(SidebarSettings {
            pinned_agent_ids: agents.into_iter().map(String::from).collect(),
            sections: Vec::new(),
        }),
        ..AppState::default()
    };
    roster.render(&mut ui, &state);
    assert_eq!(roster.pinned, conversations[..3]);
    assert_eq!(roster.selected_pin, Some(0));
    assert_eq!(roster.id_at(1), Some(conversations[3].id.as_str()));

    let button = ui.rect(roster.pin_buttons[1]);
    assert_eq!((button.w, button.h), (PIN_TILE_WIDTH, PIN_TILE_HEIGHT));
    let avatar = ui.rect(roster.pin_avatars[1]);
    assert_eq!((avatar.w, avatar.h), (PIN_AVATAR_SIZE, PIN_AVATAR_SIZE));
    let strip = ui.rect(roster.pinned_row);
    assert_eq!(button.x + button.w / 2, strip.x + strip.w / 2);
    let target = Point::new(avatar.x + avatar.w / 2, avatar.y + avatar.h / 2);
    click(&mut ui, target, MouseButton::Left, 10);
    let Some(Msg::Roster(action)) = ui.next_message() else {
        panic!("pin must emit an action")
    };
    assert!(
        matches!(roster.action(&mut ui, &state, action), Ok(Some(crate::model::Command::SelectConversation { id, .. })) if id == conversations[1].id)
    );
    let stable_buttons = roster.pin_buttons.clone();
    let mut changed_preview = state.clone();
    changed_preview.conversations[1].preview = Some("New reply while clicking".into());
    ui.handle_event(
        Event::PointerDown {
            pos: target,
            button: MouseButton::Left,
            mods: Modifiers::NONE,
        },
        12,
    );
    roster.render(&mut ui, &changed_preview);
    assert_eq!(
        roster.pin_buttons, stable_buttons,
        "preview updates preserve click capture"
    );
    ui.handle_event(
        Event::PointerUp {
            pos: target,
            button: MouseButton::Left,
        },
        13,
    );
    assert!(matches!(
        ui.next_message(),
        Some(Msg::Roster(RosterAction::OpenPinned(_)))
    ));
    let state = AppState {
        selected_conversation: Some(conversations[1].id.clone()),
        ..changed_preview
    };
    roster.render(&mut ui, &state);
    assert_eq!(roster.selected_pin, Some(1));
    assert_eq!(
        roster.pin_buttons, stable_buttons,
        "selection only changes tile paint"
    );
    assert_eq!(ui.focused(), Some(roster.pin_buttons[1]));

    ui.focus(roster.pin_buttons[2]);
    ui.handle_event(
        Event::KeyDown {
            key: Key::Enter,
            mods: Modifiers::NONE,
        },
        20,
    );
    assert!(
        matches!(ui.next_message(), Some(Msg::Roster(RosterAction::OpenPinned(id))) if id == conversations[2].id)
    );

    roster.focus_search(&mut ui);
    ui.set_text(roster.search_field, "supa");
    roster.render(&mut ui, &state);
    assert!(!ui.is_visible(roster.pinned_row));
    assert_eq!(roster.id_at(1), Some(conversations[3].id.as_str()));
}

#[test]
fn pin_hover_keeps_avatar_ink_and_does_not_repeat_its_caption_as_a_tooltip() {
    for dark in [false, true] {
        let (mut ui, mut roster) = roster_window(300);
        if dark {
            ui.set_theme(Theme::dark(ui.theme().fonts));
        }
        let bot = Conversation {
            id: r#"["sam","session"]"#.into(),
            title: "Sam".into(),
            avatar: crate::model::BotAvatar {
                color: Some("brown".into()),
                shape: Some("wedge".into()),
            },
            ..Default::default()
        };
        let state = AppState {
            authenticated: true,
            selected_conversation: Some(bot.id.clone()),
            conversations: vec![bot],
            sidebar: Some(SidebarSettings {
                pinned_agent_ids: vec!["sam".into()],
                sections: vec![],
            }),
            ..Default::default()
        };
        roster.render(&mut ui, &state);
        let tile = ui.rect(roster.pin_buttons[0]);
        let avatar = ui.rect(roster.pin_avatars[0]);
        let mut surface = Surface::new(SIDEBAR_WIDTH, 300);
        ui.paint(&mut surface.canvas());
        let before = surface.pixels().to_vec();
        let ink = Avatar::for_bot(&state.conversations[0])
            .accent_color(dark)
            .unwrap()
            .0;
        let ink_points: Vec<_> = (avatar.y..avatar.bottom())
            .flat_map(|y| (avatar.x..avatar.right()).map(move |x| (y * SIDEBAR_WIDTH + x) as usize))
            .filter(|&index| before[index] == ink || before[index] == Color::BLACK.0)
            .collect();
        assert!(ink_points.len() > 100, "visible avatar pixels");
        ui.handle_event(
            Event::PointerMove(Point::new(avatar.x + avatar.w / 2, avatar.y + avatar.h / 2)),
            10,
        );
        ui.handle_event(Event::Tick, 2000);
        ui.paint(&mut surface.canvas());
        for index in ink_points {
            assert_eq!(
                surface.pixels()[index],
                before[index],
                "hover must not shade the avatar"
            );
        }
        for y in tile.bottom() + 2..(tile.bottom() + 45).min(300) {
            for x in 0..SIDEBAR_WIDTH {
                let index = (y * SIDEBAR_WIDTH + x) as usize;
                assert_eq!(
                    surface.pixels()[index],
                    before[index],
                    "no repeated caption tooltip"
                );
            }
        }
    }
}

#[test]
fn section_headers_keep_the_active_bot_and_allow_group_context_actions() {
    let (mut ui, mut roster) = roster_window(390);
    let chief = r#"["chief","session"]"#;
    let bot = r#"["bot","session"]"#;
    let state = AppState {
        authenticated: true,
        conversations: vec![
            Conversation {
                id: chief.into(),
                title: "Chief".into(),
                ..Conversation::default()
            },
            Conversation {
                id: bot.into(),
                title: "Build Bot".into(),
                ..Conversation::default()
            },
        ],
        selected_conversation: Some(chief.into()),
        sidebar: Some(SidebarSettings {
            pinned_agent_ids: vec![],
            sections: vec![
                SidebarSection {
                    id: "chief-group".into(),
                    name: "Core".into(),
                    agent_ids: vec!["chief".into()],
                },
                SidebarSection {
                    id: "group".into(),
                    name: "Projects".into(),
                    agent_ids: vec!["bot".into()],
                },
            ],
        }),
        ..AppState::default()
    };
    roster.render(&mut ui, &state);
    assert_eq!(ui.selected(roster.list), Some(1));

    let list = ui.rect(roster.list);
    let group_header = Point::new(
        list.x + ui.px(40),
        list.y + ui.px(BOT_ROW_HEIGHT * 2 + BOT_ROW_HEIGHT / 2),
    );
    click(&mut ui, group_header, MouseButton::Left, 10);
    assert_eq!(ui.selected(roster.list), Some(1));
    assert!(ui.next_message().is_none());

    click(&mut ui, group_header, MouseButton::Right, 30);
    assert_eq!(ui.selected(roster.list), Some(1));
    assert!(matches!(
        ui.next_message(),
        Some(Msg::Roster(RosterAction::Context(2)))
    ));

    ui.handle_event(
        Event::KeyDown {
            key: Key::Down,
            mods: Modifiers::NONE,
        },
        50,
    );
    assert_eq!(ui.selected(roster.list), Some(3));
    assert!(matches!(
        ui.next_message(),
        Some(Msg::Roster(RosterAction::Select(3)))
    ));
    ui.handle_event(
        Event::KeyDown {
            key: Key::Home,
            mods: Modifiers::NONE,
        },
        60,
    );
    assert_eq!(ui.selected(roster.list), Some(1));
}

#[test]
fn server_groups_and_pins_survive_session_turnover_without_duplicate_rows() {
    let bot = |id, session, title: &str| Conversation {
        id: serde_json::json!([id, session]).to_string(),
        title: title.into(),
        ..Conversation::default()
    };
    let settings = SidebarSettings {
        pinned_agent_ids: vec!["pinned".into()],
        sections: vec![SidebarSection {
            id: "a".into(),
            name: "Projects".into(),
            agent_ids: vec!["pinned".into(), "build".into()],
        }],
    };
    let pinned = bot("pinned", "new-viewer", "Pinned bot");
    let build = bot("build", "first-viewer", "Build bot");
    let other = bot("other", "first-viewer", "Remaining bot");
    let rows = roster_entries(
        vec![other.clone(), build.clone(), pinned.clone()],
        "",
        Some(&settings),
    );
    assert!(matches!(rows[0], Entry::Pinned));
    assert!(matches!(&rows[2], Entry::Group { id, .. } if id == "a"));
    assert!(matches!(rows[4], Entry::Other));
    let ids: Vec<_> = rows.iter().filter_map(Entry::conversation_id).collect();
    assert_eq!(ids, [&pinned.id, &build.id, &other.id]);
    let search = roster_entries(vec![other, build, pinned], "build", Some(&settings));
    assert_eq!(search.len(), 2);
    assert!(matches!(search[0], Entry::Group { .. }));
}

#[test]
fn accepts_new_names_and_keeps_the_existing_order_across_sync() {
    let existing = ["a".into(), "b".into(), "gone".into()];
    let newest = [
        Conversation {
            id: "new".into(),
            title: "New".into(),
            ..Conversation::default()
        },
        Conversation {
            id: "b".into(),
            title: "B".into(),
            ..Conversation::default()
        },
        Conversation {
            id: "a".into(),
            title: "Renamed".into(),
            ..Conversation::default()
        },
    ];
    let result = keep_order(&existing, &newest);
    assert_eq!(
        result,
        [newest[2].clone(), newest[1].clone(), newest[0].clone()]
    );
}

#[test]
fn search_enter_uses_the_filtered_conversation_id() {
    let (mut ui, mut roster) = roster_window(270);
    let state = AppState {
        authenticated: true,
        conversations: vec![
            Conversation {
                id: "a".into(),
                title: "First".into(),
                ..Conversation::default()
            },
            Conversation {
                id: "b".into(),
                title: "Álvaro".into(),
                ..Conversation::default()
            },
        ],
        selected_conversation: Some("a".into()),
        ..AppState::default()
    };
    roster.render(&mut ui, &state);
    roster.focus_search(&mut ui);
    ui.handle_event(Event::Text('á'), 10);
    assert!(matches!(ui.next_message(), Some(Msg::SearchChanged)));
    roster.render(&mut ui, &state);
    assert_eq!(ui.selected(roster.list), None);

    ui.handle_event(
        Event::KeyDown {
            key: Key::Enter,
            mods: Modifiers::NONE,
        },
        20,
    );
    let Some(Msg::Roster(action)) = ui.next_message() else {
        panic!("Enter must submit the search");
    };
    assert!(roster.action(&mut ui, &state, action).unwrap().is_none());
    let Some(Msg::SelectConversation(index)) = ui.next_message() else {
        panic!("Enter must open the first search result");
    };
    assert_eq!(roster.id_at(index), Some("b"));
    assert_eq!(roster.id_at(index + 1), None);
}

#[test]
fn sign_out_clears_search_and_private_roster_rows() {
    let (mut ui, mut roster) = roster_window(400);
    let state = AppState {
        authenticated: true,
        conversations: vec![Conversation {
            id: "private-bot".into(),
            title: "Private bot".into(),
            preview: Some("Private preview".into()),
            ..Default::default()
        }],
        ..Default::default()
    };
    roster.render(&mut ui, &state);
    roster.focus_search(&mut ui);
    ui.set_text(roster.search_field, "Private");
    roster.render(&mut ui, &state);
    assert!(!roster.rows.is_empty());
    roster.render(&mut ui, &AppState::default());
    assert_eq!(ui.text(roster.search_field), "");
    assert!(roster.rows.is_empty());
    assert!(roster.pinned.is_empty());
    assert!(roster.order.is_empty());
    assert!(!ui.is_visible(roster.search));
    assert!(!ui.is_visible(roster.list));
}

#[test]
fn search_is_revealed_on_demand_and_close_restores_unfiltered_bots() {
    let (mut ui, mut roster) = roster_window(400);
    let conversations: Vec<_> = ["Chief", "Sam", "Rando", "Sketch", "Pixel"]
        .iter()
        .map(|name| Conversation {
            id: serde_json::json!([name, "session"]).to_string(),
            title: (*name).into(),
            ..Conversation::default()
        })
        .collect();
    let state = AppState {
        authenticated: true,
        conversations: conversations.clone(),
        sidebar: Some(SidebarSettings {
            pinned_agent_ids: ["Chief", "Sam", "Rando"]
                .into_iter()
                .map(String::from)
                .collect(),
            sections: Vec::new(),
        }),
        ..AppState::default()
    };
    roster.render(&mut ui, &state);
    assert!(!ui.is_visible(roster.search));
    let initial_rows = roster.rows.clone();
    let initial_pins = roster.pinned.clone();
    assert_eq!(initial_pins.len(), 3);
    roster.focus_search(&mut ui);
    assert!(ui.is_visible(roster.search));
    assert_eq!(ui.focused(), Some(roster.search_field));
    ui.set_text(roster.search_field, "ske");
    roster.render(&mut ui, &state);
    assert!(roster.pinned.is_empty());
    assert_eq!(
        roster
            .rows
            .iter()
            .filter_map(Entry::conversation_id)
            .collect::<Vec<_>>(),
        vec![conversations[3].id.as_str()]
    );
    roster.close_search(&mut ui, &state);
    assert!(!ui.is_visible(roster.search));
    assert_eq!(ui.text(roster.search_field), "");
    assert_eq!(roster.rows, initial_rows);
    assert_eq!(roster.pinned, initial_pins);
    assert!(ui.is_visible(roster.pinned_row));
    roster.focus_search(&mut ui);
    assert_eq!(ui.text(roster.search_field), "");
    assert_eq!(roster.rows, initial_rows);
}
