use std::sync::OnceLock;

use vibe_ui::{Event, Fonts, Key, Modifiers, Point, Size, Theme, Ui, WidgetId, leak_font};

use crate::{
    Message,
    feed::{Feed, at_tail, jump},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Input {
    DraftChanged,
    Scrolled,
    Send,
}

fn theme() -> Theme {
    static FONTS: OnceLock<Fonts> = OnceLock::new();
    let fonts = FONTS.get_or_init(|| {
        let font = leak_font(include_bytes!("../../../../assets/fonts/Lato-Regular.ttf"))
            .expect("bundled desktop font parses");
        Fonts {
            ui: font,
            light: font,
            mono: font,
        }
    });
    Theme::light(*fonts)
}

fn enter(ui: &mut Ui<Input>, mods: Modifiers, now: u64) {
    ui.handle_event(
        Event::KeyDown {
            key: Key::Enter,
            mods,
        },
        now,
    );
    ui.handle_event(
        Event::KeyUp {
            key: Key::Enter,
            mods,
        },
        now + 1,
    );
}

#[test]
fn composer_submits_and_preserves_shift_enter_for_newlines() {
    let mut ui = Ui::new(theme(), Size::new(360, 200));
    let mut composer = WidgetId::NONE;
    ui.build(|builder| {
        builder
            .text_area("")
            .embedded()
            .fill()
            .on_submit(Input::Send)
            .on_change(Input::DraftChanged)
            .bind(&mut composer);
    });
    ui.focus(composer);
    ui.handle_event(Event::Text('A'), 10);
    assert_eq!(ui.next_message(), Some(Input::DraftChanged));

    enter(&mut ui, Modifiers::NONE, 20);
    assert_eq!(ui.next_message(), Some(Input::Send));
    assert_eq!(ui.next_message(), None);
    assert_eq!(ui.text(composer), "A");

    enter(&mut ui, Modifiers::SHIFT, 30);
    assert_eq!(ui.next_message(), Some(Input::DraftChanged));
    assert_eq!(ui.next_message(), None);
    assert_eq!(ui.text(composer), "A\n");

    enter(&mut ui, Modifiers::CTRL, 40);
    assert_eq!(ui.next_message(), Some(Input::Send));
    assert_eq!(ui.next_message(), None);
    assert_eq!(ui.text(composer), "A\n");

    ui.set_text_submit_requires_ctrl(composer, true);
    enter(&mut ui, Modifiers::NONE, 50);
    assert_eq!(ui.next_message(), Some(Input::DraftChanged));
    assert_eq!(ui.next_message(), None);
    assert_eq!(ui.text(composer), "A\n\n");

    enter(&mut ui, Modifiers::CTRL, 60);
    assert_eq!(ui.next_message(), Some(Input::Send));
    assert_eq!(ui.next_message(), None);
    assert_eq!(ui.text(composer), "A\n\n");
}

#[test]
fn transcript_reports_user_scroll_and_keeps_position_as_content_grows() {
    let mut ui = Ui::new(theme(), Size::new(240, 160));
    let mut transcript = WidgetId::NONE;
    ui.build(|builder| {
        builder
            .scroll()
            .fill()
            .on_scroll(Input::Scrolled)
            .bind(&mut transcript)
            .children(|builder| {
                for _ in 0..6 {
                    builder.stack().height(80);
                }
            });
    });
    let (_, initial_end) = ui.scroll_position(transcript).expect("scroll container");
    assert!(initial_end > 80);
    ui.scroll_to(transcript, initial_end);
    assert_eq!(ui.next_message(), None);

    ui.handle_event(
        Event::Scroll {
            pos: Point::new(120, 80),
            dx: 0,
            dy: -80,
        },
        10,
    );
    assert_eq!(ui.next_message(), Some(Input::Scrolled));
    assert_eq!(ui.next_message(), None);
    let reading_offset = initial_end - 80;
    assert_eq!(
        ui.scroll_position(transcript),
        Some((reading_offset, initial_end))
    );

    ui.append(transcript, |builder| {
        builder.stack().height(80);
    });
    let new_end = initial_end + 80;
    assert_eq!(
        ui.scroll_position(transcript),
        Some((reading_offset, new_end))
    );

    ui.scroll_to(transcript, i32::MAX);
    assert_eq!(ui.scroll_position(transcript), Some((new_end, new_end)));
    assert_eq!(ui.next_message(), None);
}

#[test]
fn live_feed_preserves_reading_position_and_follows_after_jump() {
    let mut ui = Ui::<super::Msg>::new(theme(), Size::new(560, 240));
    let mut history = WidgetId::NONE;
    ui.build(|builder| {
        builder.scroll().fill().spacing(14).bind(&mut history);
    });
    let messages: std::vec::Vec<_> = (1..=12)
        .map(|number| Message {
            sequence: Some(number),
            timestamp_ms: None,
            streaming: false,
            role: if number % 2 == 0 { "assistant" } else { "user" }.into(),
            text: std::format!("Message {number}"),
            attachments: Default::default(),
        })
        .collect();
    let mut feed = Feed::default();
    let before = feed.capture(&mut ui, history);
    feed.update(&mut ui, history, &[], &messages, true, before);
    assert!(at_tail(&mut ui, history));

    ui.handle_event(
        Event::Scroll {
            pos: Point::new(280, 120),
            dx: 0,
            dy: -144,
        },
        10,
    );
    let (reading_offset, previous_end) = ui.scroll_position(history).expect("transcript");
    assert!(reading_offset > 0);
    assert!(!at_tail(&mut ui, history));

    let mut updated = messages.clone();
    updated.push(Message {
        sequence: Some(13),
        timestamp_ms: None,
        streaming: false,
        role: "assistant".into(),
        text: "Incoming update".into(),
        attachments: Default::default(),
    });
    let before = feed.capture(&mut ui, history);
    feed.update(&mut ui, history, &messages, &updated, false, before);
    let (new_offset, new_end) = ui.scroll_position(history).expect("transcript");
    assert_eq!(new_offset, reading_offset);
    assert!(new_end > previous_end);
    assert!(!at_tail(&mut ui, history));

    jump(&mut ui, history);
    assert!(at_tail(&mut ui, history));
    let mut next = updated.clone();
    next.push(Message {
        sequence: Some(14),
        timestamp_ms: None,
        streaming: false,
        role: "assistant".into(),
        text: "Next incoming update".into(),
        attachments: Default::default(),
    });
    let before = feed.capture(&mut ui, history);
    feed.update(&mut ui, history, &updated, &next, false, before);
    let (final_offset, final_end) = ui.scroll_position(history).expect("transcript");
    assert!(final_end > new_end);
    assert_eq!(final_offset, final_end);
}

#[test]
fn short_outgoing_cards_stay_at_the_right_edge_of_the_feed() {
    let mut ui = Ui::<super::Msg>::new(theme(), Size::new(580, 240));
    let mut sent = WidgetId::NONE;
    let mut received = WidgetId::NONE;
    ui.build(|builder| {
        builder.scroll().fill().children(|builder| {
            received = crate::feed::message_row(
                builder,
                &Message {
                    role: "assistant".into(),
                    text: "Incoming".into(),
                    ..Message::default()
                },
            );
            sent = crate::feed::message_row(
                builder,
                &Message {
                    role: "user".into(),
                    text: "Short reply".into(),
                    ..Message::default()
                },
            );
        });
    });
    assert_eq!(ui.rect(received).x, 0);
    assert_eq!(ui.rect(sent).right(), 580);
    assert!(ui.rect(sent).x > 290);
}

#[test]
fn message_copy_is_contextual_and_outgoing_bubble_uses_the_bot_accent() {
    let mut selected_theme = theme();
    selected_theme.colors.accent = vibe_ui::Color::hex(0x99682F);
    let mut ui = Ui::<super::Msg>::new(selected_theme, Size::new(580, 200));
    let mut received = WidgetId::NONE;
    let mut sent = WidgetId::NONE;
    ui.build(|builder| {
        received = crate::feed::message_row(
            builder,
            &Message {
                role: "assistant".into(),
                text: "Reply".into(),
                ..Message::default()
            },
        );
        sent = crate::feed::message_row(
            builder,
            &Message {
                role: "user".into(),
                text: "Hello".into(),
                ..Message::default()
            },
        );
    });
    let mut surface = vibe_gfx::Surface::new(580, 200);
    ui.paint(&mut surface.canvas());
    let incoming = ui.rect(received);
    let outgoing = ui.rect(sent);
    assert_eq!(
        surface.pixel(outgoing.x + 30 + (outgoing.w - 30) / 2, outgoing.y + 4),
        Some(selected_theme.colors.accent.0)
    );
    let copy_region = |surface: &vibe_gfx::Surface<'_>| -> std::vec::Vec<u32> {
        (incoming.bottom() - 24..incoming.bottom())
            .flat_map(|y| {
                (incoming.right() - 24..incoming.right())
                    .map(move |x| surface.pixel(x, y).expect("copy pixel"))
            })
            .collect()
    };
    let idle = copy_region(&surface);
    ui.handle_event(
        Event::PointerMove(Point::new(incoming.x + 10, incoming.y + 10)),
        10,
    );
    ui.paint(&mut surface.canvas());
    assert_ne!(
        copy_region(&surface),
        idle,
        "hovering a bubble exposes its copy action"
    );
    ui.handle_event(Event::PointerLeave, 20);
    ui.paint(&mut surface.canvas());
    assert_eq!(copy_region(&surface), idle, "copy action is absent at rest");
    ui.handle_event(
        Event::KeyDown {
            key: Key::Tab,
            mods: Modifiers::NONE,
        },
        30,
    );
    ui.handle_event(
        Event::KeyDown {
            key: Key::Enter,
            mods: Modifiers::NONE,
        },
        40,
    );
    assert!(matches!(ui.next_message(), Some(super::Msg::Copy(text)) if text == "Reply"));
}

