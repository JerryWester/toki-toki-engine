//! The blur of moves: the picture is smeared away from a point, more the farther from it.
//!
//! The game gives YEBIS a made-up camera of the frame before, with a narrower view and turned so
//! that the point stays where it is, and lets it blur by the motion between the two
//! (`PostFxInterface::setRadialBlurParam` in `dbxv2_slop_decomp`). The decomp leaves YEBIS out, so
//! what that does was read from `render_pass_x64.dll` (0x1800e2ef0, 0x1800e4a20): each pixel
//! becomes the plain average of the picture between it and where the other camera has it. The
//! depth of the scene does not matter. The longest way on the screen is a tenth of its height; if
//! it would be longer, all of them shrink.
//!
//! That the pixels look towards the point, and not away from it, is a reading of the matrices
//! there, and fits the footage: what is blurred has its halo on the far side.

use glam::{Mat3, Mat4, Quat, Vec2, Vec3};

use crate::screen_effect::Blur;

/// The longest way of the blur, where the screen is 2 high.
const LONGEST_WAY: f32 = 0.2;

/// How many parts a way is measured in.
const WAY_PARTS: usize = 8;

/// The other camera turns only this much of the way sideways.
const TURN_SIDEWAYS: f32 = 0.85;

/// The places whose ways are measured, mirrored to all four quarters of the screen.
const MEASURED: [Vec2; 7] = [
    Vec2::new(1.0, 1.0),
    Vec2::new(1.0, 0.0),
    Vec2::new(0.0, 1.0),
    Vec2::new(0.5, 0.5),
    Vec2::new(0.5, 0.0),
    Vec2::new(0.0, 0.5),
    Vec2::ZERO,
];

/// Both cameras.
struct Cameras {
    /// Half the width and height of their pictures, one ahead.
    now: Vec2,
    other: Vec2,
    /// From the axis of this camera to that of the other.
    turn: Quat,
}

impl Cameras {
    /// Where a place on the screen of a camera `share` of the way to the other one is for this
    /// camera. Takes and gives x and y from -1 to 1.
    fn matrix(&self, share: f32) -> Mat3 {
        let size = self.now.lerp(self.other, share);
        let turn = Quat::IDENTITY.slerp(self.turn, share);
        Mat3::from_diagonal(self.now.recip().extend(1.0))
            * Mat3::from_quat(turn)
            * Mat3::from_diagonal(size.extend(1.0))
    }

    /// The length of the way from a place on the screen, with the screen 2 high.
    fn way(&self, place: Vec2) -> f32 {
        let aspect = Vec2::new(self.now.x / self.now.y, 1.0);
        let mut last = place;
        (1..=WAY_PARTS)
            .map(|i| {
                let share = i as f32 / WAY_PARTS as f32;
                let next = project(self.matrix(share), place).clamp(Vec2::NEG_ONE, Vec2::ONE);
                ((next - std::mem::replace(&mut last, next)) * aspect).length()
            })
            .sum()
    }
}

fn project(matrix: Mat3, place: Vec2) -> Vec2 {
    let p = matrix * place.extend(1.0);
    p.truncate() / p.z
}

/// Where the blur of each place on the screen ends, for x and y from -1 to 1; the third number
/// divides the others. `None` leaves the picture sharp.
pub fn blur_matrix(blur: Blur, view: Mat4, projection: Mat4) -> Option<Mat3> {
    // Half the view and half of what the other camera lacks, for both directions.
    let now = Vec2::new(projection.x_axis.x, projection.y_axis.y).recip();
    let aspect = now.x / now.y;
    let half_view = Vec2::new(now.x.atan(), now.y.atan());
    let half_lost = Vec2::new(((blur.angle * 0.5).tan() * aspect).atan(), blur.angle * 0.5);
    let other_height = (half_view.y - half_lost.y).max(5e-7).tan();

    let center = (projection * view).project_point3(blur.center).truncate();
    let center_angle = Vec2::new((center.x * now.x).atan(), (center.y * now.y).atan());
    let turn = center_angle / half_view * half_lost;
    let axis = Vec3::new(turn.x.tan() * TURN_SIDEWAYS, turn.y.tan(), 1.0);
    if blur.angle <= 0.0 || !axis.is_finite() {
        return None;
    }
    let cameras = Cameras {
        now,
        other: Vec2::new(other_height * aspect, other_height),
        turn: Quat::from_rotation_arc(Vec3::Z, axis.normalize()),
    };
    let mirrors = [(1.0, 1.0), (-1.0, 1.0), (1.0, -1.0), (-1.0, -1.0)];
    let longest = (MEASURED.iter())
        .flat_map(|&place| mirrors.map(|(x, y)| cameras.way(place * Vec2::new(x, y))))
        .fold(0.0, f32::max);
    Some(cameras.matrix((LONGEST_WAY / longest).min(1.0)))
}

#[cfg(test)]
mod tests {
    use glam::camera::lh;

    use super::*;

    const ASPECT: f32 = 16.0 / 9.0;

    /// The ends of the blur of some places, with its point at `center` one metre ahead of a
    /// camera at the origin.
    fn ends<const N: usize>(angle: f32, center: Vec3, places: [Vec2; N]) -> [Vec2; N] {
        let view = lh::view::look_at_mat4(Vec3::ZERO, Vec3::Z, Vec3::Y);
        let projection = lh::proj::directx::perspective(0.8, ASPECT, 0.1, 100.0);
        let matrix = blur_matrix(Blur { center, angle }, view, projection).unwrap();
        places.map(|p| project(matrix, p))
    }

    #[test]
    fn a_blur_in_the_middle_scales_the_picture() {
        let [middle, side, top] = ends(0.02, Vec3::Z, [Vec2::ZERO, Vec2::X, Vec2::Y]);
        assert!(middle.length() < 1e-6);
        let scale = 0.39f32.tan() / 0.4f32.tan();
        assert!((side - Vec2::X * scale).length() < 1e-5, "{side}");
        assert!((top - Vec2::Y * scale).length() < 1e-5, "{top}");
    }

    #[test]
    fn the_point_of_the_blur_stays_sharp() {
        // Half way up, and as far down.
        let y = 0.5 * 0.4f32.tan();
        for y in [y, -y] {
            let place = Vec2::new(0.0, y / 0.4f32.tan());
            let [end] = ends(0.04, Vec3::new(0.0, y, 1.0), [place]);
            assert!((end - place).length() < 3e-3, "{place} to {end}");
        }
    }

    #[test]
    fn no_way_is_longer_than_a_tenth_of_the_screen() {
        // The strongest blur of the game's file is wider than the view.
        for angle in [0.35, 0.98] {
            let corner = Vec2::ONE;
            let [end] = ends(angle, Vec3::Z, [corner]);
            let way = ((end - corner) * Vec2::new(ASPECT, 1.0)).length();
            assert!((way - LONGEST_WAY).abs() < 1e-3, "{way}");
        }
    }

    #[test]
    fn nothing_happens_without_an_angle() {
        let blur = Blur {
            center: Vec3::Z,
            angle: 0.0,
        };
        let projection = lh::proj::directx::perspective(0.8, ASPECT, 0.1, 100.0);
        assert_eq!(blur_matrix(blur, Mat4::IDENTITY, projection), None);
    }
}
