//! Source, gain, mixer and RMS window.

use crate::sdk::{AudioContext, AudioProcessor, AudioView, AudioViewMut};

use super::{AudioBuffer, AudioError, AudioFormat, DecodedAudio};

pub const MAX_GAIN: f32 = 8.0;

/// A decoded asset with a sample position and play/stop intent. `next_block`
/// allocates because it belongs to the offline path; a device callback will
/// use preallocated buffers instead.
pub struct DecodedSource<'a> {
    audio: &'a DecodedAudio,
    position: usize,
    playing: bool,
}

impl<'a> DecodedSource<'a> {
    pub fn new(audio: &'a DecodedAudio) -> Self {
        Self {
            audio,
            position: 0,
            playing: true,
        }
    }

    pub fn play(&mut self) {
        self.playing = true;
    }

    pub fn stop(&mut self) {
        self.playing = false;
    }

    pub fn is_playing(&self) -> bool {
        self.playing
    }

    pub fn position_frames(&self) -> usize {
        self.position
    }

    pub fn remaining_frames(&self) -> usize {
        self.audio.frames().saturating_sub(self.position)
    }

    pub fn seek(&mut self, frame: usize) {
        self.position = frame.min(self.audio.frames());
    }

    pub fn format(&self) -> AudioFormat {
        self.audio.format()
    }

    /// Return exactly `frames` frames. A stopped source or the end of the asset
    /// is silence.
    pub fn next_block(&mut self, frames: usize) -> AudioBuffer {
        let mut block = AudioBuffer::silent(self.format(), frames);
        if !self.playing {
            return block;
        }
        let copy = frames.min(self.remaining_frames());
        if copy == 0 {
            return block;
        }
        for channel in 0..block.channels() {
            let source = self.audio.channel(channel).unwrap_or(&[]);
            let target = block
                .channel_mut(channel)
                .expect("channel count is consistent");
            target[..copy].copy_from_slice(&source[self.position..self.position + copy]);
        }
        self.position += copy;
        block
    }
}

/// Linear gain with an optional one-block ramp when the gain changes.
#[derive(Clone, Debug)]
pub struct Gain {
    current: f32,
    target: f32,
}

impl Gain {
    pub fn new(gain: f32) -> Self {
        let gain = sanitize_gain(gain);
        Self {
            current: gain,
            target: gain,
        }
    }

    pub fn gain(&self) -> f32 {
        self.target
    }

    pub fn set_gain(&mut self, gain: f32) {
        self.target = sanitize_gain(gain);
    }

    /// Apply `current -> target` across this block, leaving the processor at
    /// `target`. A block of one frame jumps directly to the target.
    pub fn apply(&mut self, block: &mut AudioBuffer) {
        let frames = block.frames();
        if frames == 0 {
            return;
        }
        let start = self.current;
        let end = self.target;
        if start == end {
            for channel in 0..block.channels() {
                let samples = block.channel_mut(channel).expect("channel is present");
                for sample in samples {
                    *sample *= end;
                }
            }
            return;
        }
        for channel in 0..block.channels() {
            let samples = block.channel_mut(channel).expect("channel is present");
            for (frame, sample) in samples.iter_mut().enumerate() {
                *sample *= gain_at(start, end, frame, frames);
            }
        }
        self.current = end;
    }
}

impl AudioProcessor for Gain {
    fn process(&mut self, ctx: &AudioContext, input: AudioView<'_>, mut output: AudioViewMut<'_>) {
        let frames = ctx.frames.min(output.frames());
        if frames == 0 {
            return;
        }
        let start = self.current;
        let end = self.target;
        for channel in 0..output.channels() {
            let Some(target) = output.channel_mut(channel) else {
                continue;
            };
            let source = input.channel(channel);
            for (frame, sample) in target.iter_mut().take(frames).enumerate() {
                let value = source
                    .and_then(|source| source.get(frame))
                    .copied()
                    .unwrap_or(0.0);
                *sample = value * gain_at(start, end, frame, frames);
            }
        }
        self.current = end;
    }
}

fn gain_at(start: f32, end: f32, frame: usize, frames: usize) -> f32 {
    if frame + 1 == frames {
        end
    } else {
        start + (end - start) * (frame + 1) as f32 / frames as f32
    }
}

