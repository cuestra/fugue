//! Minimal 16-bit PCM WAV writer used for inspection fixtures.

use std::path::Path;

use super::{AudioBuffer, AudioError};

pub fn encode_wav(audio: &AudioBuffer) -> Result<Vec<u8>, AudioError> {
    let format = audio.format();
    format.validate()?;
    let channels = audio.channels();
    let frames = audio.frames();
    let data_len = frames
        .checked_mul(channels)
        .and_then(|samples| samples.checked_mul(2))
        .ok_or_else(|| AudioError::Encode("WAV data is too large".to_owned()))?;
    let data_len = u32::try_from(data_len)
        .map_err(|_| AudioError::Encode("WAV data exceeds u32".to_owned()))?;
    let block_align = u16::try_from(channels.saturating_mul(2))
        .map_err(|_| AudioError::Encode("too many channels for WAV".to_owned()))?;
    let byte_rate = format
        .sample_rate
        .checked_mul(u32::from(block_align))
        .ok_or_else(|| AudioError::Encode("WAV byte rate overflows u32".to_owned()))?;
    let riff_len = 36u32
        .checked_add(data_len)
        .ok_or_else(|| AudioError::Encode("WAV RIFF size overflows u32".to_owned()))?;

    let mut output = Vec::with_capacity(44 + data_len as usize);
    output.extend_from_slice(b"RIFF");
    output.extend_from_slice(&riff_len.to_le_bytes());
    output.extend_from_slice(b"WAVE");
    output.extend_from_slice(b"fmt ");
    output.extend_from_slice(&16u32.to_le_bytes());
    output.extend_from_slice(&1u16.to_le_bytes());
    output.extend_from_slice(&(channels as u16).to_le_bytes());
    output.extend_from_slice(&format.sample_rate.to_le_bytes());
    output.extend_from_slice(&byte_rate.to_le_bytes());
    output.extend_from_slice(&block_align.to_le_bytes());
    output.extend_from_slice(&16u16.to_le_bytes());
    output.extend_from_slice(b"data");
    output.extend_from_slice(&data_len.to_le_bytes());

    for frame in 0..frames {
        for channel in 0..channels {
            let sample = audio.channel(channel).expect("channel is present")[frame];
            output.extend_from_slice(&to_i16(sample).to_le_bytes());
        }
    }
    Ok(output)
}

pub fn write_wav(path: impl AsRef<Path>, audio: &AudioBuffer) -> Result<(), AudioError> {
    let bytes = encode_wav(audio)?;
    std::fs::write(path, bytes).map_err(|error| AudioError::Io(error.to_string()))
}

fn to_i16(sample: f32) -> i16 {
    if !sample.is_finite() {
        return 0;
    }
    (sample.clamp(-1.0, 1.0) * 32767.0).round() as i16
}
