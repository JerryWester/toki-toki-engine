//! A cue sheet with its waves, ready to play.

use std::ops::Range;

use toki_formats::Result;
use toki_formats::acb::{Cue, CueSheet, TrackStep, WaveArchive};

use crate::hca::Hca;

/// Enough of an `.awb` for the places of its waves, even in the one with the
/// music, which is too large to read whole.
pub const AWB_HEADER: usize = 0x10000;

#[derive(Debug)]
pub struct Bank {
    pub sheet: CueSheet,
    /// For each of [`CueSheet::waves`]; none if it is missing or broken.
    waves: Vec<Option<Hca>>,
}

impl Bank {
    /// Reads a cue sheet and the waves in it. Those in the `.awb` are added
    /// with [`Self::add`].
    pub fn parse(acb: &[u8]) -> Result<Self> {
        let mut sheet = CueSheet::parse(acb)?;
        // The waves are kept one by one.
        let memory = std::mem::take(&mut sheet.memory);
        let archive = match memory.is_empty() {
            true => WaveArchive::default(),
            false => WaveArchive::parse(&memory)?,
        };
        let waves = sheet
            .waves
            .iter()
            .map(|w| {
                let place = (!w.streamed).then(|| archive.find(w.id)).flatten()?;
                wave(&sheet.name, memory.get(place)?)
            })
            .collect();
        Ok(Self { sheet, waves })
    }

    #[cfg(test)]
    pub(crate) fn from_parts(sheet: CueSheet, waves: Vec<Option<Hca>>) -> Self {
        Self { sheet, waves }
    }

    /// Reads both files of a bank whole.
    pub fn with_streams(acb: &[u8], awb: Option<&[u8]>) -> Result<Self> {
        let mut bank = Self::parse(acb)?;
        if let Some(awb) = awb.filter(|_| bank.sheet.streams()) {
            for (index, place) in bank.streams(awb, None)? {
                if let Some(data) = awb.get(place) {
                    bank.add(index, data);
                }
            }
        }
        Ok(bank)
    }

    /// Where the `.awb` that starts with `header` has the waves of `cue`, or
    /// of all cues: index of each for [`Self::add`], and place.
    pub fn streams(&self, header: &[u8], cue: Option<u32>) -> Result<Vec<(usize, Range<usize>)>> {
        let archive = WaveArchive::parse(header)?;
        let wanted: Option<Vec<usize>> = cue.map(|cue| {
            let cue = self.sheet.cue(cue);
            cue.map_or(Vec::new(), |c| self.waves_of(c).collect())
        });
        Ok(self
            .sheet
            .waves
            .iter()
            .enumerate()
            .filter(|(i, w)| w.streamed && wanted.as_ref().is_none_or(|list| list.contains(i)))
            .filter_map(|(i, w)| Some((i, archive.find(w.id)?)))
            .collect())
    }

    pub fn add(&mut self, index: usize, data: &[u8]) {
        if let Some(slot) = self.waves.get_mut(index) {
            *slot = wave(&self.sheet.name, data);
        }
    }

    pub fn wave(&self, index: usize) -> Option<&Hca> {
        self.waves.get(index)?.as_ref()
    }

    /// Indices of the waves that a cue can play.
    pub fn waves_of<'a>(&'a self, cue: &'a Cue) -> impl Iterator<Item = usize> + 'a {
        let steps = cue.sequence.tracks.iter().flat_map(|t| &t.steps);
        steps.filter_map(|step| match *step {
            TrackStep::Play(synth) => self.sheet.synths.get(synth)?.wave,
            _ => None,
        })
    }

    /// How many waves are there, and how many the sheet lists.
    pub fn wave_count(&self) -> (usize, usize) {
        (self.waves.iter().flatten().count(), self.waves.len())
    }
}

fn wave(bank: &str, data: &[u8]) -> Option<Hca> {
    Hca::parse(data)
        .inspect_err(|err| log::warn!("a sound of {bank}: {err}"))
        .ok()
}
