//! Audio-processor contracts (DESIGN.md §6, §12).
//!
//! Audio runs outside the control executor and outside the logical tag
//! machinery: a device callback or an offline renderer drives fixed blocks of
//! planar `f32` samples. These types are deliberately allocation-free views so a
//! real-time callback can call a processor without allocating, locking or
//! fetching an asset.
//!
//! The first milestone-4 pipeline is code-built. `AudioProcessor` is the stable
//! seam a later IR lowering can target.

use std::fmt;

/// The format a processor is prepared for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AudioConfig {
    pub sample_rate: u32,
    pub channels: u16,
    pub block_frames: usize,
}

impl AudioConfig {
    pub fn new(sample_rate: u32, channels: u16, block_frames: usize) -> Self {
        Self {
            sample_rate,
            channels,
            block_frames,
        }
    }

    pub fn validate(&self) -> Result<(), AudioPrepareError> {
        if self.sample_rate == 0 {
            return Err(AudioPrepareError::new("sample rate must be positive"));
        }
        if self.channels == 0 {
            return Err(AudioPrepareError::new("channel count must be positive"));
        }
        if self.block_frames == 0 {
            return Err(AudioPrepareError::new("block size must be positive"));
        }
        Ok(())
    }
}

/// Per-block timing/count information. M4 has no mapped show clock, so the
/// position is a local frame offset, not a presentation timestamp.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AudioContext {
    pub sample_rate: u32,
    pub channels: u16,
    pub frames: usize,
    /// Frame position of the first sample in this block.
    pub frame_offset: u64,
}

impl AudioContext {
    pub fn new(sample_rate: u32, channels: u16, frames: usize, frame_offset: u64) -> Self {
        Self {
            sample_rate,
            channels,
            frames,
            frame_offset,
        }
    }

    pub fn from_config(config: &AudioConfig, frames: usize, frame_offset: u64) -> Self {
        Self {
            sample_rate: config.sample_rate,
            channels: config.channels,
            frames,
            frame_offset,
        }
    }

    /// Start of this block in seconds, for diagnostics only.
    pub fn seconds(&self) -> f64 {
        self.frame_offset as f64 / self.sample_rate as f64
    }
}

/// Borrowed planar input: one slice per channel.
#[derive(Clone, Copy, Debug)]
pub struct AudioView<'a> {
    channels: &'a [&'a [f32]],
    frames: usize,
}

impl<'a> AudioView<'a> {
    /// Every channel slice must be at least `frames` long. Views are trimmed to
    /// exactly `frames` so a processor cannot accidentally read padding.
    pub fn new(channels: &'a [&'a [f32]], frames: usize) -> Self {
        assert!(
            channels.iter().all(|channel| channel.len() >= frames),
            "audio channel shorter than the declared frame count"
        );
        Self { channels, frames }
    }

    pub fn empty() -> Self {
        Self {
            channels: &[],
            frames: 0,
        }
    }

    pub fn channels(&self) -> usize {
        self.channels.len()
    }

    pub fn frames(&self) -> usize {
        self.frames
    }

    pub fn channel(&self, index: usize) -> Option<&'a [f32]> {
        self.channels
            .get(index)
            .map(|channel| &channel[..self.frames])
    }
}

/// Borrowed planar output: one mutable slice per channel.
#[derive(Debug)]
pub struct AudioViewMut<'a> {
    channels: &'a mut [&'a mut [f32]],
    frames: usize,
}

impl<'a> AudioViewMut<'a> {
    /// Every channel slice must be at least `frames` long. Views are trimmed to
    /// exactly `frames` so a processor cannot accidentally write padding.
    pub fn new(channels: &'a mut [&'a mut [f32]], frames: usize) -> Self {
        assert!(
            channels.iter().all(|channel| channel.len() >= frames),
            "audio channel shorter than the declared frame count"
        );
        Self { channels, frames }
    }

    pub fn channels(&self) -> usize {
        self.channels.len()
    }

    pub fn frames(&self) -> usize {
        self.frames
    }

    pub fn channel_mut(&mut self, index: usize) -> Option<&mut [f32]> {
        let frames = self.frames;
        self.channels.get_mut(index).map(|channel| {
            let channel: &mut [f32] = channel;
            &mut channel[..frames]
        })
    }

    /// Silence every output frame.
    pub fn clear(&mut self) {
        let frames = self.frames;
        for channel in self.channels.iter_mut() {
            let channel: &mut [f32] = channel;
            channel[..frames].fill(0.0);
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioPrepareError {
    pub message: String,
}

impl AudioPrepareError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl fmt::Display for AudioPrepareError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for AudioPrepareError {}

/// A block-oriented audio processor.
///
/// `process` has no result: a device callback cannot unwind. Validation and
/// resource acquisition belong in `prepare`; failures during processing become
/// counters or silence, not panics.
pub trait AudioProcessor: Send {
    fn prepare(&mut self, config: &AudioConfig) -> Result<(), AudioPrepareError> {
        config.validate()
    }

    fn process(&mut self, ctx: &AudioContext, input: AudioView<'_>, output: AudioViewMut<'_>);
}
