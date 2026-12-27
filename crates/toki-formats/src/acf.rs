//! CRIWARE `.acf`: what all sounds of the game share. The volume over the
//! distance is a named curve here, and so is which categories of sounds get
//! quieter while another one plays.

use std::collections::HashMap;

use crate::Result;
use crate::utf::{UtfTable, UtfValue};

pub const ACF_PATH: &str = "data/sound/CARROT_SOUND.acf";

/// The control that the curves of the distance follow. The game sets 1; the
/// library counts from 1000 (0x14099605c).
const DISTANCE: u64 = 1001;

/// Volume over a control between 0 and 1.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Curve {
    points: Vec<(f32, f32)>,
}

impl Curve {
    pub fn new(points: Vec<(f32, f32)>) -> Self {
        Self { points }
    }

    /// Straight lines between the points. The game's curves have a type and a
    /// strength for each line; nearly all are straight.
    pub fn at(&self, x: f32) -> f32 {
        let after = self.points.partition_point(|p| p.0 < x);
        match (
            after.checked_sub(1).and_then(|i| self.points.get(i)),
            self.points.get(after),
        ) {
            (Some(&(x0, y0)), Some(&(x1, y1))) if x1 > x0 => y0 + (y1 - y0) * (x - x0) / (x1 - x0),
            (Some(&(_, y)), _) | (None, Some(&(_, y))) => y,
            (None, None) => 1.0,
        }
    }
}

/// While a sound of `source` plays, `target` fades to `level`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Ducking {
    pub source: u32,
    pub target: u32,
    pub level: f32,
    /// Milliseconds to fade down, and back up.
    pub down: u32,
    pub up: u32,
}

#[derive(Debug, Clone, Default)]
pub struct Acf {
    curves: HashMap<String, Curve>,
    pub ducking: Vec<Ducking>,
}

impl Acf {
    pub fn parse(data: &[u8]) -> Result<Self> {
        let header = UtfTable::parse(data)?;
        let table = |name: &str| header.get_table(0, name);
        let mut acf = Self::default();
        if let (Some(names), Some(curves), Some(graphs)) = (
            table("GlobalAisacNameTable")?,
            table("GlobalAisacTable")?,
            table("GraphTable")?,
        ) {
            for row in 0..names.rows.len() {
                let (Some(name), Some(index)) =
                    (names.get_str(row, "Name"), names.get_u64(row, "Index"))
                else {
                    continue;
                };
                if curves.get_u64(index as usize, "ControlId") != Some(DISTANCE) {
                    continue;
                }
                let graph = curves.get_bytes(index as usize, "GraphIndexes");
                let Some([hi, lo, ..]) = graph else {
                    continue;
                };
                let graph = usize::from(u16::from_be_bytes([*hi, *lo]));
                if let Some(curve) = volume_curve(&graphs, graph) {
                    acf.curves.insert(name.to_owned(), curve);
                }
            }
        }
        if let Some(t) = table("ReactTable")? {
            for row in 0..t.rows.len() {
                let number = |column| t.get_u64(row, column).unwrap_or(0) as u32;
                let Some(UtfValue::F32(level)) = t.get(row, "Level") else {
                    continue;
                };
                acf.ducking.push(Ducking {
                    source: number("Src"),
                    target: number("Dest"),
                    level: *level,
                    down: number("DecrementTime"),
                    up: number("IncrementTime"),
                });
            }
        }
        Ok(acf)
    }

    pub fn curve(&self, name: &str) -> Option<&Curve> {
        self.curves.get(name)
    }

    pub fn set_curve(&mut self, name: &str, curve: Curve) {
        self.curves.insert(name.to_owned(), curve);
    }

    pub fn curve_count(&self) -> usize {
        self.curves.len()
    }
}

fn volume_curve(graphs: &UtfTable, row: usize) -> Option<Curve> {
    const VOLUME: u64 = 1;
    if graphs.get_u64(row, "Type") != Some(VOLUME) {
        return None;
    }
    let controls = graphs.get_bytes(row, "Controls")?.as_chunks().0;
    let volumes = graphs.get_bytes(row, "Destinations")?.as_chunks().0;
    let points = controls.iter().map(|b| f32::from_be_bytes(*b)).zip(
        volumes
            .iter()
            .map(|b| f32::from(u16::from_be_bytes(*b)) / 10_000.0),
    );
    Some(Curve::new(points.collect()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follows_a_curve() {
        let curve = Curve::new(vec![(0.0, 1.0), (0.1, 0.5), (0.5, 0.0)]);
        assert_eq!(curve.at(0.0), 1.0);
        assert!((curve.at(0.05) - 0.75).abs() < 1e-6);
        assert!((curve.at(0.3) - 0.25).abs() < 1e-6);
        assert_eq!(curve.at(1.0), 0.0);
        assert_eq!(Curve::default().at(0.5), 1.0);
    }
}
