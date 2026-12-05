//! Shared native window controls keep their colors, hit targets, and scaling together.
#[path = "common/raw.rs"]
mod raw;

use raw::Raw;
use vibe_proto::{Event, Request, WindowFlags, WindowKind};
use vibe_ui::Scale;
use vibe_wm::{Config, Mode, Size};

fn desktop(percent: u16) -> (Raw, Scale) {
    let scale = Scale::new(percent).unwrap();
    let raw = Raw::with(Config {
        screen: Size::new(2560, 1600),
        scale: percent,
        ..Config::default()
    });
    (raw, scale)
}

#[test]
fn ordinary_windows_paint_round_traffic_lights_on_the_left_at_each_scale() {
    for percent in [100, 200] {
        let (mut r, scale) = desktop(percent);
        let c = r.client();
        r.window(c, 1, scale.px(400) as u32, scale.px(300) as u32);
        r.wait(300);
        let frame = r.info(c, 1).frame;
        for (x, color) in [(23, 0xffff5f57), (46, 0xfffebc2e), (69, 0xff28c840)] {
            assert_eq!(
                r.fb.pixel(frame.x + scale.px(x), frame.y + scale.px(19)),
                Some(color),
                "{percent}% control at {x}"
            );
        }
        assert_ne!(
            r.fb.pixel(frame.x + scale.px(16), frame.y + scale.px(12)),
            Some(0xffff5f57),
            "round corner at {percent}%"
        );
    }
}

#[test]
fn left_controls_minimize_maximize_restore_and_request_close() {
    for percent in [100, 200] {
        let (mut r, scale) = desktop(percent);
        let c = r.client();
        r.window(c, 1, scale.px(400) as u32, scale.px(300) as u32);
        r.wait(300);
        let original = r.info(c, 1).frame;
        r.click(original.x + scale.px(46), original.y + scale.px(19));
        r.wait(300);
        assert!(r.info(c, 1).minimized, "{percent}% minimize");
        let task = r.eng.taskbar_button(c, 1).unwrap();
        r.click(task.x + task.w / 2, task.y + task.h / 2);
        r.wait(300);
        assert!(!r.info(c, 1).minimized);
        let frame = r.info(c, 1).frame;
        r.click(frame.x + scale.px(69), frame.y + scale.px(19));
        r.wait(300);
        assert_eq!(r.info(c, 1).mode, Mode::Maximized);
        let frame = r.info(c, 1).frame;
        r.click(frame.x + scale.px(69), frame.y + scale.px(19));
        r.wait(300);
        assert_eq!(r.info(c, 1).frame, original);
        r.take(c);
        r.click(original.x + scale.px(23), original.y + scale.px(19));
        assert!(r.take(c).contains(&Event::CloseRequested { window: 1 }));
    }
}

#[test]
fn dialogs_show_disabled_minimize_and_maximize_controls() {
    let (mut r, scale) = desktop(200);
    let c = r.client();
    r.req(
        c,
        Request::CreateWindow {
            window: 1,
            kind: WindowKind::Dialog,
            parent: 0,
            flags: WindowFlags::NONE,
            title: "Dialog".into(),
            width: 600,
            height: 300,
            min_width: 1,
            min_height: 1,
            max_width: 0,
            max_height: 0,
        },
    );
    r.show(c, 1, 600, 300, 0xff306070);
    r.wait(300);
    let frame = r.info(c, 1).frame;
    assert_eq!(
        r.fb.pixel(frame.x + scale.px(23), frame.y + scale.px(19)),
        Some(0xffff5f57)
    );
    let yellow = r.fb.pixel(frame.x + scale.px(46), frame.y + scale.px(19));
    let green = r.fb.pixel(frame.x + scale.px(69), frame.y + scale.px(19));
    assert_eq!(
        yellow, green,
        "unavailable controls share the disabled color"
    );
    assert_ne!(yellow, Some(0xfffebc2e));
    assert_ne!(green, Some(0xff28c840));
    r.click(frame.x + scale.px(46), frame.y + scale.px(19));
    r.click(frame.x + scale.px(69), frame.y + scale.px(19));
    assert!(!r.info(c, 1).minimized);
    assert_eq!(r.info(c, 1).mode, Mode::Normal);
}

#[test]
fn inactive_controls_turn_gray_and_reveal_colors_on_hover() {
    let (mut r, scale) = desktop(200);
    let first = r.client();
    r.window(first, 1, 800, 600);
    r.wait(300);
    let frame = r.info(first, 1).frame;
    let other = r.client();
    r.window(other, 2, 500, 400);
    r.wait(300);
    assert!(!r.info(first, 1).focused);
    let red = (frame.x + scale.px(23), frame.y + scale.px(19));
    let yellow = (frame.x + scale.px(46), frame.y + scale.px(19));
    assert_eq!(r.fb.pixel(red.0, red.1), r.fb.pixel(yellow.0, yellow.1));
    assert_ne!(r.fb.pixel(red.0, red.1), Some(0xffff5f57));
    r.move_to(red.0, red.1);
    r.wait(50);
    assert_eq!(r.fb.pixel(yellow.0, yellow.1), Some(0xfffebc2e));
    assert!(!r.info(first, 1).focused, "hover does not focus the window");
    r.click(frame.x + scale.px(140), frame.y + scale.px(19));
    r.wait(50);
    assert!(r.info(first, 1).focused);
    assert_eq!(r.fb.pixel(red.0, red.1), Some(0xffff5f57));
}
