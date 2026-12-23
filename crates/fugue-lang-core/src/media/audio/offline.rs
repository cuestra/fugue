//! Deterministic offline renderer: source -> gain -> output + RMS readings.

use super::{
    AudioBuffer, AudioError, AudioFormat, DecodedAudio, DecodedSource, Gain, RmsMeter, RmsReading,
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OfflineRenderConfig {
    pub block_frames: usize,
    pub gain: f32,
    /// `None` renders the whole source; `Some` renders exactly this many frames,
    /// padding with silence if the source is shorter.
    pub duration_frames: Option<usize>,
    /// RMS control window. `Default` uses 960 frames (20 ms at 48 kHz);
    /// [`OfflineRenderConfig::for_format`] derives it from the source rate.
    pub rms_window_frames: usize,
}

impl Default for OfflineRenderConfig {
    fn default() -> Self {
        Self {
            block_frames: 128,
            gain: 1.0,
            duration_frames: None,
            rms_window_frames: 960,
        }
    }
}

impl OfflineRenderConfig {
    pub fn for_format(format: AudioFormat) -> Self {
        Self {
            rms_window_frames: format.frames_for_ns(20_000_000) as usize,
            ..Self::default()
        }
    }

    pub fn validate(&self) -> Result<(), AudioError> {
        if self.block_frames == 0 {
            return Err(AudioError::InvalidConfig(
                "offline block size must be positive".to_owned(),
            ));
        }
        if self.rms_window_frames == 0 {
            return Err(AudioError::InvalidConfig(
                "RMS window must be positive".to_owned(),
            ));
        }
        if !self.gain.is_finite() {
            return Err(AudioError::InvalidConfig("gain must be finite".to_owned()));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct BlockStats {
    pub frame_offset: usize,
    pub frames: usize,
    pub rms: f64,
    pub peak: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct OfflineRender {
    pub audio: AudioBuffer,
    pub blocks: Vec<BlockStats>,
    pub rms: Vec<RmsReading>,
    pub peak: f32,
    pub overall_rms: f64,
}

pub fn render_offline(
    decoded: &DecodedAudio,
    config: &OfflineRenderConfig,
) -> Result<OfflineRender, AudioError> {
    config.validate()?;
    let format = decoded.format();
    let total_frames = config.duration_frames.unwrap_or_else(|| decoded.frames());
    let mut output = AudioBuffer::silent(format, total_frames);
    if total_frames == 0 {
        return Ok(OfflineRender {
            audio: output,
            blocks: Vec::new(),
            rms: Vec::new(),
            peak: 0.0,
            overall_rms: 0.0,
        });
    }

    let mut source = DecodedSource::new(decoded);
    let mut gain = Gain::new(config.gain);
    let mut meter = RmsMeter::new(config.rms_window_frames)?;
    let mut blocks = Vec::new();
    let mut rms = Vec::new();
    let mut offset = 0;
    while offset < total_frames {
        let frames = (total_frames - offset).min(config.block_frames);
        let mut block = source.next_block(frames);
        gain.apply(&mut block);
        output.copy_block_at(offset, &block)?;
        blocks.push(BlockStats {
            frame_offset: offset,
            frames,
            rms: block.rms(),
            peak: block.peak(),
        });
        rms.extend(meter.push_block(&block)?);
        offset += frames;
    }

    Ok(OfflineRender {
        peak: output.peak(),
        overall_rms: output.rms(),
        audio: output,
        blocks,
        rms,
    })
}