fn sanitize_gain(gain: f32) -> f32 {
    if gain.is_finite() {
        gain.clamp(0.0, MAX_GAIN)
    } else {
        0.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MixPolicy {
    Average,
    SumClamped { ceiling: f32 },
}

/// Fixed-input mixer. The output is always bounded by the declared policy.
#[derive(Clone, Debug)]
pub struct Mixer {
    inputs: usize,
    policy: MixPolicy,
}

impl Mixer {
    pub fn new(inputs: usize, policy: MixPolicy) -> Self {
        Self { inputs, policy }
    }

    pub fn inputs(&self) -> usize {
        self.inputs
    }

    pub fn policy(&self) -> MixPolicy {
        self.policy
    }

    pub fn mix(&self, blocks: &[&AudioBuffer]) -> Result<AudioBuffer, AudioError> {
        if self.inputs == 0 {
            return Err(AudioError::InvalidConfig(
                "mixer needs at least one input".to_owned(),
            ));
        }
        if blocks.len() != self.inputs {
            return Err(AudioError::InvalidConfig(format!(
                "mixer has {} inputs but received {}",
                self.inputs,
                blocks.len()
            )));
        }
        let format = blocks[0].format();
        let frames = blocks[0].frames();
        for block in blocks {
            format.compare(block.format())?;
            if block.frames() != frames {
                return Err(AudioError::FormatMismatch(format!(
                    "mixer inputs have differing frame counts: {frames} and {}",
                    block.frames()
                )));
            }
        }

        let mut output = AudioBuffer::silent(format, frames);
        let ceiling = match self.policy {
            MixPolicy::Average => f64::INFINITY,
            MixPolicy::SumClamped { ceiling } => {
                if ceiling.is_finite() {
                    ceiling.max(0.0) as f64
                } else {
                    0.0
                }
            }
        };
        for channel in 0..output.channels() {
            let target = output.channel_mut(channel).expect("channel is present");
            for (frame, output_sample) in target.iter_mut().enumerate() {
                let mut sum = 0.0f64;
                for block in blocks {
                    sum += block.channel(channel).expect("formats match")[frame] as f64;
                }
                let value = match self.policy {
                    MixPolicy::Average => sum / self.inputs as f64,
                    MixPolicy::SumClamped { .. } => sum.clamp(-ceiling, ceiling),
                };
                *output_sample = value as f32;
            }
        }
        Ok(output)
    }
}

/// One completed RMS window. `latency_frames` is the window length: the value
/// describes the window ending at `end_frame`, not the current frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RmsReading {
    pub rms: f64,
    pub peak: f32,
    pub window_frames: usize,
    pub latency_frames: usize,
    pub end_frame: u64,
}

/// Accumulates a window across all channels and emits one reading per completed
/// window. The value is clamped to `[0, 1]`; `peak` is the raw peak for
/// diagnostics.
pub struct RmsMeter {
    format: Option<AudioFormat>,
    window_frames: usize,
    sum_squares: f64,
    frames: usize,
    peak: f32,
    end_frame: u64,
}

impl RmsMeter {
    pub fn new(window_frames: usize) -> Result<Self, AudioError> {
        if window_frames == 0 {
            return Err(AudioError::InvalidConfig(
                "RMS window must be positive".to_owned(),
            ));
        }
        Ok(Self {
            format: None,
            window_frames,
            sum_squares: 0.0,
            frames: 0,
            peak: 0.0,
            end_frame: 0,
        })
    }

    pub fn window_frames(&self) -> usize {
        self.window_frames
    }

    pub fn push_block(&mut self, block: &AudioBuffer) -> Result<Vec<RmsReading>, AudioError> {
        if block.frames() == 0 {
            return Ok(Vec::new());
        }
        match self.format {
            Some(format) => format.compare(block.format())?,
            None => self.format = Some(block.format()),
        }

        let channels = block.channels();
        let mut readings = Vec::new();
        let mut offset = 0;
        while offset < block.frames() {
            let take = (self.window_frames - self.frames).min(block.frames() - offset);
            for frame in offset..offset + take {
                for channel in 0..channels {
                    let sample = block.channel(channel).expect("channel is present")[frame] as f64;
                    self.sum_squares += sample * sample;
                    self.peak = self.peak.max(sample.abs() as f32);
                }
            }
            self.frames += take;
            offset += take;

            if self.frames == self.window_frames {
                let samples = self.window_frames.saturating_mul(channels);
                let rms = if samples == 0 {
                    0.0
                } else {
                    (self.sum_squares / samples as f64).sqrt().clamp(0.0, 1.0)
                };
                self.end_frame = self.end_frame.saturating_add(self.window_frames as u64);
                readings.push(RmsReading {
                    rms,
                    peak: self.peak,
                    window_frames: self.window_frames,
                    latency_frames: self.window_frames,
                    end_frame: self.end_frame,
                });
                self.sum_squares = 0.0;
                self.frames = 0;
                self.peak = 0.0;
            }
        }
        Ok(readings)
    }
}
