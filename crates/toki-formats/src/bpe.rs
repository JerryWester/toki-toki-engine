//! `#BPE` (`data/pe/cmn.bpe`): the screen effects that moves start, such as the darkening of an
//! awoken skill. An effect has tracks of several types. Not read are the feedback and the gradients
//! (`Pe::Track`, `TYPE_FEEDBACK` and `TYPE_GRADIENT`) and type 7. The layout of the others is that
//! of `Game/Pe/EffectData.h` and `Player.cpp` in `dbxv2_slop_decomp`.

use crate::Result;
use crate::bin_util::*;

const MAGIC: [u8; 4] = *b"#BPE";

const TRACK_SIZE: usize = 0x30;
const TRACK_BLUR: u16 = 0;
const BLUR_KEY_SIZE: usize = 8;
const TRACK_EXPOSURE: u16 = 1;
const EXPOSURE_KEY_SIZE: usize = 0x10;
const TRACK_FILTER: u16 = 2;
const FILTER_KEY_SIZE: usize = 0x34;
const TRACK_FADE: u16 = 3;
const FADE_KEY_SIZE: usize = 0x18;
const TRACK_HAZE: u16 = 5;
const HAZE_KEY_SIZE: usize = 0x30;
const TRACK_SHAPE: u16 = 6;
const SHAPE_KEY_SIZE: usize = 0x30;
const TRACK_FILL: u16 = 8;
const FILL_KEY_SIZE: usize = 0x1C;
const TRACK_EDGE: u16 = 9;
const EDGE_KEY_SIZE: usize = 0x24;
const FLAG_LOOP: u32 = 1;
const FLAG_FOLLOW: u32 = 2;

/// One color of a fill (`FillKey`). The "use the scene's values" switch at +4 is off everywhere
/// in the game's file and not read.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FillKey {
    pub frame: u16,
    /// How the color meets the picture (`BgFillParam::blend_mode`).
    pub blend: u32,
    pub color: [f32; 4],
}

/// Covers the picture with one color.
#[derive(Debug, Clone, PartialEq)]
pub struct FillTrack {
    pub start: u16,
    pub end: u16,
    /// The last key is for the end of a loop.
    pub keys: Vec<FillKey>,
}

/// How the colors of the whole picture change (`ColorFilterKey`), in the order of the steps. The
/// game also turns the hue first (+8). Its file does so in three effects only, by one degree or
/// where no color is left, so that is not read, and neither is the switch at +4, which is off.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FilterKey {
    pub frame: u16,
    /// 0 is grey, 1 leaves colors alone.
    pub saturation: f32,
    pub scale: [f32; 3],
    /// Around mid grey (0.5).
    pub contrast: [f32; 3],
    pub offset: [f32; 3],
}

/// The color that the whole picture fades to (`ColorFilter40Key`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FadeKey {
    pub frame: u16,
    /// RGB, and how far to go towards it.
    pub color: [f32; 4],
}

/// How strong a blur is at one time (`FloatKey`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BlurKey {
    pub frame: u16,
    /// How much narrower the view is that the picture is blurred towards, in radians.
    pub angle: f32,
}

/// Blurs the whole picture away from a point.
#[derive(Debug, Clone, PartialEq)]
pub struct BlurTrack {
    /// The point, from the place of the effect.
    pub offset: [f32; 3],
    pub track: Track<BlurKey>,
}

/// How bright the picture is at one time (`State64Key`). The switch at +4 is off everywhere.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ExposureKey {
    pub frame: u16,
    /// Times the light of the picture, 1 leaves it alone.
    pub exposure: f32,
    /// How much light is white.
    pub white: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShapeKind {
    Ring,
    Wave,
}

/// A shape at one time (`KeyFrame`), with `frame` counted from its own start.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ShapeKey {
    pub frame: u16,
    /// In metres.
    pub radius: f32,
    pub color: [f32; 4],
    /// They depend on the kind of the shape.
    pub params: [f32; 5],
}

/// A flat shape in front of the effect's place through which the picture looks bent
/// (`ShapeData`). It begins with the effect, and again when it is over before the track is.
#[derive(Debug, Clone, PartialEq)]
pub struct ShapeTrack {
    pub kind: ShapeKind,
    /// In frames.
    pub life: i16,
    /// How it meets the picture: 0 covers it, 1 adds and 2 subtracts.
    pub blend: u8,
    /// How far it is moved towards the camera.
    pub depth: f32,
    pub track: Track<ShapeKey>,
}

