//! Sends the sounds of the battle to the speakers.

use toki_audio::battle::{BattleSound, MenuSound};
use toki_audio::mixer::{Volumes, mixer};

pub struct GameSound {
    pub battle: BattleSound,
    volumes: Volumes,
    muted: bool,
    device: Option<device::Device>,
}

impl GameSound {
    /// Without a sound device the game is silent.
    pub fn new(volumes: Volumes) -> Self {
        let (player, device) = match device::open() {
            Ok((player, device)) => (player, Some(device)),
            Err(e) => {
                log::warn!("no sound: {e}");
                (mixer(48_000).0, None)
            }
        };
        player.set_volumes(volumes);
        Self {
            battle: BattleSound::new(player),
            volumes,
            muted: false,
            device,
        }
    }

    pub fn volumes(&self) -> Volumes {
        self.volumes
    }

    pub fn set_volumes(&mut self, volumes: Volumes) {
        self.volumes = volumes;
        self.send_volumes();
    }

    pub fn toggle_mute(&mut self) {
        self.muted = !self.muted;
        self.send_volumes();
    }

    fn send_volumes(&self) {
        self.battle.player().set_volumes(match self.muted {
            true => Volumes {
                all: 0.0,
                ..self.volumes
            },
            false => self.volumes,
        });
    }

    pub fn play_menu(&mut self, sounds: Vec<MenuSound>) {
        for sound in sounds {
            self.battle.play_menu(sound);
        }
    }

    /// A browser only lets a page be heard once someone used it.
    pub fn wake(&self) {
        if let Some(device) = &self.device {
            device.wake();
        }
    }
}

/// `TOKI_VOLUME`, `TOKI_MUSIC` and `TOKI_VOICE_VOLUME`, in percent, over the
/// volumes from `before`.
pub fn volumes_from_env(before: Volumes, get: impl Fn(&str) -> Option<String>) -> Volumes {
    let percent = |name: &str, before: f32| {
        let Some(text) = get(name) else {
            return before;
        };
        match text.trim().parse::<f32>() {
            Ok(v) if (0.0..=100.0).contains(&v) => v / 100.0,
            _ => {
                log::warn!("{name}={text}: it can be 0 to 100");
                before
            }
        }
    };
    Volumes {
        all: percent("TOKI_VOLUME", before.all),
        music: percent("TOKI_MUSIC", before.music),
        voices: percent("TOKI_VOICE_VOLUME", before.voices),
        ..before
    }
}

#[cfg(has_devices)]
mod device {
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    use cpal::{FromSample, SampleFormat, SizedSample};
    use toki_audio::mixer::{Mixer, Player, mixer};

    /// Plays for as long as it lives.
    pub struct Device(cpal::Stream);

    impl Device {
        pub fn wake(&self) {
            if let Err(e) = self.0.play() {
                log::debug!("sound: {e}");
            }
        }
    }

    pub fn open() -> Result<(Player, Device), String> {
        let device = cpal::default_host()
            .default_output_device()
            .ok_or("there is no sound device")?;
        let config = device.default_output_config().map_err(|e| e.to_string())?;
        let format = config.sample_format();
        let config = config.config();
        let (player, mixer) = mixer(config.sample_rate);
        let stream = match format {
            SampleFormat::F32 => stream::<f32>(&device, config, mixer),
            SampleFormat::I16 => stream::<i16>(&device, config, mixer),
            SampleFormat::I32 => stream::<i32>(&device, config, mixer),
            SampleFormat::U16 => stream::<u16>(&device, config, mixer),
            other => return Err(format!("the device wants samples as {other}")),
        }?;
        stream.play().map_err(|e| e.to_string())?;
        Ok((player, Device(stream)))
    }

    fn stream<T: SizedSample + FromSample<f32>>(
        device: &cpal::Device,
        config: cpal::StreamConfig,
        mut mixer: Mixer,
    ) -> Result<cpal::Stream, String> {
        let channels = usize::from(config.channels);
        let mut stereo = Vec::new();
        let fill = move |out: &mut [T], _: &cpal::OutputCallbackInfo| {
            stereo.resize(out.len() / channels * 2, 0.0);
            mixer.render(&mut stereo);
            for (frame, from) in out.chunks_mut(channels).zip(stereo.chunks(2)) {
                match frame {
                    [one] => *one = T::from_sample((from[0] + from[1]) * 0.5),
                    // Speakers past the first two stay silent.
                    _ => {
                        for (i, to) in frame.iter_mut().enumerate() {
                            *to = T::from_sample(from.get(i).copied().unwrap_or(0.0));
                        }
                    }
                }
            }
        };
        device
            .build_output_stream(config, fill, |e| log::warn!("sound: {e}"), None)
            .map_err(|e| e.to_string())
    }
}

/// Linux builds without the feature `linux-devices` are for tests and have no
/// sound, so that they build without the ALSA headers.
#[cfg(not(has_devices))]
mod device {
    use toki_audio::mixer::Player;

    pub struct Device;

    impl Device {
        pub fn wake(&self) {}
    }

    pub fn open() -> Result<(Player, Device), String> {
        Err("this build has none (feature linux-devices)".to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_volumes() {
        let before = Volumes {
            voices: 0.2,
            ..Volumes::default()
        };
        let volumes = volumes_from_env(before, |name| match name {
            "TOKI_VOLUME" => Some("50".to_owned()),
            "TOKI_MUSIC" => Some("loud".to_owned()),
            _ => None,
        });
        assert_eq!(
            (volumes.all, volumes.music, volumes.voices),
            (0.5, 1.0, 0.2)
        );
    }
}
