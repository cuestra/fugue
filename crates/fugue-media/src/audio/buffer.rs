//! Planar f32 audio data and the format that describes it.

use super::AudioError;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AudioFormat {
    pub sample_rate: u32,
    pub channels: u16,
}

impl AudioFormat {
    pub fn new(sample_rate: u32, channels: u16) -> Self {
        Self {
            sample_rate,
            channels,
        }
    }

    pub fn validate(&self) -> Result<(), AudioError> {
        if self.sample_rate == 0 {
            return Err(AudioError::InvalidConfig(
                "sample rate must be positive".to_owned(),
            ));
        }
        if self.channels == 0 {
            return Err(AudioError::InvalidConfig(
                "channel count must be positive".to_owned(),
            ));
        }
        Ok(())
    }

    pub fn frames_for_ns(&self, nanos: u64) -> u64 {
        if self.sample_rate == 0 {
            return 0;
        }
        let frames = nanos as u128 * self.sample_rate as u128 / 1_000_000_000;
        frames.min(u64::MAX as u128) as u64
    }

    pub fn duration_ns(&self, frames: usize) -> i64 {
        if self.sample_rate == 0 {
            return 0;
        }
        let nanos = frames as u128 * 1_000_000_000 / self.sample_rate as u128;
        nanos.min(i64::MAX as u128) as i64
    }
}

/// Decoded/rendered audio in non-interleaved `f32`.
#[derive(Clone, Debug, PartialEq)]
pub struct AudioBuffer {
    format: AudioFormat,
    channels: Vec<Vec<f32>>,
}

impl AudioBuffer {
    pub fn silent(format: AudioFormat, frames: usize) -> Self {
        let mut channels = Vec::with_capacity(format.channels as usize);
        for _ in 0..format.channels {
            channels.push(vec![0.0; frames]);
        }
        Self { format, channels }
    }

    pub fn from_planar(format: AudioFormat, channels: Vec<Vec<f32>>) -> Result<Self, AudioError> {
        format.validate()?;
        if channels.len() != format.channels as usize {
            return Err(AudioError::FormatMismatch(format!(
                "format says {} channels, buffer has {}",
                format.channels,
                channels.len()
            )));
        }
        let frames = channels.first().map_or(0, Vec::len);
        if let Some((index, channel)) = channels
            .iter()
            .enumerate()
            .find(|(_, channel)| channel.len() != frames)
        {
            return Err(AudioError::FormatMismatch(format!(
                "channel {index} has {} frames, expected {frames}",
                channel.len()
            )));
        }
        Ok(Self { format, channels })
    }

    pub fn format(&self) -> AudioFormat {
        self.format
    }

    pub fn channels(&self) -> usize {
        self.channels.len()
    }

    pub fn frames(&self) -> usize {
        self.channels.first().map_or(0, Vec::len)
    }

    pub fn is_empty(&self) -> bool {
        self.frames() == 0 || self.channels.is_empty()
    }

    pub fn duration_ns(&self) -> i64 {
        self.format.duration_ns(self.frames())
    }

    pub fn channel(&self, index: usize) -> Option<&[f32]> {
        self.channels.get(index).map(Vec::as_slice)
    }

    pub fn channel_mut(&mut self, index: usize) -> Option<&mut [f32]> {
        self.channels.get_mut(index).map(Vec::as_mut_slice)
    }

    /// Sum of squares over every frame and channel, divided by the sample
    /// count. Not clamped: callers that need a control value clamp it.
    pub fn rms(&self) -> f64 {
        let samples = self.frames().saturating_mul(self.channels());
        if samples == 0 {
            return 0.0;
        }
        let sum: f64 = self
            .channels
            .iter()
            .flat_map(|channel| channel.iter())
            .map(|sample| {
                let sample = *sample as f64;
                if sample.is_finite() {
                    sample * sample
                } else {
                    0.0
                }
            })
            .sum();
        (sum / samples as f64).sqrt()
    }

    pub fn peak(&self) -> f32 {
        self.channels
            .iter()
            .flat_map(|channel| channel.iter())
            .filter(|sample| sample.is_finite())
            .fold(0.0f32, |peak, sample| peak.max(sample.abs()))
    }

    /// Copy `block` into this buffer starting at `frame_offset`.
    pub fn copy_block_at(
        &mut self,
        frame_offset: usize,
        block: &AudioBuffer,
    ) -> Result<(), AudioError> {
        self.format.compare(block.format)?;
        if frame_offset.saturating_add(block.frames()) > self.frames() {
            return Err(AudioError::InvalidConfig(format!(
                "copy of {} frames at {frame_offset} exceeds {} frames",
                block.frames(),
                self.frames()
            )));
        }
        for (target, source) in self.channels.iter_mut().zip(&block.channels) {
            target[frame_offset..frame_offset + block.frames()].copy_from_slice(source);
        }
        Ok(())
    }
}

impl AudioFormat {
    pub(crate) fn compare(&self, other: AudioFormat) -> Result<(), AudioError> {
        if *self != other {
            return Err(AudioError::FormatMismatch(format!(
                "expected {} Hz/{} ch, got {} Hz/{} ch",
                self.sample_rate, self.channels, other.sample_rate, other.channels
            )));
        }
        Ok(())
    }
}

/// Decoded audio plus the codec name reported by the decoder.
#[derive(Clone, Debug, PartialEq)]
pub struct DecodedAudio {
    buffer: AudioBuffer,
    codec: String,
}

impl DecodedAudio {
    pub fn new(buffer: AudioBuffer, codec: impl Into<String>) -> Self {
        Self {
            buffer,
            codec: codec.into(),
        }
    }

    pub fn buffer(&self) -> &AudioBuffer {
        &self.buffer
    }

    pub fn into_buffer(self) -> AudioBuffer {
        self.buffer
    }

    pub fn codec(&self) -> &str {
        &self.codec
    }

    pub fn format(&self) -> AudioFormat {
        self.buffer.format()
    }

    pub fn channels(&self) -> usize {
        self.buffer.channels()
    }

    pub fn frames(&self) -> usize {
        self.buffer.frames()
    }

    pub fn duration_ns(&self) -> i64 {
        self.buffer.duration_ns()
    }

    pub fn channel(&self, index: usize) -> Option<&[f32]> {
        self.buffer.channel(index)
    }
}