/// A patch of heat haze at one time (`KeyFrame`), with `frame` counted from its own start. The
/// file also moves the noise along a third axis, which is always 0, and hides patches behind the
/// near limit of the camera (the last number), which the game leaves at 0. Both are not read.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HazeKey {
    pub frame: u16,
    /// Half the width of the square, in metres.
    pub radius: f32,
    /// How far the corners bend the picture: top left, top right, bottom left, bottom right. In
    /// the file this looks like a color whose alpha is the strength, but it is not used as one.
    pub corners: [f32; 4],
    /// How much of the noise picture the square covers, and from where.
    pub noise_scale: [f32; 2],
    pub noise_offset: [f32; 2],
}

/// Sends out patches of heat haze that rise (`EmitterData`).
#[derive(Debug, Clone, PartialEq)]
pub struct HazeTrack {
    /// How many frames a patch lasts.
    pub life: i16,
    /// New patches in every frame of the track.
    pub rate: u16,
    /// They start on a circle around the effect's place, somewhere in a range of heights.
    pub radius: f32,
    pub height: f32,
    pub height_range: f32,
    /// In metres per second.
    pub speed: f32,
    pub speed_range: f32,
    /// How far they are moved towards the camera.
    pub depth: f32,
    pub track: Track<HazeKey>,
}

/// What a track does from `start` until before `end`.
#[derive(Debug, Clone, PartialEq)]
pub struct Track<Key> {
    pub start: u16,
    pub end: u16,
    pub keys: Vec<Key>,
}

/// The glow around a fighter at one time (`EdgeKey`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EdgeKey {
    pub frame: u16,
    /// The distances in metres between which the strength changes.
    pub range: [f32; 2],
    /// The strength at both distances.
    pub strength: [f32; 2],
    pub color: [f32; 4],
}

