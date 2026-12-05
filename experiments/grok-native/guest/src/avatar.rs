//! Original native vector avatars using each bot's saved appearance.

use vibe_gfx::{Path, Rasterizer, Transform};
use vibe_ui::{CanvasDraw, Color, Ui, WidgetId};

use crate::{Conversation, model::BotAvatar, ui::Msg};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Shape {
    Blob,
    Pebble,
    Cloud,
    #[default]
    Rounded,
    Capsule,
    Triangle,
    Hexagon,
    Diamond,
    Arch,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Avatar {
    shape: Shape,
    color: Option<BotColor>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct BotColor {
    light: Color,
    dark: Color,
    bubble_light: Color,
    bubble_dark: Color,
}

impl Avatar {
    pub(crate) fn for_bot(bot: &Conversation) -> Self {
        Self::from_appearance(&bot.avatar)
    }

    fn from_appearance(appearance: &BotAvatar) -> Self {
        Self {
            shape: Shape::from_name(appearance.shape.as_deref().unwrap_or("")),
            color: avatar_color(appearance.color.as_deref().unwrap_or("")),
        }
    }

    pub(crate) fn accent_color(&self, dark: bool) -> Option<Color> {
        self.color
            .map(|palette| if dark { palette.dark } else { palette.light })
    }

    pub(crate) fn user_bubble_color(&self, dark: bool) -> Option<Color> {
        self.color.map(|palette| {
            if dark {
                palette.bubble_dark
            } else {
                palette.bubble_light
            }
        })
    }

    pub(crate) fn draw_widget(&self, ui: &mut Ui<Msg>, canvas: WidgetId, selected: bool) {
        ui.draw_canvas(canvas, |cx| {
            cx.canvas.clear(Color::TRANSPARENT);
            let size = cx.size();
            self.paint(cx, size.w.min(size.h), selected);
        });
    }

    pub(crate) fn paint(&self, badge: &mut CanvasDraw<'_>, side: i32, selected: bool) {
        if side < 4 {
            return;
        }
        let background = self.accent_color(badge.theme.dark).unwrap_or(if selected {
            badge.theme.colors.accent
        } else {
            badge.theme.colors.control
        });
        let factor = side as f32 / 100.0;
        let transform = Transform::scale(factor, factor);
        let mut rasterizer = Rasterizer::new();
        rasterizer.fill_path(
            &mut badge.canvas,
            &self.shape.outline(),
            &transform,
            background,
        );
        rasterizer.stroke_path(
            &mut badge.canvas,
            &self.shape.eyes(),
            &transform,
            9.0 * factor,
            eye_ink(background),
        );
    }
}

impl Shape {
    fn from_name(name: &str) -> Self {
        match name {
            "blob" | "egg" => Self::Blob,
            "bean" | "leaf" | "pebble" | "teardrop" => Self::Pebble,
            "cloud" | "clover" | "flower" => Self::Cloud,
            "capsule" | "cylinder" => Self::Capsule,
            "wedge" | "house" => Self::Triangle,
            "hex" | "crystal" => Self::Hexagon,
            "gem" | "sparkle" | "star" => Self::Diamond,
            "dome" | "arch" | "shield" => Self::Arch,
            _ => Self::Rounded,
        }
    }

    fn outline(self) -> Path {
        let mut path = Path::new();
        match self {
            Self::Blob => {
                path.move_to(42.0, 6.0)
                    .cubic_to(62.0, 4.0, 91.0, 18.0, 94.0, 41.0)
                    .cubic_to(98.0, 61.0, 86.0, 84.0, 66.0, 91.0)
                    .cubic_to(41.0, 103.0, 17.0, 89.0, 9.0, 69.0)
                    .cubic_to(1.0, 45.0, 16.0, 10.0, 42.0, 6.0)
                    .close();
            }
            Self::Pebble => {
                path.move_to(9.0, 57.0)
                    .cubic_to(8.0, 31.0, 38.0, 20.0, 55.0, 16.0)
                    .cubic_to(76.0, 11.0, 92.0, 31.0, 93.0, 52.0)
                    .cubic_to(96.0, 70.0, 78.0, 86.0, 55.0, 88.0)
                    .cubic_to(31.0, 92.0, 11.0, 80.0, 9.0, 57.0)
                    .close();
            }
            Self::Cloud => {
                path.move_to(10.0, 57.0)
                    .cubic_to(0.0, 43.0, 12.0, 25.0, 29.0, 27.0)
                    .cubic_to(37.0, 6.0, 64.0, 5.0, 71.0, 27.0)
                    .cubic_to(88.0, 23.0, 101.0, 45.0, 90.0, 59.0)
                    .cubic_to(95.0, 80.0, 76.0, 90.0, 58.0, 87.0)
                    .cubic_to(35.0, 99.0, 7.0, 83.0, 10.0, 57.0)
                    .close();
            }
            Self::Rounded => {
                path.move_to(26.0, 18.0)
                    .cubic_to(41.0, 13.0, 62.0, 8.0, 76.0, 12.0)
                    .cubic_to(88.0, 14.0, 94.0, 42.0, 93.0, 61.0)
                    .cubic_to(94.0, 76.0, 75.0, 87.0, 57.0, 90.0)
                    .cubic_to(36.0, 95.0, 15.0, 94.0, 10.0, 76.0)
                    .cubic_to(6.0, 62.0, 3.0, 25.0, 26.0, 18.0)
                    .close();
            }
            Self::Capsule => {
                path.move_to(23.0, 26.0)
                    .cubic_to(39.0, 20.0, 61.0, 15.0, 74.0, 20.0)
                    .cubic_to(98.0, 27.0, 100.0, 58.0, 85.0, 70.0)
                    .cubic_to(73.0, 80.0, 42.0, 88.0, 28.0, 84.0)
                    .cubic_to(3.0, 79.0, 0.0, 37.0, 23.0, 26.0)
                    .close();
            }
            Self::Triangle => {
                path.move_to(17.0, 24.0)
                    .cubic_to(18.0, 10.0, 28.0, 5.0, 41.0, 12.0)
                    .cubic_to(61.0, 22.0, 83.0, 35.0, 91.0, 47.0)
                    .cubic_to(100.0, 62.0, 69.0, 82.0, 52.0, 88.0)
                    .cubic_to(36.0, 94.0, 16.0, 99.0, 11.0, 85.0)
                    .cubic_to(6.0, 73.0, 15.0, 49.0, 17.0, 24.0)
                    .close();
            }
            Self::Hexagon => {
                path.move_to(41.0, 10.0)
                    .quad_to(49.0, 6.0, 56.0, 10.0)
                    .line_to(83.0, 23.0)
                    .quad_to(91.0, 27.0, 91.0, 35.0)
                    .line_to(92.0, 63.0)
                    .quad_to(92.0, 72.0, 84.0, 77.0)
                    .line_to(60.0, 91.0)
                    .quad_to(52.0, 96.0, 44.0, 91.0)
                    .line_to(16.0, 77.0)
                    .quad_to(8.0, 72.0, 8.0, 64.0)
                    .line_to(7.0, 37.0)
                    .quad_to(7.0, 28.0, 15.0, 24.0)
                    .close();
            }
            Self::Diamond => {
                path.move_to(40.0, 15.0)
                    .quad_to(50.0, 4.0, 60.0, 15.0)
                    .line_to(88.0, 41.0)
                    .quad_to(98.0, 50.0, 88.0, 60.0)
                    .line_to(60.0, 86.0)
                    .quad_to(50.0, 99.0, 39.0, 87.0)
                    .line_to(12.0, 60.0)
                    .quad_to(3.0, 51.0, 12.0, 41.0)
                    .close();
            }
            Self::Arch => {
                path.move_to(12.0, 70.0)
                    .cubic_to(12.0, 39.0, 25.0, 13.0, 49.0, 11.0)
                    .cubic_to(73.0, 9.0, 89.0, 39.0, 90.0, 69.0)
                    .cubic_to(92.0, 88.0, 76.0, 92.0, 50.0, 91.0)
                    .cubic_to(26.0, 91.0, 11.0, 89.0, 12.0, 70.0)
                    .close();
            }
        }
        path
    }

    fn eyes(self) -> Path {
        let (x, y) = match self {
            Self::Triangle => (45.0, 50.0),
            Self::Arch => (50.0, 56.0),
            Self::Rounded | Self::Capsule => (54.0, 50.0),
            _ => (51.0, 49.0),
        };
        let mut path = Path::new();
        path.move_to(x - 13.0, y - 3.0)
            .quad_to(x - 10.0, y + 1.0, x - 8.0, y + 7.0)
            .move_to(x + 5.0, y - 6.0)
            .quad_to(x + 8.5, y - 2.0, x + 10.0, y + 3.0);
        path
    }
}

fn avatar_color(token: &str) -> Option<BotColor> {
    // Canonical Grok role fills: avatars use the bright fill; outgoing bubbles
    // use the darker role fill (or its hover fill in the light appearance).
    let (light, dark, bubble_light, bubble_dark) = match token {
        "black" => (0x000000, 0xFFFFFF, 0x1C1C1C, 0x3B3B3B),
        "brown" => (0xA06B39, 0xA16B39, 0x86592E, 0x8C5D31),
        "red" => (0xFB2B3E, 0xFC2C3E, 0xC82532, 0xCF2B35),
        "orange" => (0xFD690F, 0xF9670E, 0xD2550A, 0xCD5309),
        "yellow" => (0xF59312, 0xF69412, 0xC2730B, 0xC8770C),
        "lemon" => (0xFFD400, 0xFFD400, 0xFFD400, 0xFFD400),
        "green" => (0x14C16F, 0x14C370, 0x0D9655, 0x0E9F5A),
        "cyan" | "teal" => (0x13B7A2, 0x13B8A3, 0x0D9381, 0x0E9886),
        "blue" => (0x1E86FC, 0x1884FC, 0x126FD4, 0x116DD2),
        "violet" | "purple" => (0x8F59F9, 0x905AFB, 0x7442D1, 0x7845D7),
        "magenta" => (0xF93498, 0xFB3499, 0xC82779, 0xCF297E),
        "gray" => (0x959595, 0x777777, 0x959595, 0x777777),
        _ => return None,
    };
    Some(BotColor {
        light: Color::hex(light),
        dark: Color::hex(dark),
        bubble_light: Color::hex(bubble_light),
        bubble_dark: Color::hex(bubble_dark),
    })
}

fn brightness(color: Color) -> u32 {
    let squared = |value: u8| u32::from(value).pow(2);
    2126 * squared(color.r()) + 7152 * squared(color.g()) + 722 * squared(color.b())
}

fn eye_ink(color: Color) -> Color {
    if brightness(color) >= 255 * 255 * 700 {
        Color::BLACK
    } else {
        Color::WHITE
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vibe_gfx::{GlyphCache, Surface};
    use vibe_ui::{Fonts, IconCache, Theme, leak_font};

    #[test]
    fn saved_appearance_uses_native_shape_and_both_palette_colors() {
        let avatar = Avatar::from_appearance(&BotAvatar {
            shape: Some("wedge".into()),
            color: Some("brown".into()),
        });
        assert_eq!(avatar.shape, Shape::Triangle);
        assert_eq!(
            avatar.color,
            Some(BotColor {
                light: Color::hex(0xA06B39),
                dark: Color::hex(0xA16B39),
                bubble_light: Color::hex(0x86592E),
                bubble_dark: Color::hex(0x8C5D31),
            })
        );
        assert_eq!(avatar.accent_color(false), Some(Color::hex(0xA06B39)));
        assert_eq!(avatar.accent_color(true), Some(Color::hex(0xA16B39)));
    }

    #[test]
    fn outgoing_role_fill_is_independent_from_bright_avatar_fill() {
        let brown = Avatar::from_appearance(&BotAvatar {
            shape: None,
            color: Some("brown".into()),
        });
        assert_eq!(brown.user_bubble_color(false), Some(Color::hex(0x86592E)));
        assert_eq!(brown.user_bubble_color(true), Some(Color::hex(0x8C5D31)));
        let chief = Avatar::from_appearance(&BotAvatar {
            shape: None,
            color: Some("black".into()),
        });
        assert_eq!(chief.accent_color(true), Some(Color::WHITE));
        assert_eq!(chief.user_bubble_color(true), Some(Color::hex(0x3B3B3B)));
        assert_eq!(chief.user_bubble_color(false), Some(Color::hex(0x1C1C1C)));
    }

    #[test]
    fn unknown_appearance_keeps_a_themed_shape() {
        let avatar = Avatar::from_appearance(&BotAvatar {
            shape: Some("unknown".into()),
            color: Some("#abcdzz".into()),
        });
        assert_eq!(avatar.shape, Shape::Rounded);
        assert_eq!(avatar.color, None);
        assert_eq!(avatar_color("#+12345"), None);
        assert_eq!(eye_ink(Color::hex(0xA16B39)), Color::BLACK);
    }

    #[test]
    fn native_avatar_paints_saved_color_and_two_eyes_on_a_transparent_canvas() {
        let font = leak_font(include_bytes!("../../../../assets/fonts/Lato-Regular.ttf"))
            .expect("bundled desktop font parses");
        let theme = Theme::light(Fonts {
            ui: font,
            light: font,
            mono: font,
        });
        let mut surface = Surface::new(48, 48);
        let mut glyphs = GlyphCache::new(16 * 1024);
        let mut icons = IconCache::new();
        let mut paint = CanvasDraw {
            canvas: surface.canvas(),
            theme: &theme,
            glyphs: &mut glyphs,
            icons: &mut icons,
        };
        let avatar = Avatar::from_appearance(&BotAvatar {
            shape: Some("blob".into()),
            color: Some("brown".into()),
        });
        avatar.paint(&mut paint, 48, false);
        assert_eq!(surface.pixels()[0], Color::TRANSPARENT.0);
        assert_eq!(surface.pixels()[34 * 48 + 24], Color::hex(0xA06B39).0);
        assert_eq!(surface.pixels()[24 * 48 + 19], Color::BLACK.0);
        assert_eq!(surface.pixels()[22 * 48 + 28], Color::BLACK.0);
        assert_eq!(surface.pixels()[24 * 48 + 24], Color::hex(0xA06B39).0);
    }
}
