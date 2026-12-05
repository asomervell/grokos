//! Native controls and resize behavior when content extends into the window header.
#[path = "common/raw.rs"]
mod raw;
use raw::Raw;
use vibe_proto::{Event, Request, WindowFlags};

fn window(r: &mut Raw) -> vibe_wm::ClientId {
    let client = r.client();
    r.create_ex(
        client,
        7,
        400,
        300,
        (160, 100),
        (0, 0),
        WindowFlags::RESIZABLE.with(WindowFlags::INTEGRATED_TITLEBAR),
    );
    let (w, h) = r.last_configure(client, 7).unwrap();
    assert_eq!((w, h), (400, 300), "header must not consume client space");
    r.show(client, 7, w, h, 0xff306070);
    r.wait(300);
    client
}

#[test]
fn native_controls_overlay_content_without_a_second_title_strip() {
    let mut r = Raw::new();
    let client = window(&mut r);
    let frame = r.info(client, 7).frame;
    assert_eq!((frame.w, frame.h), (400, 300));
    assert_eq!(
        r.fb.pixel(frame.x + 180, frame.y + 10),
        Some(0xff306070),
        "header uses client pixels"
    );
    assert_eq!(
        r.fb.pixel(frame.x + 23, frame.y + 22),
        Some(0xffff5f57),
        "close control remains native"
    );
    assert_ne!(
        r.fb.pixel(frame.x, frame.y),
        Some(0xff306070),
        "top corner stays rounded"
    );
    r.click(frame.x + 69, frame.y + 22);
    r.wait(300);
    assert!(r.info(client, 7).mode == vibe_wm::Mode::Maximized);
    let frame = r.info(client, 7).frame;
    r.click(frame.x + 69, frame.y + 22);
    r.wait(300);
    assert_ne!(r.info(client, 7).mode, vibe_wm::Mode::Maximized);
    let frame = r.info(client, 7).frame;
    r.click(frame.x + 23, frame.y + 22);
    assert!(
        r.take(client)
            .contains(&Event::CloseRequested { window: 7 })
    );
}

#[test]
fn declared_header_space_drags_while_app_controls_receive_pointer_events() {
    let mut r = Raw::new();
    let client = window(&mut r);
    r.req(
        client,
        Request::SetWindowDragRegions {
            window: 7,
            regions: vec![vibe_proto::Rect::new(90, 0, 100, 44)],
        },
    );
    let before = r.info(client, 7).frame;
    r.drag(
        (before.x + 140, before.y + 22),
        (before.x + 200, before.y + 60),
    );
    r.wait(100);
    let after = r.info(client, 7).frame;
    assert_eq!((after.x - before.x, after.y - before.y), (60, 38));
    r.take(client);
    r.click(after.x + 250, after.y + 22);
    assert!(
        r.take(client).iter().any(|e| matches!(
            e,
            Event::PointerButton {
                x: 250,
                y: 22,
                pressed: true,
                ..
            }
        )),
        "undeclared header buttons stay interactive"
    );
    r.drag(
        (after.right() - 1, after.bottom() - 1),
        (after.right() + 29, after.bottom() + 19),
    );
    r.wait(400);
    assert!(
        r.info(client, 7).frame.w > after.w,
        "native edge resize remains available"
    );
}

#[test]
fn drag_regions_require_ownership_and_bounded_geometry() {
    let mut r = Raw::new();
    let client = window(&mut r);
    let other = r.client();
    r.req(
        other,
        Request::SetWindowDragRegions {
            window: 7,
            regions: vec![],
        },
    );
    assert!(r.take(other).iter().any(|e| matches!(
        e,
        Event::Error {
            code: vibe_proto::ErrorCode::BadWindow,
            ..
        }
    )));
    for rect in [
        vibe_proto::Rect::new(-1, 0, 20, 20),
        vibe_proto::Rect::new(0, 0, 0, 20),
        vibe_proto::Rect::new(i32::MAX, 0, 20, 20),
    ] {
        r.req(
            client,
            Request::SetWindowDragRegions {
                window: 7,
                regions: vec![rect],
            },
        );
        assert!(r.take(client).iter().any(|e| matches!(
            e,
            Event::Error {
                code: vibe_proto::ErrorCode::BadValue,
                ..
            }
        )));
    }
}

#[test]
fn native_minimize_and_scaled_drag_handles_remain_available() {
    let mut r = Raw::new();
    let client = window(&mut r);
    r.req(
        client,
        Request::SetWindowDragRegions {
            window: 7,
            regions: vec![vibe_proto::Rect::new(90, 0, 100, 44)],
        },
    );
    r.req(
        client,
        Request::SetSetting {
            setting: vibe_proto::Setting::Scale(150),
        },
    );
    r.wait(300);
    let frame = r.info(client, 7).frame;
    assert_eq!(
        r.info(client, 7).content,
        frame,
        "scale change must not restore the extra strip"
    );
    r.drag((frame.x + 170, frame.y + 33), (frame.x + 190, frame.y + 53));
    r.wait(100);
    assert_ne!(r.info(client, 7).frame.origin(), frame.origin());
    let frame = r.info(client, 7).frame;
    r.click(frame.x + 69, frame.y + 33);
    r.wait(300);
    assert!(r.info(client, 7).minimized);
}
