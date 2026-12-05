use vibe_gfx::Surface;
use vibe_ui::{ButtonStyle, Event, Key, Modifiers, Size, TextRole, Theme, Ui, WidgetId};
#[path = "../examples/common/harness.rs"]
mod harness;

#[test]
fn pill_tabs_keep_track_transparent_and_support_keyboard_selection() {
    let theme = Theme::dark(harness::fonts());
    let mut ui = Ui::<usize>::new(theme, Size::new(300, 70));
    let mut tabs = WidgetId::NONE;
    ui.build(|b| {
        b.pill_tabs(&["Activity", "Library"], 0)
            .width(250)
            .height(36)
            .on_select(core::convert::identity)
            .bind(&mut tabs);
    });
    let r = ui.rect(tabs);
    let mut surface = Surface::new(300, 70);
    ui.paint(&mut surface.canvas());
    assert_eq!(
        surface.pixel(r.x + 25, r.y + r.h - 5),
        Some(theme.colors.control.0)
    );
    assert_eq!(
        surface.pixel(r.right() - 5, r.y + r.h - 5),
        Some(theme.colors.bg.0)
    );
    ui.focus(tabs);
    ui.handle_event(
        Event::KeyDown {
            key: Key::Right,
            mods: Modifiers::NONE,
        },
        1000,
    );
    assert_eq!(ui.next_message(), Some(1));
}

#[test]
fn capsule_button_retains_round_caps_and_transcript_scales_independently() {
    let theme = Theme::dark(harness::fonts());
    let mut ui = Ui::<()>::new(theme, Size::new(150, 60));
    let mut button = WidgetId::NONE;
    ui.build(|b| {
        b.button("Sign out")
            .style(ButtonStyle::Capsule)
            .width(120)
            .height(36)
            .bind(&mut button);
    });
    let r = ui.rect(button);
    let mut surface = Surface::new(150, 60);
    ui.paint(&mut surface.canvas());
    assert_eq!(surface.pixel(r.x + 6, r.y + 2), Some(theme.colors.bg.0));
    assert_eq!(
        surface.pixel(r.x + r.w / 2, r.y + 3),
        Some(theme.colors.text.fade(10).over(theme.colors.bg).0)
    );
    assert_eq!(TextRole::Transcript.font(&theme).1, 15.0);
    assert_eq!(
        TextRole::Transcript
            .font(&theme.scaled(vibe_ui::Scale::new(125).unwrap()))
            .1,
        18.75
    );
}
