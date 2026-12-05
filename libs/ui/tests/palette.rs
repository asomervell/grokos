//! Native surface roles match the macOS reference independently.

use vibe_gfx::Surface;
use vibe_ui::{PanelStyle, Size, Theme, Ui, WidgetId};

#[path = "../examples/common/harness.rs"]
mod harness;

#[test]
fn sidebar_and_message_bubble_use_independent_surface_roles() {
    let mut theme = Theme::dark(harness::fonts());
    theme.colors.sidebar = vibe_ui::Color::hex(0x0e0e0e);
    theme.colors.surface = vibe_ui::Color::hex(0x202020);
    theme.colors.bubble_top = theme.colors.surface;
    theme.colors.bubble_bottom = theme.colors.surface;
    theme.colors.chrome = vibe_ui::Color::hex(0x121212);
    let expected_sidebar = theme.colors.sidebar;
    let expected_bubble = theme.colors.surface;
    let mut ui = Ui::<()>::new(theme, Size::new(320, 120));
    let mut sidebar = WidgetId::default();
    let mut bubble = WidgetId::default();
    ui.build(|b| {
        b.row().fill().children(|b| {
            b.column()
                .width(120)
                .height(120)
                .style(PanelStyle::Sidebar)
                .bind(&mut sidebar);
            b.column()
                .width(180)
                .height(100)
                .style(PanelStyle::Bubble { outgoing: false })
                .bind(&mut bubble);
        });
    });
    let sidebar = ui.rect(sidebar);
    let bubble = ui.rect(bubble);
    let mut surface = Surface::new(320, 120);
    ui.paint(&mut surface.canvas());
    let sample = |x, y| surface.pixels()[y as usize * surface.stride() + x as usize];
    assert_eq!(
        sample(sidebar.x + sidebar.w / 2, sidebar.y + sidebar.h / 2),
        expected_sidebar.0,
        "navigation must retain its own dark surface"
    );
    assert_eq!(
        sample(bubble.x + bubble.w / 2, bubble.y + bubble.h / 2),
        expected_bubble.0,
        "assistant bubbles must not inherit the sidebar or toolbar surface"
    );
}

#[test]
fn dark_palette_matches_measured_native_grok_surfaces() {
    use vibe_ui::Color;
    let colors = Theme::dark(harness::fonts()).colors;
    assert_eq!(colors.bg, Color::hex(0x121212));
    assert_eq!(colors.sidebar, Color::hex(0x0E0E0E));
    assert_eq!(colors.sidebar_border, Color::hex(0x1C1C1C));
    assert_eq!(colors.input, Color::hex(0x1F1F1F));
    assert_eq!(colors.text, Color::hex(0xF5F5F5));
    assert_eq!(colors.text_dim, Color::hex(0xA7A7A7));
}

#[test]
fn incoming_bubble_has_reference_gradient_and_transparent_corners() {
    let theme = Theme::dark(harness::fonts());
    let mut ui = Ui::<()>::new(theme, Size::new(160, 100));
    ui.build(|b| {
        b.column()
            .width(160)
            .height(100)
            .style(PanelStyle::Bubble { outgoing: false });
    });
    let mut surface = Surface::new(160, 100);
    ui.paint(&mut surface.canvas());
    let sample = |x, y| surface.pixels()[y * surface.stride() + x];
    assert_eq!(sample(80, 1), theme.colors.bubble_top.0);
    assert_eq!(sample(80, 98), theme.colors.bubble_bottom.0);
    assert_eq!(sample(0, 0), theme.colors.bg.0);
}

#[test]
fn modal_shell_uses_window_background_and_keeps_rounded_corners() {
    let theme = Theme::dark(harness::fonts());
    let mut ui = Ui::<()>::new(theme, Size::new(180, 120));
    ui.build(|b| {
        b.column()
            .fill()
            .style(PanelStyle::Fill(vibe_ui::Color::hex(0x773311)))
            .children(|b| {
                b.column().width(160).height(100).style(PanelStyle::Modal);
            });
    });
    let mut surface = Surface::new(180, 120);
    ui.paint(&mut surface.canvas());
    assert_eq!(surface.pixel(80, 50), Some(theme.colors.bg.0));
    assert_eq!(surface.pixel(0, 0), Some(0xff773311));
}
