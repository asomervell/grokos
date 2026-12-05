use super::*;
use std::vec::Vec;
use vibe_proto::Event;
use vibe_wm::ClientId;

#[path = "../../../libs/wm/tests/common/raw.rs"]
mod raw;

fn event(device: u8, ev_type: u16, code: u16, value: i32) -> InputEvent {
    InputEvent {
        device,
        ev_type,
        code,
        value,
        ..InputEvent::default()
    }
}
fn setup() -> (raw::Raw, ClientId, i32, i32) {
    let mut r = raw::Raw::new();
    let c = r.client();
    r.window(c, 1, 400, 300);
    r.wait(300);
    let rect = r.info(c, 1).content;
    r.take(c);
    (r, c, rect.x, rect.y)
}
fn buttons(r: &mut raw::Raw, c: ClientId) -> Vec<(i32, i32, bool)> {
    r.drain();
    r.take(c)
        .into_iter()
        .filter_map(|e| match e {
            Event::PointerButton { x, y, pressed, .. } => Some((x, y, pressed)),
            _ => None,
        })
        .collect()
}

#[test]
fn cocoa_button_before_axes_uses_final_packet_position_for_both_edges() {
    let (mut r, c, x, y) = setup();
    let mut d = Decoder::default();
    d.feed(
        &mut r.eng,
        r.now,
        &[
            event(2, input::EV_KEY, input::BTN_LEFT, 1),
            event(2, input::EV_ABS, input::ABS_X, x + 100),
            event(2, input::EV_ABS, input::ABS_Y, y + 80),
            event(2, input::EV_KEY, input::BTN_LEFT, 0),
            event(2, input::EV_SYN, input::SYN_REPORT, 0),
        ],
    );
    assert_eq!(buttons(&mut r, c), vec![(100, 80, true), (100, 80, false)]);
}

#[test]
fn move_first_packets_keep_button_order() {
    let (mut r, c, x, y) = setup();
    let mut d = Decoder::default();
    for down in [1, 0] {
        d.feed(
            &mut r.eng,
            r.now,
            &[
                event(2, input::EV_ABS, input::ABS_X, x + 75),
                event(2, input::EV_ABS, input::ABS_Y, y + 65),
                event(2, input::EV_KEY, input::BTN_LEFT, down),
                event(2, input::EV_SYN, input::SYN_REPORT, 0),
            ],
        );
    }
    assert_eq!(buttons(&mut r, c), vec![(75, 65, true), (75, 65, false)]);
}

#[test]
fn split_packet_waits_for_its_own_device_and_drop_clears_edges() {
    let (mut r, c, x, y) = setup();
    let mut d = Decoder::default();
    d.feed(
        &mut r.eng,
        r.now,
        &[
            event(2, input::EV_KEY, input::BTN_LEFT, 1),
            event(1, input::EV_SYN, input::SYN_REPORT, 0),
        ],
    );
    assert!(buttons(&mut r, c).is_empty());
    d.feed(
        &mut r.eng,
        r.now,
        &[
            event(2, input::EV_ABS, input::ABS_X, x + 140),
            event(2, input::EV_ABS, input::ABS_Y, y + 95),
            event(2, input::EV_KEY, input::BTN_LEFT, 0),
            event(2, input::EV_SYN, input::SYN_REPORT, 0),
        ],
    );
    assert_eq!(buttons(&mut r, c), vec![(140, 95, true), (140, 95, false)]);
    d.feed(
        &mut r.eng,
        r.now,
        &[
            event(2, input::EV_KEY, input::BTN_LEFT, 1),
            event(2, input::EV_SYN, input::SYN_DROPPED, 0),
            event(2, input::EV_SYN, input::SYN_REPORT, 0),
        ],
    );
    assert!(buttons(&mut r, c).is_empty());
}

#[test]
fn wheel_uses_packet_position_and_keyboard_remains_immediate() {
    let (mut r, c, x, y) = setup();
    let mut d = Decoder::default();
    d.feed(
        &mut r.eng,
        r.now,
        &[
            event(2, input::EV_REL, input::REL_WHEEL, 1),
            event(2, input::EV_ABS, input::ABS_X, x + 110),
            event(2, input::EV_ABS, input::ABS_Y, y + 90),
            event(2, input::EV_SYN, input::SYN_REPORT, 0),
            event(1, input::EV_KEY, 30, 1),
            event(1, input::EV_KEY, 30, 0),
        ],
    );
    r.drain();
    let events = r.take(c);
    assert!(
        events
            .iter()
            .any(|e| matches!(e, Event::Scroll { x:110, y:90, dy, .. } if *dy == -WHEEL_NOTCH))
    );
    assert_eq!(
        events
            .iter()
            .filter(|e| matches!(e, Event::Key { .. }))
            .count(),
        2
    );
}

#[test]
fn oversized_packet_retains_all_button_edges() {
    let (mut r, c, x, y) = setup();
    let mut d = Decoder::default();
    let mut events = vec![
        event(2, input::EV_ABS, input::ABS_X, x + 100),
        event(2, input::EV_ABS, input::ABS_Y, y + 80),
    ];
    for i in 0..80 {
        events.push(event(
            2,
            input::EV_KEY,
            input::BTN_LEFT,
            i32::from(i % 2 == 0),
        ));
    }
    events.push(event(2, input::EV_SYN, input::SYN_REPORT, 0));
    d.feed(&mut r.eng, r.now, &events);
    let delivered = buttons(&mut r, c);
    assert_eq!(delivered.len(), 80);
    assert!(
        delivered
            .iter()
            .enumerate()
            .all(|(i, edge)| *edge == (100, 80, i % 2 == 0))
    );
}
