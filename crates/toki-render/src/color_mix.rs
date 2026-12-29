//! Colours as hue, saturation and brightness, to mix them with sliders.

/// The ends of the three: degrees, then percent.
pub const HSV_ENDS: [u16; 3] = [360, 100, 100];

/// Red, green and blue of a colour given as [`HSV_ENDS`].
pub fn rgb_of_hsv([hue, saturation, value]: [u16; 3]) -> [u8; 3] {
    let part = f32::from(hue % 360) / 60.0;
    let saturation = f32::from(saturation.min(100)) / 100.0;
    let value = f32::from(value.min(100)) / 100.0;
    [5.0, 3.0, 1.0].map(|n: f32| {
        let k = (n + part) % 6.0;
        let share = k.min(4.0 - k).clamp(0.0, 1.0);
        (value * (1.0 - saturation * share) * 255.0).round() as u8
    })
}

/// The nearest to a colour. A grey has no hue, nor has black a saturation:
/// those stay as they were `before`.
pub fn hsv_of_rgb(rgb: [u8; 3], before: [u16; 3]) -> [u16; 3] {
    let [r, g, b] = rgb.map(f32::from);
    let most = r.max(g).max(b);
    let range = most - r.min(g).min(b);
    let hue = if range == 0.0 {
        before[0]
    } else {
        let sixth = if most == r {
            (g - b) / range
        } else if most == g {
            (b - r) / range + 2.0
        } else {
            (r - g) / range + 4.0
        };
        (sixth * 60.0).rem_euclid(360.0).round() as u16
    };
    let saturation = match most == 0.0 {
        true => before[1],
        false => (range / most * 100.0).round() as u16,
    };
    [hue, saturation, (most / 255.0 * 100.0).round() as u16]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sliders_reach_the_known_colors() {
        assert_eq!(rgb_of_hsv([0, 100, 100]), [255, 0, 0]);
        assert_eq!(rgb_of_hsv([360, 100, 100]), [255, 0, 0]);
        assert_eq!(rgb_of_hsv([60, 100, 100]), [255, 255, 0]);
        assert_eq!(rgb_of_hsv([240, 50, 100]), [128, 128, 255]);
        assert_eq!(rgb_of_hsv([90, 0, 50]), [128; 3]);
        assert_eq!(rgb_of_hsv([90, 80, 0]), [0; 3]);
    }

    #[test]
    fn colors_go_to_the_sliders_and_back() {
        for rgb in [[255, 128, 0], [12, 200, 77], [90, 30, 160], [255, 0, 40]] {
            let again = rgb_of_hsv(hsv_of_rgb(rgb, [0; 3]));
            for (a, b) in rgb.into_iter().zip(again) {
                assert!(a.abs_diff(b) <= 3, "{rgb:?} {again:?}");
            }
        }
        assert_eq!(hsv_of_rgb([51; 3], [200, 70, 90]), [200, 0, 20]);
        assert_eq!(hsv_of_rgb([0; 3], [200, 70, 90]), [200, 70, 0]);
    }
}