#[test]
fn composer_controls_share_centerline_and_symmetric_outer_insets() {
    for percent in [100, 200] {
        let scale = vibe_ui::Scale::new(percent).unwrap();
        let mut ui = Ui::<super::Msg>::new(
            theme().scaled(scale),
            Size::new(scale.px(560), scale.px(360)),
        );
        let mut chat = super::Chat::default();
        ui.build(|b| chat = super::Chat::build(b));
        ui.set_visible(chat.landing, false);
        ui.set_visible(chat.composer_card, true);
        let card = ui.rect(chat.composer_card);
        let attach = ui.rect(chat.attach);
        let microphone = ui.rect(chat.microphone);
        let voice = ui.rect(chat.voice);
        let input = ui.rect(chat.composer);
        assert_eq!(attach.x - card.x, card.right() - voice.right());
        assert_eq!(attach.y * 2 + attach.h, voice.y * 2 + voice.h);
        assert_eq!(input.y * 2 + input.h, attach.y * 2 + attach.h);
        assert_eq!(input.x - attach.right(), microphone.x - input.right());
        assert_eq!(attach.y - card.y, card.bottom() - attach.bottom());
        assert_eq!(voice.x - microphone.right(), scale.px(8));
        assert!(!ui.is_visible(chat.send));
        ui.set_visible(chat.voice, false);
        ui.set_visible(chat.send, true);
        assert_eq!(
            ui.rect(chat.send),
            voice,
            "text-send replaces the voice slot without shifting the composer"
        );
    }
}