/// Draws a glowing outline around the effect's fighter.
#[derive(Debug, Clone, PartialEq)]
pub struct EdgeTrack {
    pub start: u16,
    pub end: u16,
    pub keys: Vec<EdgeKey>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ScreenEffect {
    pub is_loop: bool,
    /// Its place stays on the fighter and is not only taken when it starts.
    pub follows: bool,
    /// In frames.
    pub length: i16,
    pub blur: Option<BlurTrack>,
    pub fill: Option<FillTrack>,
    pub filter: Option<Track<FilterKey>>,
    pub fade: Option<Track<FadeKey>>,
    pub edge: Option<EdgeTrack>,
    pub exposure: Option<Track<ExposureKey>>,
    pub shape: Option<ShapeTrack>,
    pub haze: Option<HazeTrack>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BpeFile {
    effects: Vec<Option<ScreenEffect>>,
}

impl BpeFile {
    pub fn parse(d: &[u8]) -> Result<Self> {
        expect_magic(d, &MAGIC)?;
        let count = usize::from(u16_at(d, 0x12)?);
        let table = u32_at(d, 0x14)? as usize;
        let effects = (0..count)
            .map(|i| match u32_at(d, table + i * 4)? {
                0 => Ok(None),
                offset => parse_effect(d, offset as usize).map(Some),
            })
            .collect::<Result<_>>()?;
        Ok(Self { effects })
    }

    pub fn effect(&self, id: usize) -> Option<&ScreenEffect> {
        self.effects.get(id)?.as_ref()
    }
}

fn parse_effect(d: &[u8], at: usize) -> Result<ScreenEffect> {
    let tracks = at + u32_at(d, at + 0x0C)? as usize;
    let (mut blur, mut fill, mut edge) = (None, None, None);
    let (mut filter, mut fade) = (None, None);
    let (mut exposure, mut shape, mut haze) = (None, None, None);
    for i in 0..usize::from(u16_at(d, at + 0x0A)?) {
        let track = tracks + i * TRACK_SIZE;
        // The game takes the first track of each type.
        match u16_at(d, track)? {
            TRACK_BLUR if blur.is_none() => {
                blur = Some(BlurTrack {
                    offset: f32s_at(d, track + 8)?,
                    track: parse_track(d, track, BLUR_KEY_SIZE, parse_blur_key)?,
                });
            }
            TRACK_FILL if fill.is_none() => fill = Some(parse_fill(d, track)?),
            TRACK_EDGE if edge.is_none() => edge = Some(parse_edge(d, track)?),
            TRACK_FILTER if filter.is_none() => {
                filter = Some(parse_track(d, track, FILTER_KEY_SIZE, parse_filter_key)?);
            }
            TRACK_FADE if fade.is_none() => {
                fade = Some(parse_track(d, track, FADE_KEY_SIZE, parse_fade_key)?);
            }
            TRACK_EXPOSURE if exposure.is_none() => {
                exposure = Some(parse_track(
                    d,
                    track,
                    EXPOSURE_KEY_SIZE,
                    parse_exposure_key,
                )?);
            }
            TRACK_SHAPE if shape.is_none() => shape = parse_shape(d, track)?,
            TRACK_HAZE if haze.is_none() => haze = Some(parse_haze(d, track)?),
            _ => {}
        }
    }
    let flags = u32_at(d, at)?;
    Ok(ScreenEffect {
        is_loop: flags & FLAG_LOOP != 0,
        follows: flags & FLAG_FOLLOW != 0,
        length: i16_at(d, at + 4)?,
        blur,
        fill,
        filter,
        fade,
        edge,
        exposure,
        shape,
        haze,
    })
}

fn parse_track<Key>(
    d: &[u8],
    at: usize,
    key_size: usize,
    parse_key: impl Fn(&[u8], usize) -> Result<Key>,
) -> Result<Track<Key>> {
    let keys = at + u32_at(d, at + 0x2C)? as usize;
    Ok(Track {
        start: u16_at(d, at + 4)?,
        end: u16_at(d, at + 6)?,
        keys: (0..usize::from(u16_at(d, at + 0x2A)?))
            .map(|i| parse_key(d, keys + i * key_size))
            .collect::<Result<_>>()?,
    })
}

fn parse_blur_key(d: &[u8], key: usize) -> Result<BlurKey> {
    Ok(BlurKey {
        frame: u16_at(d, key)?,
        angle: f32_at(d, key + 4)?,
    })
}

fn parse_exposure_key(d: &[u8], key: usize) -> Result<ExposureKey> {
    Ok(ExposureKey {
        frame: u16_at(d, key)?,
        exposure: f32_at(d, key + 8)?,
        white: f32_at(d, key + 0x0C)?,
    })
}

/// `None` for a kind that the game does not draw.
fn parse_shape(d: &[u8], at: usize) -> Result<Option<ShapeTrack>> {
    let [kind, blend] = u16_at(d, at + 0x0A)?.to_le_bytes();
    let kind = match kind {
        0 => ShapeKind::Ring,
        1 => ShapeKind::Wave,
        _ => return Ok(None),
    };
    Ok(Some(ShapeTrack {
        kind,
        life: i16_at(d, at + 8)?,
        blend,
        depth: f32_at(d, at + 0x18)?,
        track: parse_track(d, at, SHAPE_KEY_SIZE, parse_shape_key)?,
    }))
}

fn parse_shape_key(d: &[u8], key: usize) -> Result<ShapeKey> {
    Ok(ShapeKey {
        frame: u16_at(d, key)?,
        radius: f32_at(d, key + 4)?,
        color: f32s_at(d, key + 8)?,
        params: f32s_at(d, key + 0x18)?,
    })
}

fn parse_haze(d: &[u8], at: usize) -> Result<HazeTrack> {
    let [height, height_range, speed, speed_range, radius, depth] = f32s_at(d, at + 0x0C)?;
    Ok(HazeTrack {
        life: i16_at(d, at + 8)?,
        rate: u16_at(d, at + 0x0A)?,
        radius,
        height,
        height_range,
        speed,
        speed_range,
        depth,
        track: parse_track(d, at, HAZE_KEY_SIZE, parse_haze_key)?,
    })
}

fn parse_haze_key(d: &[u8], key: usize) -> Result<HazeKey> {
    Ok(HazeKey {
        frame: u16_at(d, key)?,
        radius: f32_at(d, key + 4)?,
        corners: f32s_at(d, key + 8)?,
        noise_scale: f32s_at(d, key + 0x18)?,
        noise_offset: f32s_at(d, key + 0x20)?,
    })
}

fn parse_filter_key(d: &[u8], key: usize) -> Result<FilterKey> {
    Ok(FilterKey {
        frame: u16_at(d, key)?,
        saturation: f32_at(d, key + 0x0C)?,
        contrast: f32s_at(d, key + 0x10)?,
        offset: f32s_at(d, key + 0x1C)?,
        scale: f32s_at(d, key + 0x28)?,
    })
}

fn parse_fade_key(d: &[u8], key: usize) -> Result<FadeKey> {
    Ok(FadeKey {
        frame: u16_at(d, key)?,
        color: f32s_at(d, key + 8)?,
    })
}

fn parse_edge(d: &[u8], at: usize) -> Result<EdgeTrack> {
    let keys = at + u32_at(d, at + 0x2C)? as usize;
    Ok(EdgeTrack {
        start: u16_at(d, at + 4)?,
        end: u16_at(d, at + 6)?,
        keys: (0..usize::from(u16_at(d, at + 0x2A)?))
            .map(|i| {
                let key = keys + i * EDGE_KEY_SIZE;
                Ok(EdgeKey {
                    frame: u16_at(d, key)?,
                    range: f32s_at(d, key + 4)?,
                    strength: f32s_at(d, key + 0x0C)?,
                    color: f32s_at(d, key + 0x14)?,
                })
            })
            .collect::<Result<_>>()?,
    })
}

fn parse_fill(d: &[u8], at: usize) -> Result<FillTrack> {
    let keys = at + u32_at(d, at + 0x2C)? as usize;
    Ok(FillTrack {
        start: u16_at(d, at + 4)?,
        end: u16_at(d, at + 6)?,
        keys: (0..usize::from(u16_at(d, at + 0x2A)?))
            .map(|i| {
                let key = keys + i * FILL_KEY_SIZE;
                Ok(FillKey {
                    frame: u16_at(d, key)?,
                    blend: u32_at(d, key + 8)?,
                    color: f32s_at(d, key + 0x0C)?,
                })
            })
            .collect::<Result<_>>()?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_fill_behind_other_tracks() {
        let mut d = vec![0u8; 0x18 + 8 + 0x10 + 2 * TRACK_SIZE + FILL_KEY_SIZE];
        let mut put = |at: usize, bytes: &[u8]| d[at..at + bytes.len()].copy_from_slice(bytes);
        put(0, &MAGIC);
        put(0x12, &2u16.to_le_bytes());
        put(0x14, &0x18u32.to_le_bytes());
        // Effect 0 is empty.
        put(0x1C, &0x20u32.to_le_bytes());
        put(0x20, &1u32.to_le_bytes());
        put(0x24, &100i16.to_le_bytes());
        put(0x2A, &2u16.to_le_bytes());
        put(0x2C, &0x10u32.to_le_bytes());
        let fill = 0x30 + TRACK_SIZE;
        put(fill, &8u16.to_le_bytes());
        put(fill + 6, &100u16.to_le_bytes());
        put(fill + 0x2A, &1u16.to_le_bytes());
        put(fill + 0x2C, &(TRACK_SIZE as u32).to_le_bytes());
        let key = fill + TRACK_SIZE;
        put(key, &7u16.to_le_bytes());
        put(key + 8, &3u32.to_le_bytes());
        put(key + 0x18, &0.5f32.to_le_bytes());

        let file = BpeFile::parse(&d).unwrap();
        assert_eq!(file.effect(0), None);
        assert_eq!(file.effect(2), None);
        let effect = file.effect(1).unwrap();
        assert!(effect.is_loop);
        assert_eq!(effect.length, 100);
        let fill = effect.fill.as_ref().unwrap();
        assert_eq!((fill.start, fill.end), (0, 100));
        let key = FillKey {
            frame: 7,
            blend: 3,
            color: [0.0, 0.0, 0.0, 0.5],
        };
        assert_eq!(fill.keys, [key]);
    }

    #[test]
    fn reads_the_color_filter_and_the_fade() {
        let mut d = vec![0u8; 0x2C + 2 * TRACK_SIZE + FILTER_KEY_SIZE + FADE_KEY_SIZE];
        let mut put = |at: usize, bytes: &[u8]| d[at..at + bytes.len()].copy_from_slice(bytes);
        put(0, &MAGIC);
        put(0x12, &1u16.to_le_bytes());
        put(0x14, &0x18u32.to_le_bytes());
        put(0x18, &0x1Cu32.to_le_bytes());
        put(0x1C + 0x0A, &2u16.to_le_bytes());
        put(0x1C + 0x0C, &0x10u32.to_le_bytes());
        let filter = 0x2C;
        let fade = filter + TRACK_SIZE;
        for (track, kind, keys) in [
            (filter, TRACK_FILTER, 2 * TRACK_SIZE),
            (fade, TRACK_FADE, TRACK_SIZE + FILTER_KEY_SIZE),
        ] {
            put(track, &kind.to_le_bytes());
            put(track + 4, &90u16.to_le_bytes());
            put(track + 6, &250u16.to_le_bytes());
            put(track + 0x2A, &1u16.to_le_bytes());
            put(track + 0x2C, &(keys as u32).to_le_bytes());
        }
        let key = fade + TRACK_SIZE;
        put(key, &141u16.to_le_bytes());
        for i in 0..11 {
            put(key + 8 + i * 4, &(i as f32).to_le_bytes());
        }
        let key = key + FILTER_KEY_SIZE;
        put(key, &7u16.to_le_bytes());
        for i in 0..4 {
            put(key + 8 + i * 4, &(i as f32).to_le_bytes());
        }

        let file = BpeFile::parse(&d).unwrap();
        let effect = file.effect(0).unwrap();
        let filter = Track {
            start: 90,
            end: 250,
            keys: vec![FilterKey {
                frame: 141,
                saturation: 1.0,
                contrast: [2.0, 3.0, 4.0],
                offset: [5.0, 6.0, 7.0],
                scale: [8.0, 9.0, 10.0],
            }],
        };
        assert_eq!(effect.filter, Some(filter));
        let fade = Track {
            start: 90,
            end: 250,
            keys: vec![FadeKey {
                frame: 7,
                color: [0.0, 1.0, 2.0, 3.0],
            }],
        };
        assert_eq!(effect.fade, Some(fade));
    }

    /// Like effect 10, the short blur of many moves.
    #[test]
    fn reads_the_blur() {
        let mut d = vec![0u8; 0x1C + 0x10 + TRACK_SIZE + 2 * BLUR_KEY_SIZE];
        let mut put = |at: usize, bytes: &[u8]| d[at..at + bytes.len()].copy_from_slice(bytes);
        put(0, &MAGIC);
        put(0x12, &1u16.to_le_bytes());
        put(0x14, &0x18u32.to_le_bytes());
        put(0x18, &0x1Cu32.to_le_bytes());
        put(0x1C, &FLAG_FOLLOW.to_le_bytes());
        put(0x1C + 0x0A, &1u16.to_le_bytes());
        put(0x1C + 0x0C, &0x10u32.to_le_bytes());
        let track = 0x2C;
        put(track + 6, &10u16.to_le_bytes());
        put(track + 0x0C, &1.5f32.to_le_bytes());
        put(track + 0x2A, &2u16.to_le_bytes());
        put(track + 0x2C, &(TRACK_SIZE as u32).to_le_bytes());
        let key = track + TRACK_SIZE + BLUR_KEY_SIZE;
        put(key, &3u16.to_le_bytes());
        put(key + 4, &0.0873f32.to_le_bytes());

        let file = BpeFile::parse(&d).unwrap();
        let effect = file.effect(0).unwrap();
        assert!(effect.follows && !effect.is_loop);
        let key = |frame, angle| BlurKey { frame, angle };
        let blur = BlurTrack {
            offset: [0.0, 1.5, 0.0],
            track: Track {
                start: 0,
                end: 10,
                keys: vec![key(0, 0.0), key(3, 0.0873)],
            },
        };
        assert_eq!(effect.blur, Some(blur));
    }

    #[test]
    fn reads_a_flash_and_a_ring() {
        let keys = 0x1C + 0x10 + 2 * TRACK_SIZE;
        let mut d = vec![0u8; keys + EXPOSURE_KEY_SIZE + SHAPE_KEY_SIZE];
        let mut put = |at: usize, bytes: &[u8]| d[at..at + bytes.len()].copy_from_slice(bytes);
        put(0, &MAGIC);
        put(0x12, &1u16.to_le_bytes());
        put(0x14, &0x18u32.to_le_bytes());
        put(0x18, &0x1Cu32.to_le_bytes());
        put(0x1C + 0x0A, &2u16.to_le_bytes());
        put(0x1C + 0x0C, &0x10u32.to_le_bytes());
        let flash = 0x2C;
        put(flash, &TRACK_EXPOSURE.to_le_bytes());
        put(flash + 6, &6u16.to_le_bytes());
        put(flash + 0x2A, &1u16.to_le_bytes());
        put(flash + 0x2C, &(2 * TRACK_SIZE as u32).to_le_bytes());
        put(keys + 8, &5f32.to_le_bytes());
        put(keys + 0x0C, &10f32.to_le_bytes());
        let ring = flash + TRACK_SIZE;
        put(ring, &TRACK_SHAPE.to_le_bytes());
        put(ring + 6, &20u16.to_le_bytes());
        put(ring + 8, &100i16.to_le_bytes());
        put(ring + 0x0B, &[2]);
        put(ring + 0x18, &0.1f32.to_le_bytes());
        put(ring + 0x2A, &1u16.to_le_bytes());
        let key = keys + EXPOSURE_KEY_SIZE;
        put(ring + 0x2C, &((key - ring) as u32).to_le_bytes());
        put(key, &3u16.to_le_bytes());
        for i in 0..11 {
            put(key + 4 + i * 4, &(i as f32).to_le_bytes());
        }

        let file = BpeFile::parse(&d).unwrap();
        let effect = file.effect(0).unwrap();
        let exposure = Track {
            start: 0,
            end: 6,
            keys: vec![ExposureKey {
                frame: 0,
                exposure: 5.0,
                white: 10.0,
            }],
        };
        assert_eq!(effect.exposure, Some(exposure));
        let shape = ShapeTrack {
            kind: ShapeKind::Ring,
            life: 100,
            blend: 2,
            depth: 0.1,
            track: Track {
                start: 0,
                end: 20,
                keys: vec![ShapeKey {
                    frame: 3,
                    radius: 0.0,
                    color: [1.0, 2.0, 3.0, 4.0],
                    params: [5.0, 6.0, 7.0, 8.0, 9.0],
                }],
            },
        };
        assert_eq!(effect.shape, Some(shape));
    }

    #[test]
    fn reads_the_outline_of_a_fighter() {
        let mut d = vec![0u8; 0x1C + 0x10 + TRACK_SIZE + EDGE_KEY_SIZE];
        let mut put = |at: usize, bytes: &[u8]| d[at..at + bytes.len()].copy_from_slice(bytes);
        put(0, &MAGIC);
        put(0x12, &1u16.to_le_bytes());
        put(0x14, &0x18u32.to_le_bytes());
        put(0x18, &0x1Cu32.to_le_bytes());
        put(0x1C + 0x0A, &1u16.to_le_bytes());
        put(0x1C + 0x0C, &0x10u32.to_le_bytes());
        let track = 0x2C;
        put(track, &TRACK_EDGE.to_le_bytes());
        put(track + 6, &30u16.to_le_bytes());
        put(track + 0x2A, &1u16.to_le_bytes());
        put(track + 0x2C, &(TRACK_SIZE as u32).to_le_bytes());
        let key = track + TRACK_SIZE;
        put(key, &15u16.to_le_bytes());
        for i in 0..8 {
            put(key + 4 + i * 4, &(i as f32).to_le_bytes());
        }

        let file = BpeFile::parse(&d).unwrap();
        let edge = file.effect(0).unwrap().edge.as_ref().unwrap();
        assert_eq!((edge.start, edge.end), (0, 30));
        let key = EdgeKey {
            frame: 15,
            range: [0.0, 1.0],
            strength: [2.0, 3.0],
            color: [4.0, 5.0, 6.0, 7.0],
        };
        assert_eq!(edge.keys, [key]);
    }
}
