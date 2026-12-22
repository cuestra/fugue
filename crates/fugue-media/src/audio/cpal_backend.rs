//! Feature-gated CPAL output adapter.
//!
//! Setup performs device discovery, format checks and stream construction. The
//! data callback only calls [`DeviceRenderer::render_into`], records atomics and
//! converts f32 to the device sample type. It does not allocate, lock, log,
//! block or fetch assets.
//!
//! No sample-rate conversion or downmix is implemented: the device rate must
//! match the decoded source, and the device may have extra channels (filled
//! with silence) but not fewer.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::time::Instant;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample, StreamConfig};

use super::{AudioError, AudioFormat, DecodedAudio, DeviceRenderer, MAX_GAIN, RenderReport};

const RECENT_CALLBACKS: usize = 128;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CpalStats {
    /// Completed data callbacks.
    pub callbacks: u64,
    /// Device frames submitted, including silent frames while stopped.
    pub frames: u64,
    /// Source frames consumed.
    pub position_frames: u64,
    /// Frames of silence substituted for exhausted source.
    pub underrun_frames: u64,
    /// Data callbacks that contained an underrun.
    pub underrun_events: u64,
    /// Errors reported by the stream's error callback.
    pub stream_errors: u64,
    /// Longest observed data-callback duration.
    pub max_callback_ns: u64,
    /// 99th percentile of the most recent callback durations.
    pub p99_callback_ns: u64,
}

struct CpalCounters {
    callbacks: AtomicU64,
    frames: AtomicU64,
    position: AtomicU64,
    underrun_frames: AtomicU64,
    underrun_events: AtomicU64,
    stream_errors: AtomicU64,
    max_callback_ns: AtomicU64,
    recent_callback_ns: [AtomicU64; RECENT_CALLBACKS],
}

impl CpalCounters {
    fn new() -> Self {
        Self {
            callbacks: AtomicU64::new(0),
            frames: AtomicU64::new(0),
            position: AtomicU64::new(0),
            underrun_frames: AtomicU64::new(0),
            underrun_events: AtomicU64::new(0),
            stream_errors: AtomicU64::new(0),
            max_callback_ns: AtomicU64::new(0),
            recent_callback_ns: std::array::from_fn(|_| AtomicU64::new(0)),
        }
    }

    fn record(&self, callback_ns: u64, report: RenderReport) {
        let index = self.callbacks.fetch_add(1, Ordering::Relaxed) as usize % RECENT_CALLBACKS;
        self.frames
            .fetch_add(report.frames as u64, Ordering::Relaxed);
        self.position.store(report.position, Ordering::Relaxed);
        if report.underrun_frames > 0 {
            self.underrun_events.fetch_add(1, Ordering::Relaxed);
            self.underrun_frames
                .fetch_add(report.underrun_frames as u64, Ordering::Relaxed);
        }
        self.max_callback_ns
            .fetch_max(callback_ns, Ordering::Relaxed);
        self.recent_callback_ns[index].store(callback_ns, Ordering::Relaxed);
    }

    fn snapshot(&self) -> CpalStats {
        let callbacks = self.callbacks.load(Ordering::Relaxed);
        let count = callbacks.min(RECENT_CALLBACKS as u64) as usize;
        let mut recent = [0u64; RECENT_CALLBACKS];
        for (index, slot) in recent.iter_mut().take(count).enumerate() {
            *slot = self.recent_callback_ns[index].load(Ordering::Relaxed);
        }
        recent[..count].sort_unstable();
        let p99 = if count == 0 {
            0
        } else {
            recent[(count * 99 / 100).min(count - 1)]
        };
        CpalStats {
            callbacks,
            frames: self.frames.load(Ordering::Relaxed),
            position_frames: self.position.load(Ordering::Relaxed),
            underrun_frames: self.underrun_frames.load(Ordering::Relaxed),
            underrun_events: self.underrun_events.load(Ordering::Relaxed),
            stream_errors: self.stream_errors.load(Ordering::Relaxed),
            max_callback_ns: self.max_callback_ns.load(Ordering::Relaxed),
            p99_callback_ns: p99,
        }
    }
}

