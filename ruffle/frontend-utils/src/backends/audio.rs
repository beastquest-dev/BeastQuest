use cpal::SampleFormat;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use ruffle_core::backend::audio::{
    AudioBackend, AudioMixer, DecodeError, RegisterError, SoundHandle, SoundInstanceHandle,
    SoundStreamInfo, SoundTransform, swf,
};
use ruffle_core::impl_audio_mixer_backend;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Debug, thiserror::Error)]
pub enum CpalError {
    #[error("No audio devices available")]
    NoDevices,

    #[error("Failed to get default output config")]
    DefaultStream(#[from] cpal::DefaultStreamConfigError),

    #[error("Unsupported sample format {0:?}")]
    UnsupportedSampleFormat(SampleFormat),

    #[error("Couldn't play the audio stream")]
    Play(#[from] cpal::PlayStreamError),

    #[error("Failed to construct audio stream")]
    Build(#[from] cpal::BuildStreamError),
}

pub struct CpalAudioBackend {
    device: cpal::Device,
    config: cpal::StreamConfig,
    sample_format: SampleFormat,
    stream: cpal::Stream,
    mixer: AudioMixer,
    /// AQW build: `pause` was called (the movie was paused, or the tab is behind another
    /// one): the stream is stopped and newly started sounds run silently by the clock.
    paused: bool,
    /// AQW build: set by the stream's error callback when its device went away (headphones
    /// unplugged, Bluetooth gone): `tick` opens the default device instead.
    device_lost: Arc<AtomicBool>,
    last_reopen: Option<std::time::Instant>,
}

impl CpalAudioBackend {
    pub fn new(preferred_device_name: Option<&str>) -> Result<Self, CpalError> {
        // Create CPAL audio device.
        let host = cpal::default_host();
        let device =
            get_suitable_output_device(preferred_device_name, &host).ok_or(CpalError::NoDevices)?;

        // Create audio stream for device.
        let config = device
            .default_output_config()
            .map_err(CpalError::DefaultStream)?;
        let sample_format = config.sample_format();
        let config = cpal::StreamConfig::from(config);
        let mixer = AudioMixer::new(config.channels as u8, config.sample_rate.0);
        let device_lost = Arc::new(AtomicBool::new(false));

        // Start the audio stream.
        let stream = build_stream(&device, &config, sample_format, &mixer, &device_lost)?;
        stream.play().map_err(CpalError::Play)?;

        Ok(Self {
            device,
            config,
            sample_format,
            stream,
            mixer,
            paused: false,
            device_lost,
            last_reopen: None,
        })
    }

    /// AQW build: after the device went away, plays on the system's default output device, if
    /// it takes the format the mixer mixes in (sounds are resampled to it as they start). At
    /// most every 2 seconds; until then the game runs on without sound, as before, and the
    /// sounds started meanwhile run silently by the clock.
    fn reopen_after_device_loss(&mut self) {
        if self
            .last_reopen
            .is_some_and(|at| at.elapsed() < std::time::Duration::from_secs(2))
        {
            return;
        }
        let first = self.last_reopen.is_none();
        self.last_reopen = Some(std::time::Instant::now());
        let Some(device) = cpal::default_host().default_output_device() else {
            return;
        };
        let Ok(default) = device.default_output_config() else {
            return;
        };
        let sample_format = default.sample_format();
        let config = cpal::StreamConfig::from(default);
        if config.channels != self.config.channels
            || config.sample_rate != self.config.sample_rate
        {
            if first {
                tracing::warn!(
                    "Audio device lost; the default device ({} channels, {} Hz) differs from the mixer's ({} channels, {} Hz): no sound until the game is restarted",
                    config.channels,
                    config.sample_rate.0,
                    self.config.channels,
                    self.config.sample_rate.0
                );
            }
            return;
        }
        let device_lost = Arc::new(AtomicBool::new(false));
        match build_stream(&device, &config, sample_format, &self.mixer, &device_lost) {
            Ok(stream) => {
                if !self.paused
                    && let Err(e) = stream.play()
                {
                    tracing::warn!("Audio: couldn't start the stream on the new device: {e}");
                    return;
                }
                tracing::info!(
                    "Audio device lost; now playing on {}",
                    device.name().unwrap_or_default()
                );
                self.stream = stream;
                self.device = device;
                self.config = config;
                self.sample_format = sample_format;
                self.device_lost = device_lost;
                self.mixer.leave_silent_mode();
                if self.paused {
                    self.mixer.enter_silent_mode();
                }
            }
            Err(e) => tracing::warn!("Audio: couldn't open the default device: {e}"),
        }
    }
}

fn build_stream(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    sample_format: SampleFormat,
    mixer: &AudioMixer,
    device_lost: &Arc<AtomicBool>,
) -> Result<cpal::Stream, CpalError> {
    let mixer = mixer.proxy();
    let lost = device_lost.clone();
    let error_handler = move |err| {
        if matches!(err, cpal::StreamError::DeviceNotAvailable) {
            lost.store(true, Ordering::Release);
        }
        tracing::error!("Audio stream error: {}", err);
    };

    Ok(match sample_format {
        cpal::SampleFormat::F32 => device.build_output_stream(
            config,
            move |buffer, _| mixer.mix::<f32>(buffer),
            error_handler,
            None,
        ),
        cpal::SampleFormat::I16 => device.build_output_stream(
            config,
            move |buffer, _| mixer.mix::<i16>(buffer),
            error_handler,
            None,
        ),
        cpal::SampleFormat::U16 => device.build_output_stream(
            config,
            move |buffer: &mut [u16], _| {
                // Since I couldn't easily make `mixer` work with `u16` samples,
                // we fill the buffer as if it was `&[i16]`, and then rotate
                // the sample values to make 32768 the equilibrium.
                mixer.mix::<i16>(bytemuck::cast_slice_mut(buffer));
                for s in buffer.iter_mut() {
                    *s = (*s).wrapping_add(32768);
                }
            },
            error_handler,
            None,
        ),
        _ => return Err(CpalError::UnsupportedSampleFormat(sample_format)),
    }?)
}

impl AudioBackend for CpalAudioBackend {
    impl_audio_mixer_backend!(mixer);

    // AQW build: a stream that can't be resumed or paused (its device went away) is logged,
    // not a panic, which aborted the whole app. While paused, sounds started run silently by
    // the clock (they end on time, and no pile of them plays at once when the tab is shown
    // again), as on Android.
    fn play(&mut self) {
        self.paused = false;
        self.mixer.leave_silent_mode();
        if let Err(e) = self.stream.play() {
            tracing::warn!("Couldn't resume the audio stream: {e}");
        }
    }

    fn pause(&mut self) {
        if self.paused {
            return;
        }
        self.paused = true;
        self.mixer.enter_silent_mode();
        if let Err(e) = self.stream.pause() {
            tracing::warn!("Couldn't pause the audio stream: {e}");
        }
    }

    fn tick(&mut self) {
        if self.paused {
            self.mixer.reap_exhausted_sounds();
        }
        if self.device_lost.load(Ordering::Acquire) {
            // Nothing is mixed any more: sounds started from now on run silently by the
            // clock, so they end on time instead of waiting for a device forever.
            self.mixer.enter_silent_mode();
            self.reopen_after_device_loss();
        }
    }
}

/// AQW build: asks the system for its default output device and format, which the first
/// time in a process takes about 100 ms (the audio system starting up). Called on a thread
/// early, it makes `CpalAudioBackend::new` quick.
pub fn warm_up() {
    if let Some(device) = cpal::default_host().default_output_device() {
        let _ = device.default_output_config();
    }
}

fn get_suitable_output_device(
    preferred_device_name: Option<&str>,
    host: &cpal::Host,
) -> Option<cpal::Device> {
    // First let's check for any user preference...
    if let Some(preferred_device_name) = preferred_device_name
        && let Ok(mut devices) = host.output_devices()
        && let Some(device) =
            devices.find(|device| device.name().ok().as_deref() == Some(preferred_device_name))
    {
        return Some(device);
    }

    // Then let's fall back to the device default
    host.default_output_device()
}

#[cfg(test)]
mod tests {
    use super::*;
    use ruffle_core::backend::audio::AudioBackend;

    /// A tenth of a second of 16-bit mono silence at 44.1 kHz.
    fn short_sound(data: &[u8]) -> swf::Sound<'_> {
        swf::Sound {
            id: 1,
            format: swf::SoundFormat {
                compression: swf::AudioCompression::UncompressedUnknownEndian,
                sample_rate: 44100,
                is_stereo: false,
                is_16_bit: true,
            },
            num_samples: (data.len() / 2) as u32,
            data,
        }
    }

    #[test]
    fn a_paused_backend_ends_sounds_on_time_and_resumes() {
        // Needs an output device; a machine without one has nothing to test.
        let Ok(mut backend) = CpalAudioBackend::new(None) else {
            eprintln!("no audio output device: skipped");
            return;
        };
        let data = vec![0u8; 8_820];
        let sound = backend.register_sound(&short_sound(&data)).unwrap();
        let event = swf::SoundInfo {
            event: swf::SoundEvent::Event,
            in_sample: None,
            out_sample: None,
            num_loops: 1,
            envelope: None,
        };
        backend.pause();
        backend.pause();
        let started = backend.start_sound(sound, &event).unwrap();
        assert!(backend.get_sound_position(started).is_some());
        std::thread::sleep(std::time::Duration::from_millis(250));
        backend.tick();
        // It ran silently by the clock and is gone, though nothing was mixed.
        assert!(backend.get_sound_position(started).is_none());
        assert_eq!(backend.mixer.instance_count(), 0, "the ended sound was removed");
        backend.play();
        backend.play();
        backend.tick();
        let after = backend.start_sound(sound, &event).unwrap();
        assert!(backend.get_sound_position(after).is_some());
    }
}
