//! evdev input events → engine calls.

use vibe_proto::Button;
use vibe_rt::input::{self, InputEvent};
use vibe_wm::{Engine, WHEEL_NOTCH};

const MAX_PACKETS: usize = 4;
const MAX_ACTIONS: usize = 64;

#[derive(Clone, Copy)]
enum PointerAction {
    Button(Button, bool),
    Wheel(i32, i32),
}

struct Packet {
    device: Option<u8>,
    x: Option<i32>,
    y: Option<i32>,
    dx: i32,
    dy: i32,
    actions: [Option<PointerAction>; MAX_ACTIONS],
    len: usize,
}

impl Default for Packet {
    fn default() -> Self {
        Self {
            device: None,
            x: None,
            y: None,
            dx: 0,
            dy: 0,
            actions: [None; MAX_ACTIONS],
            len: 0,
        }
    }
}

impl Packet {
    fn flush(&mut self, eng: &mut Engine, now: u64) {
        if self.x.is_some() || self.y.is_some() {
            let p = eng.pointer();
            eng.pointer_motion(
                now,
                self.x.take().unwrap_or(p.x),
                self.y.take().unwrap_or(p.y),
            );
        }
        if self.dx != 0 || self.dy != 0 {
            eng.pointer_motion_relative(now, self.dx, self.dy);
            self.dx = 0;
            self.dy = 0;
        }
        for action in self.actions[..self.len].iter_mut().filter_map(Option::take) {
            match action {
                PointerAction::Button(button, down) => eng.pointer_button(now, button, down),
                PointerAction::Wheel(dx, dy) => eng.pointer_scroll(
                    now,
                    dx.saturating_mul(notch(eng)),
                    dy.saturating_mul(notch(eng)),
                ),
            }
        }
        self.len = 0;
        self.device = None;
    }

    fn push(&mut self, action: PointerAction, eng: &mut Engine, now: u64) {
        if self.len == MAX_ACTIONS {
            // Preserve every edge even for a malformed packet without a SYN boundary.
            let device = self.device;
            self.flush(eng, now);
            self.device = device;
        }
        self.actions[self.len] = Some(action);
        self.len += 1;
    }
}

/// QEMU's virtio tablet reports the wheel as these buttons when it has no wheel axis.
const BTN_GEAR_DOWN: u16 = 0x150;
const BTN_GEAR_UP: u16 = 0x151;

/// Pixels per wheel notch: [`WHEEL_NOTCH`] at the UI scale, so a notch scrolls the same
/// distance on screen at every scale.
fn notch(eng: &Engine) -> i32 {
    eng.scale().px(WHEEL_NOTCH)
}

/// Pointer state accumulated between `SYN_REPORT`s.
#[derive(Default)]
pub struct Decoder {
    packets: [Packet; MAX_PACKETS],
    /// Kernel timestamp (ns) of the last key press handed to the engine (latency probe).
    pub last_key_ns: u64,
    /// Held Ctrl / Alt / Shift (bit 0/1/2), for the debug chord only.
    held: u8,
    /// Set when the debug chord (Ctrl+Alt+Shift+F12) was pressed.
    pub debug_chord: bool,
}

impl Decoder {
    pub fn feed(&mut self, eng: &mut Engine, now: u64, evs: &[InputEvent]) {
        for e in evs {
            match (e.ev_type, e.code) {
                (input::EV_ABS, input::ABS_X) => self.packet(e.device, eng, now).x = Some(e.value),
                (input::EV_ABS, input::ABS_Y) => self.packet(e.device, eng, now).y = Some(e.value),
                (input::EV_REL, input::REL_X) => {
                    let packet = self.packet(e.device, eng, now);
                    packet.dx = packet.dx.saturating_add(e.value);
                }
                (input::EV_REL, input::REL_Y) => {
                    let packet = self.packet(e.device, eng, now);
                    packet.dy = packet.dy.saturating_add(e.value);
                }
                (input::EV_REL, input::REL_WHEEL) => self.packet(e.device, eng, now).push(
                    PointerAction::Wheel(0, e.value.saturating_neg()),
                    eng,
                    now,
                ),
                (input::EV_REL, input::REL_HWHEEL) => {
                    self.packet(e.device, eng, now)
                        .push(PointerAction::Wheel(e.value, 0), eng, now)
                }
                (input::EV_SYN, input::SYN_REPORT) => {
                    if let Some(packet) = self
                        .packets
                        .iter_mut()
                        .find(|packet| packet.device == Some(e.device))
                    {
                        packet.flush(eng, now);
                    }
                }
                (input::EV_SYN, input::SYN_DROPPED) => {
                    if let Some(packet) = self
                        .packets
                        .iter_mut()
                        .find(|packet| packet.device == Some(e.device))
                    {
                        *packet = Packet::default();
                    }
                }
                (input::EV_KEY, code) if e.value != input::KEY_REPEAT => {
                    let down = e.value == input::KEY_PRESSED;
                    match code {
                        BTN_GEAR_DOWN | BTN_GEAR_UP => {
                            if down {
                                let s = if code == BTN_GEAR_UP { -1 } else { 1 };
                                self.packet(e.device, eng, now).push(
                                    PointerAction::Wheel(0, s),
                                    eng,
                                    now,
                                );
                            }
                        }
                        c if c >= 0x100 => {
                            if let Some(button) = vibe_wm::button_from_evdev(c) {
                                self.packet(e.device, eng, now).push(
                                    PointerAction::Button(button, down),
                                    eng,
                                    now,
                                );
                            }
                        }
                        c => {
                            let bit = match c {
                                input::KEY_LEFTCTRL | input::KEY_RIGHTCTRL => 1,
                                input::KEY_LEFTALT | input::KEY_RIGHTALT => 2,
                                input::KEY_LEFTSHIFT | input::KEY_RIGHTSHIFT => 4,
                                _ => 0,
                            };
                            if down {
                                self.held |= bit;
                                self.last_key_ns = e.time_ns;
                                if c == input::KEY_F12 && self.held == 7 {
                                    self.debug_chord = true;
                                }
                            } else {
                                self.held &= !bit;
                            }
                            eng.key(now, c, down);
                        }
                    }
                }
                _ => {}
            }
        }
    }

    fn packet(&mut self, device: u8, eng: &mut Engine, now: u64) -> &mut Packet {
        let index = self
            .packets
            .iter()
            .position(|packet| packet.device == Some(device))
            .or_else(|| {
                self.packets
                    .iter()
                    .position(|packet| packet.device.is_none())
            })
            .unwrap_or_else(|| {
                self.packets[0].flush(eng, now);
                0
            });
        self.packets[index].device = Some(device);
        &mut self.packets[index]
    }
}

#[cfg(test)]
#[path = "input_tests.rs"]
mod tests;