#[test]
fn unavailable_audio_controls_cannot_submit_a_message() {
    let mut ui = Ui::<super::Msg>::new(theme(), Size::new(560, 360));
    let mut chat = super::Chat::default();
    ui.build(|b| chat = super::Chat::build(b));
    ui.set_visible(chat.landing, false);
    ui.set_visible(chat.composer_card, true);
    for widget in [chat.microphone, chat.voice] {
        let rect = ui.rect(widget);
        let pos = Point::new(rect.x + rect.w / 2, rect.y + rect.h / 2);
        ui.handle_event(
            Event::PointerDown {
                pos,
                button: vibe_ui::MouseButton::Left,
                mods: Modifiers::NONE,
            },
            10,
        );
        ui.handle_event(
            Event::PointerUp {
                pos,
                button: vibe_ui::MouseButton::Left,
            },
            11,
        );
        assert!(
            ui.next_message().is_none(),
            "unsupported audio control must remain inactive"
        );
    }
}

#[test]
fn account_switch_clears_drafts_even_when_conversation_id_is_reused() {
    use crate::model::AppState;
    use alloc::{collections::BTreeMap, string::String};
    let mut ui = Ui::<super::Msg>::new(theme(), Size::new(400, 300));
    let mut composer = WidgetId::NONE;
    ui.build(|b| {
        b.text_area("").fill().bind(&mut composer);
    });
    ui.load_text(composer, String::from("private unsent text"));
    let mut drafts =
        BTreeMap::from([(String::from("same-id"), String::from("private saved draft"))]);
    let mut pending_download = Some(String::from("old-account-attachment"));
    let previous = AppState {
        authenticated: true,
        selected_conversation: Some("same-id".into()),
        account_generation: 1,
        ..Default::default()
    };
    let incoming = AppState {
        authenticated: true,
        selected_conversation: Some("same-id".into()),
        account_generation: 2,
        ..Default::default()
    };
    assert_eq!(ui.text(composer), "private unsent text");
    assert!(super::reset_account_editor(
        &mut ui,
        composer,
        &mut drafts,
        &mut pending_download,
        &previous,
        &incoming
    ));
    assert!(ui.text(composer).is_empty());
    assert!(drafts.is_empty());
    assert!(pending_download.is_none());
    ui.load_text(composer, String::from("new account text"));
    assert!(!super::reset_account_editor(
        &mut ui,
        composer,
        &mut drafts,
        &mut pending_download,
        &incoming,
        &incoming
    ));
    assert_eq!(ui.text(composer), "new account text");
}

