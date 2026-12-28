//! The window's icon. `assets/icon.ico` is `web/public/favicon.svg` drawn at 16 to 256 pixels:
//! bitmaps up to 64 pixels, PNG above.

use winit::window::{Icon, Window};

/// Gives the window and its taskbar button the icon.
pub fn set(window: &Window) {
    #[cfg(windows)]
    {
        use winit::dpi::PhysicalSize;
        use winit::platform::windows::{IconExtWindows, WindowExtWindows};

        // build.rs puts the icon into the executable, where Windows finds the sharpest size.
        let load = |points: f64| {
            let size = (points * window.scale_factor()).round() as u32;
            Icon::from_resource(1, Some(PhysicalSize::new(size, size))).ok()
        };
        if let (Some(small), Some(large)) = (load(16.0), load(32.0)) {
            window.set_window_icon(Some(small));
            window.set_taskbar_icon(Some(large));
            return;
        }
    }
    let icon = largest_bitmap(include_bytes!("../assets/icon.ico"))
        .and_then(|(size, rgba)| Icon::from_rgba(rgba, size, size).ok());
    window.set_window_icon(icon);
}

/// Width and RGBA pixels of the largest uncompressed picture in an .ico file.
fn largest_bitmap(ico: &[u8]) -> Option<(u32, Vec<u8>)> {
    let word = |at: usize| Some(u32::from_le_bytes(ico.get(at..at + 4)?.try_into().ok()?));
    let count = usize::from(*ico.get(4)?);
    let mut best = None;
    for entry in 0..count {
        let at = word(6 + entry * 16 + 12)? as usize;
        // A bitmap starts with the size of its header, a PNG with its signature.
        let (header, size) = (word(at)?, word(at + 4)?);
        if header == 40 && best.is_none_or(|(s, _)| size > s) {
            best = Some((size, at + 40));
        }
    }
    let (size, at) = best?;
    let row = size as usize * 4;
    let pixels = ico.get(at..at + row * size as usize)?;
    // Rows go from the bottom up, pixels are BGRA.
    let rgba = pixels
        .chunks(row)
        .rev()
        .flat_map(|row| row.chunks(4).flat_map(|p| [p[2], p[1], p[0], p[3]]))
        .collect();
    Some((size, rgba))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icon_file_has_a_window_icon() {
        let (size, rgba) = largest_bitmap(include_bytes!("../assets/icon.ico")).unwrap();
        assert_eq!((size, rgba.len()), (64, 64 * 64 * 4));
        // Clear in the corners, orange at the left edge, where the gear is red to orange.
        assert_eq!(rgba[3], 0);
        let left = &rgba[(33 * 64 + 3) * 4..][..4];
        assert!(left[0] > 200 && left[2] < 80 && left[3] == 255, "{left:?}");
    }
}
