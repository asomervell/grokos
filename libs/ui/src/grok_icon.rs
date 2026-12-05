//! The original Grok Bot app icon, preserved as full-colour premultiplied pixels.

use vibe_gfx::{Filter, Rect, Surface};

const SIDE: usize = 128;
const DATA: &[u8] = include_bytes!("../../../assets/brand/grok-bot-128.rle");

/// Decodes the bundled icon once for a caller-owned image cache.
pub(crate) fn surface() -> Surface<'static> {
    decode(DATA).expect("bundled Grok Bot icon has valid premultiplied pixel data")
}

/// Scales the original image without changing its colours or transparency.
pub(crate) fn rasterize(size: i32) -> Surface<'static> {
    let size = size.clamp(1, 512);
    let source = surface();
    let mut target = Surface::new(size, size);
    target.canvas().blit_scaled(
        &source.view(),
        source.bounds(),
        Rect::new(0, 0, size, size),
        Filter::Bilinear,
    );
    target
}

fn decode(data: &[u8]) -> Option<Surface<'static>> {
    let (runs, remainder) = data.as_chunks::<6>();
    if !remainder.is_empty() {
        return None;
    }
    let mut surface = Surface::new(SIDE as i32, SIDE as i32);
    let mut offset = 0_usize;
    for run in runs {
        let count = u16::from_le_bytes([run[0], run[1]]) as usize;
        let pixel = u32::from_le_bytes([run[2], run[3], run[4], run[5]]);
        let alpha = pixel >> 24;
        if count == 0
            || [pixel >> 16 & 255, pixel >> 8 & 255, pixel & 255]
                .iter()
                .any(|channel| *channel > alpha)
        {
            return None;
        }
        let end = offset.checked_add(count)?;
        surface.pixels_mut().get_mut(offset..end)?.fill(pixel);
        offset = end;
    }
    (offset == SIDE * SIDE).then_some(surface)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_icon_preserves_transparency_and_both_brand_colours() {
        let icon = surface();
        assert_eq!(icon.size(), vibe_gfx::Size::new(128, 128));
        assert_eq!(icon.pixel(0, 0), Some(0));
        assert!(icon.pixels().contains(&0xFFFF_FFFF));
        assert!(icon.pixels().contains(&0xFF00_0000));
    }

    #[test]
    fn malformed_raster_runs_are_rejected() {
        assert!(decode(&[1]).is_none());
        assert!(decode(&[0, 0, 0, 0, 0, 0]).is_none());
        assert!(decode(&[1, 0, 255, 255, 255, 0]).is_none());
        assert!(decode(&[1, 0, 0, 0, 0, 0]).is_none());
        assert!(decode(&[255, 255, 0, 0, 0, 255]).is_none());
    }

    #[test]
    fn scaled_icon_keeps_transparent_corners_and_opaque_pixels() {
        for size in [16, 24, 44, 64, 128] {
            let icon = rasterize(size);
            assert_eq!(icon.size(), vibe_gfx::Size::new(size, size));
            assert_eq!(icon.pixel(0, 0), Some(0), "size {size}");
            assert!(
                icon.pixels().iter().any(|pixel| pixel >> 24 == 255),
                "size {size}"
            );
        }
    }
}