#[test]
fn composer_grows_for_wrapping_and_newlines_and_shrinks_after_clear() {
    for percent in [100, 125, 200] {
        let scale = vibe_ui::Scale::new(percent).unwrap();
        let mut ui = Ui::<super::Msg>::new(
            theme().scaled(scale),
            Size::new(scale.px(360), scale.px(440)),
        );
        let mut chat = super::Chat::default();
        ui.build(|b| chat = super::Chat::build(b));
        ui.set_visible(chat.landing, false);
        ui.set_visible(chat.composer_card, true);
        ui.focus(chat.composer);
        let initial = ui.rect(chat.composer_card).h;
        assert_eq!(initial, scale.px(44));
        ui.set_text(chat.composer, "A short message");
        assert_eq!(ui.rect(chat.composer_card).h, initial);
        ui.set_text(chat.composer, "First line\nSecond line");
        assert!(
            ui.rect(chat.composer_card).h > initial,
            "explicit newlines grow the composer at {percent}%"
        );
        let explicit_height = ui.rect(chat.composer_card).h;
        ui.set_text(chat.composer, "Please compare this longer message with the reference and keep all of its wrapped lines visible while I am typing.");
        assert!(
            ui.rect(chat.composer_card).h > initial,
            "wrapped text grows the composer at {percent}%"
        );
        assert!(ui.text_stats(chat.composer).rows >= 2);
        ui.set_text(chat.composer, "One\nTwo\nThree\nFour\nFive");
        let capped = ui.rect(chat.composer_card).h;
        assert!(capped > explicit_height);
        ui.set_text(
            chat.composer,
            "One\nTwo\nThree\nFour\nFive\nSix\nSeven\nEight",
        );
        assert_eq!(
            ui.rect(chat.composer_card).h,
            capped,
            "growth is capped at five visual lines"
        );
        ui.set_text(chat.composer, "");
        assert_eq!(ui.rect(chat.composer_card).h, initial);
        assert_eq!(
            ui.focused(),
            Some(chat.composer),
            "resizing preserves the active input"
        );
    }
}

#[test]
fn composer_autogrow_tracks_typing_and_window_width_without_changing_legacy_editors() {
    let mut ui = Ui::<super::Msg>::new(theme(), Size::new(360, 440));
    let mut chat = super::Chat::default();
    ui.build(|b| chat = super::Chat::build(b));
    ui.set_visible(chat.landing, false);
    ui.set_visible(chat.composer_card, true);
    ui.focus(chat.composer);
    for (index, character) in "A longer message that wraps while typing and must show all lines without an internal scrollbar cutting off the first line.".chars().enumerate() {
        ui.handle_event(Event::Text(character), index as u64 + 1);
    }
    let narrow_height = ui.rect(chat.composer_card).h;
    assert!(narrow_height > 44);
    ui.handle_event(Event::Resize(Size::new(1200, 440)), 200);
    assert!(ui.rect(chat.composer_card).h < narrow_height, "wider layout must remeasure wrapped lines");
    ui.handle_event(Event::KeyDown { key: Key::Char('a'), mods: Modifiers::CTRL }, 201);
    ui.handle_event(Event::KeyDown { key: Key::Backspace, mods: Modifiers::NONE }, 202);
    assert_eq!(ui.rect(chat.composer_card).h, 44, "deleting the draft restores the compact composer");
    assert_eq!(ui.text(chat.composer), "");
    let mut legacy = Ui::<Input>::new(theme(), Size::new(360, 200));
    let mut field = WidgetId::NONE;
    legacy.build(|b| { b.text_area("").embedded().height(36).bind(&mut field); });
    legacy.set_text(field, "One\nTwo\nThree\nFour\nFive\nSix");
    assert_eq!(legacy.rect(field).h, 36, "auto-growth remains opt-in for existing editors");
}