/// An open CPAL output stream playing one decoded asset.
pub struct CpalOutput {
    _stream: cpal::Stream,
    counters: Arc<CpalCounters>,
    playing: Arc<AtomicBool>,
    restart: Arc<AtomicBool>,
    gain_bits: Arc<AtomicU32>,
    source_format: AudioFormat,
    device_format: AudioFormat,
    sample_format: SampleFormat,
}

impl CpalOutput {
    /// Open the default output device and start its callback in silence. Call
    /// [`play`](Self::play) to start the source.
    pub fn open_default(source: Arc<DecodedAudio>, gain: f32) -> Result<Self, AudioError> {
        let source_format = source.format();
        source_format.validate()?;
        let host = cpal::default_host();
        let device = host
            .default_output_device()
            .ok_or_else(|| AudioError::Unsupported("no default audio output device".to_owned()))?;
        let supported = device.default_output_config().map_err(cpal_error)?;
        let device_rate = supported.sample_rate();
        let device_channels = supported.channels();
        if device_rate != source_format.sample_rate {
            return Err(AudioError::Unsupported(format!(
                "device rate {device_rate} Hz does not match source rate {} Hz; resampling is not implemented",
                source_format.sample_rate
            )));
        }
        let device_format = AudioFormat::new(device_rate, device_channels);
        let renderer = DeviceRenderer::new(source, device_channels as usize)?;
        let sample_format = supported.sample_format();

        let counters = Arc::new(CpalCounters::new());
        let playing = Arc::new(AtomicBool::new(false));
        let restart = Arc::new(AtomicBool::new(false));
        let gain_bits = Arc::new(AtomicU32::new(sanitize_gain(gain).to_bits()));
        let config = supported.config();

        let stream = match sample_format {
            SampleFormat::I8 => build_stream::<i8>(
                &device,
                config,
                renderer,
                counters.clone(),
                playing.clone(),
                restart.clone(),
                gain_bits.clone(),
            )?,
            SampleFormat::I16 => build_stream::<i16>(
                &device,
                config,
                renderer,
                counters.clone(),
                playing.clone(),
                restart.clone(),
                gain_bits.clone(),
            )?,
            SampleFormat::I24 => build_stream::<cpal::I24>(
                &device,
                config,
                renderer,
                counters.clone(),
                playing.clone(),
                restart.clone(),
                gain_bits.clone(),
            )?,
            SampleFormat::I32 => build_stream::<i32>(
                &device,
                config,
                renderer,
                counters.clone(),
                playing.clone(),
                restart.clone(),
                gain_bits.clone(),
            )?,
            SampleFormat::I64 => build_stream::<i64>(
                &device,
                config,
                renderer,
                counters.clone(),
                playing.clone(),
                restart.clone(),
                gain_bits.clone(),
            )?,
            SampleFormat::U8 => build_stream::<u8>(
                &device,
                config,
                renderer,
                counters.clone(),
                playing.clone(),
                restart.clone(),
                gain_bits.clone(),
            )?,
            SampleFormat::U16 => build_stream::<u16>(
                &device,
                config,
                renderer,
                counters.clone(),
                playing.clone(),
                restart.clone(),
                gain_bits.clone(),
            )?,
            SampleFormat::U32 => build_stream::<u32>(
                &device,
                config,
                renderer,
                counters.clone(),
                playing.clone(),
                restart.clone(),
                gain_bits.clone(),
            )?,
            SampleFormat::U64 => build_stream::<u64>(
                &device,
                config,
                renderer,
                counters.clone(),
                playing.clone(),
                restart.clone(),
                gain_bits.clone(),
            )?,
            SampleFormat::F32 => build_stream::<f32>(
                &device,
                config,
                renderer,
                counters.clone(),
                playing.clone(),
                restart.clone(),
                gain_bits.clone(),
            )?,
            SampleFormat::F64 => build_stream::<f64>(
                &device,
                config,
                renderer,
                counters.clone(),
                playing.clone(),
                restart.clone(),
                gain_bits.clone(),
            )?,
            other => {
                return Err(AudioError::Unsupported(format!(
                    "unsupported output sample format {other}"
                )));
            }
        };

        Ok(Self {
            _stream: stream,
            counters,
            playing,
            restart,
            gain_bits,
            source_format,
            device_format,
            sample_format,
        })
    }

