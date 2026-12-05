//! App-owned decoration colors stay independent of the desktop theme and focus.
#[path = "common/raw.rs"]
mod raw;
use raw::Raw;
use vibe_proto::{ErrorCode, Event, Request, WindowPalette};
use vibe_wm::ClientId;

const PALETTE: WindowPalette = WindowPalette {
    background: 0xff123456,
    foreground: 0xffabcdef,
    border: 0xff456789,
};

fn title_background(r: &Raw, client: ClientId, window: u32) -> u32 {
    let frame = r.info(client, window).frame;
    r.fb.pixel(frame.x + frame.w / 2, frame.y + 5).unwrap()
}

#[test]
fn palette_survives_focus_changes_and_resets() {
    let mut r = Raw::new();
    let c = r.client();
    r.window(c, 7, 400, 300);
    r.wait(300);
    let default = title_background(&r, c, 7);
    r.req(c, Request::SetWindowPalette { window: 7, palette: Some(PALETTE) });
    r.wait(50);
    assert_eq!(title_background(&r, c, 7), PALETTE.background);
    let other = r.client();
    r.window(other, 8, 300, 200);
    r.wait(300);
    assert!(!r.info(c, 7).focused);
    assert_eq!(title_background(&r, c, 7), PALETTE.background);
    let frame = r.info(c, 7).frame;
    r.click(frame.x + 50, frame.y + 5);
    r.wait(50);
    assert!(r.info(c, 7).focused);
    r.req(c, Request::SetWindowPalette { window: 7, palette: None });
    r.wait(50);
    assert_eq!(title_background(&r, c, 7), default);
}

#[test]
fn palettes_only_accept_owned_windows_and_opaque_colors() {
    let mut r = Raw::new();
    let owner = r.client();
    r.window(owner, 7, 400, 300);
    r.wait(300);
    let default = title_background(&r, owner, 7);
    let other = r.client();
    r.req(other, Request::SetWindowPalette { window: 7, palette: Some(PALETTE) });
    assert!(r.take(other).contains(&Event::Error { code: ErrorCode::BadWindow, window: 7 }));
    r.req(owner, Request::SetWindowPalette {
        window: 7,
        palette: Some(WindowPalette { background: 0x7f123456, ..PALETTE }),
    });
    assert!(r.take(owner).contains(&Event::Error { code: ErrorCode::BadValue, window: 7 }));
    r.wait(50);
    assert_eq!(title_background(&r, owner, 7), default);
}

#[test]
fn desktop_theme_changes_preserve_override_and_reset_uses_latest_theme() {
    let mut r = Raw::new();
    let c = r.client();
    r.window(c, 7, 400, 300);
    r.wait(300);
    let light = title_background(&r, c, 7);
    r.req(c, Request::SetWindowPalette { window: 7, palette: Some(PALETTE) });
    r.req(c, Request::SetSetting { setting: vibe_proto::Setting::Dark(true) });
    r.wait(50);
    assert_eq!(title_background(&r, c, 7), PALETTE.background);
    r.req(c, Request::SetWindowPalette { window: 7, palette: None });
    r.wait(50);
    assert_ne!(title_background(&r, c, 7), PALETTE.background);
    assert_ne!(title_background(&r, c, 7), light);
}
