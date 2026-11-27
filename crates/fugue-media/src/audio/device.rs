//! Callback-safe renderer shared by device backends.
//!
//! The renderer owns an immutable decoded asset and writes interleaved samples
//! into a caller-provided buffer. It does not allocate, lock or touch the asset
//! store. Device backends add sample-format conversion, timing and atomics
//! around this core.

use std::sync::Arc;

use super::{AudioError, AudioFormat, DecodedAudio, MAX_GAIN};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RenderReport {
    pub frames: usize,
    pub underrun_frames: usize,
    pub position: u64,
    pub finished: bool,
}

/// A fixed output-channel renderer over one decoded source.
///
/// A source with fewer channels than the device fills the extra device
/// channels with silence. A device with fewer channels than the source is
/// refused; there is no downmix in this milestone.
#[derive(Debug)]
pub struct DeviceRenderer {
    source: Arc<DecodedAudio>,
    output_channels: usize,
    position: usize,
}

impl DeviceRenderer {
    pub fn new(source: Arc<DecodedAudio>, output_channels: usize) -> Result<Self, AudioError> {
        let format = source.format();
        format.validate()?;
        if output_channels == 0 {
            return Err(AudioError::InvalidConfig(
                "device output needs at least one channel".to_owned(),
            ));
        }
        if output_channels < source.channels() {
            return Err(AudioError::Unsupported(format!(
                "device has {output_channels} channels but the source has {}; downmix is not implemented",
                source.channels()
            )));
        }
        Ok(Self {
            source,
            output_channels,
            position: 0,
        })
    }

    pub fn source_format(&self) -> AudioFormat {
        self.source.format()
    }

    pub fn output_channels(&self) -> usize {
        self.output_channels
    }

    pub fn position_frames(&self) -> usize {
        self.position
    }

    pub fn seek(&mut self, frame: usize) {
        self.position = frame.min(self.source.frames());
    }

    /// Render into an interleaved output buffer. No allocation occurs here.
    /// `convert` performs the declared f32-to-device-format conversion.
    pub fn render_into<T: Copy>(
        &mut self,
        output: &mut [T],
        playing: bool,
        gain: f32,
        convert: impl Fn(f32) -> T,
    ) -> RenderReport {
        let frames = output.len() / self.output_channels;
        output.fill(convert(0.0));
        if frames == 0 || !playing {
            return RenderReport {
                frames,
                underrun_frames: 0,
                position: self.position as u64,
                finished: false,
            };
        }

        let gain = if gain.is_finite() {
            gain.clamp(0.0, MAX_GAIN)
        } else {
            0.0
        };
        let source_frames = self.source.frames();
        let available = source_frames.saturating_sub(self.position);
        let copy = frames.min(available);
        let source_channels = self.source.channels();
        for frame in 0..copy {
            let start = frame * self.output_channels;
            for channel in 0..source_channels {
                let sample = self.source.channel(channel).expect("channel is present")
                    [self.position + frame];
                output[start + channel] = convert(sample * gain);
            }
        }
        self.position += copy;

        RenderReport {
            frames,
            underrun_frames: frames - copy,
            position: self.position as u64,
            finished: self.position >= source_frames,
        }
    }
}