    /// Start or resume feeding source samples from the current position. The
    /// device stream itself starts in silence when
    /// [`open_default`](Self::open_default) returns.
    pub fn play(&self) {
        self.playing.store(true, Ordering::Release);
    }

    /// Play from the start of the source, discarding any retained position.
    /// This is the one-shot trigger path.
    pub fn restart(&self) {
        self.restart.store(true, Ordering::Release);
        self.playing.store(true, Ordering::Release);
    }

    /// Stop feeding source samples and leave the device callback running in
    /// silence. The source position is retained.
    pub fn stop(&self) {
        self.playing.store(false, Ordering::Release);
    }

    pub fn is_playing(&self) -> bool {
        self.playing.load(Ordering::Acquire)
    }

    pub fn set_gain(&self, gain: f32) {
        self.gain_bits
            .store(sanitize_gain(gain).to_bits(), Ordering::Release);
    }

    pub fn gain(&self) -> f32 {
        f32::from_bits(self.gain_bits.load(Ordering::Acquire))
    }

    pub fn source_format(&self) -> AudioFormat {
        self.source_format
    }

    pub fn device_format(&self) -> AudioFormat {
        self.device_format
    }

    pub fn sample_format(&self) -> SampleFormat {
        self.sample_format
    }

    pub fn stats(&self) -> CpalStats {
        self.counters.snapshot()
    }
}

fn build_stream<T>(
    device: &cpal::Device,
    config: StreamConfig,
    mut renderer: DeviceRenderer,
    counters: Arc<CpalCounters>,
    playing: Arc<AtomicBool>,
    restart: Arc<AtomicBool>,
    gain_bits: Arc<AtomicU32>,
) -> Result<cpal::Stream, AudioError>
where
    T: SizedSample + FromSample<f32>,
{
    let error_counters = counters.clone();
    let stream = device
        .build_output_stream(
            config,
            move |data: &mut [T], _info: &cpal::OutputCallbackInfo| {
                let started = Instant::now();
                if restart.swap(false, Ordering::AcqRel) {
                    renderer.seek(0);
                }
                let is_playing = playing.load(Ordering::Relaxed);
                let gain = f32::from_bits(gain_bits.load(Ordering::Relaxed));
                let report =
                    renderer.render_into(data, is_playing, gain, |sample| T::from_sample(sample));
                let callback_ns = started.elapsed().as_nanos().min(u64::MAX as u128) as u64;
                counters.record(callback_ns, report);
                if report.finished {
                    playing.store(false, Ordering::Relaxed);
                }
            },
            move |_error| {
                error_counters.stream_errors.fetch_add(1, Ordering::Relaxed);
            },
            None,
        )
        .map_err(cpal_error)?;
    stream.play().map_err(cpal_error)?;
    Ok(stream)
}

fn sanitize_gain(gain: f32) -> f32 {
    if gain.is_finite() {
        gain.clamp(0.0, MAX_GAIN)
    } else {
        0.0
    }
}

fn cpal_error(error: impl std::fmt::Display) -> AudioError {
    AudioError::Io(format!("cpal: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(frames: usize, underrun: usize, position: u64) -> RenderReport {
        RenderReport {
            frames,
            underrun_frames: underrun,
            position,
            finished: false,
        }
    }

    #[test]
    fn counters_aggregate_atomically_without_a_device() {
        let counters = CpalCounters::new();
        counters.record(100, report(4, 0, 4));
        counters.record(300, report(4, 2, 6));

        let stats = counters.snapshot();
        assert_eq!(stats.callbacks, 2);
        assert_eq!(stats.frames, 8);
        assert_eq!(stats.position_frames, 6);
        assert_eq!(stats.underrun_frames, 2);
        assert_eq!(stats.underrun_events, 1);
        assert_eq!(stats.stream_errors, 0);
        assert_eq!(stats.max_callback_ns, 300);
        assert!(stats.p99_callback_ns >= 100);
    }
}
