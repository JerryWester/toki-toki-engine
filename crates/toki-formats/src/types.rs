//! High-level inventory of Dragon Ball Xenoverse 2 binary file formats.
//!
//! Individual parsers will live in dedicated modules as each subsystem comes online.

/// Recognized Xenoverse 2 asset container and data formats.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Xv2Format {
    /// CRIWARE archive (`data.cpk`).
    Cpk,
    /// 3D character/stage mesh data (`#EMD`).
    Emd,
    /// Embedded texture/shader pack (`#EMB`).
    Emb,
    /// Skeleton hierarchy (`#ESK`).
    Esk,
    /// Skeletal/camera animation (`#EAN`).
    Ean,
    /// Battle Action — frame data, hitboxes, invincibility, cancel windows (`#BAC`).
    Bac,
    /// Battle Command — combo trees & input transitions (`#BCM`).
    Bcm,
    /// Battle Skill Action — ki blasts, beams, and projectile behaviors (`#BSA`).
    Bsa,
    /// Material definitions (`#EMM`).
    Emm,
}

impl Xv2Format {
    /// Identifies a format from its 4-byte file header magic, if known.
    pub fn from_magic(magic: [u8; 4]) -> Option<Self> {
        match &magic {
            b"CPK " => Some(Self::Cpk),
            b"#EMD" => Some(Self::Emd),
            b"#EMB" => Some(Self::Emb),
            b"#ESK" => Some(Self::Esk),
            b"#EAN" => Some(Self::Ean),
            b"#BAC" => Some(Self::Bac),
            b"#BCM" => Some(Self::Bcm),
            b"#BSA" => Some(Self::Bsa),
            b"#EMM" => Some(Self::Emm),
            _ => None,
        }
    }
}
