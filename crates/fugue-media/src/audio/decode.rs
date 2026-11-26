//! Symphonia probing and whole-asset decoding.
//!
//! The decoder is deliberately bounded: encoded bytes, channel count, frame
//! count and decoded memory are all checked before or while copying samples.
//! Packet decode errors are fatal for an asset because a partially recovered
//! asset is not something a player should arm.

use std::fs::File;
use std::io::{self, Cursor, Read, Seek, SeekFrom};
use std::path::Path;

use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{CODEC_TYPE_NULL, DecoderOptions};
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::{MediaSource, MediaSourceStream};
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;

use crate::asset::{AssetId, AssetStore};

use super::{AudioBuffer, AudioError, AudioFormat, DecodedAudio};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DecodeLimits {
    pub max_bytes: u64,
    pub max_frames: u64,
    pub max_channels: u16,
    pub max_decoded_bytes: u64,
}

impl Default for DecodeLimits {
    fn default() -> Self {
        Self {
            max_bytes: 64 * 1024 * 1024,
            max_frames: 48_000 * 60 * 10,
            max_channels: 8,
            max_decoded_bytes: 256 * 1024 * 1024,
        }
    }
}

/// Decode a store object after verifying it.
pub fn decode_asset(
    store: &mut AssetStore,
    id: &AssetId,
    limits: &DecodeLimits,
) -> Result<DecodedAudio, AudioError> {
    let asset = store.get(id)?;
    decode_file(&asset.path, limits)
}

pub fn decode_file(
    path: impl AsRef<Path>,
    limits: &DecodeLimits,
) -> Result<DecodedAudio, AudioError> {
    let path = path.as_ref();
    let bytes = std::fs::metadata(path)?.len();
    check_bytes(bytes, limits)?;
    let file = File::open(path)?;
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .map(|extension| extension.to_ascii_lowercase());
    decode_source(Box::new(file), extension.as_deref(), limits)
}

/// Decode an in-memory container. Symphonia probes the magic bytes; unlike
/// [`decode_file`] there is no extension hint.
pub fn decode_bytes(bytes: &[u8], limits: &DecodeLimits) -> Result<DecodedAudio, AudioError> {
    check_bytes(bytes.len() as u64, limits)?;
    let source = BytesSource {
        cursor: Cursor::new(bytes.to_vec()),
    };
    decode_source(Box::new(source), None, limits)
}

fn check_bytes(bytes: u64, limits: &DecodeLimits) -> Result<(), AudioError> {
    if bytes > limits.max_bytes {
        return Err(AudioError::LimitExceeded {
            resource: "encoded bytes",
            limit: limits.max_bytes,
            actual: bytes,
        });
    }
    Ok(())
}

fn check_frames(frames: u64, limits: &DecodeLimits) -> Result<(), AudioError> {
    if frames > limits.max_frames {
        return Err(AudioError::LimitExceeded {
            resource: "decoded frames",
            limit: limits.max_frames,
            actual: frames,
        });
    }
    Ok(())
}

fn check_channels(channels: usize, limits: &DecodeLimits) -> Result<(), AudioError> {
    if channels > limits.max_channels as usize {
        return Err(AudioError::LimitExceeded {
            resource: "channels",
            limit: limits.max_channels as u64,
            actual: channels as u64,
        });
    }
    Ok(())
}

fn check_decoded_bytes(
    frames: u64,
    channels: usize,
    limits: &DecodeLimits,
) -> Result<(), AudioError> {
    let bytes = frames
        .saturating_mul(channels as u64)
        .saturating_mul(std::mem::size_of::<f32>() as u64);
    if bytes > limits.max_decoded_bytes {
        return Err(AudioError::LimitExceeded {
            resource: "decoded bytes",
            limit: limits.max_decoded_bytes,
            actual: bytes,
        });
    }
    Ok(())
}

fn decode_source(
    source: Box<dyn MediaSource>,
    extension: Option<&str>,
    limits: &DecodeLimits,
) -> Result<DecodedAudio, AudioError> {
    let stream = MediaSourceStream::new(source, Default::default());
    let mut hint = Hint::new();
    if let Some(extension) = extension {
        hint.with_extension(extension);
    }

    let probed = symphonia::default::get_probe()
        .format(
            &hint,
            stream,
            &FormatOptions::default(),
            &MetadataOptions::default(),
        )
        .map_err(map_error)?;
    let mut format = probed.format;

    let (track_id, codec, declared_rate, declared_channels, declared_frames, mut decoder) = {
        let track = format
            .tracks()
            .iter()
            .find(|track| {
                track.codec_params.codec != CODEC_TYPE_NULL
                    && track.codec_params.sample_rate.is_some()
                    && track.codec_params.channels.is_some()
            })
            .or_else(|| {
                format
                    .tracks()
                    .iter()
                    .find(|track| track.codec_params.codec != CODEC_TYPE_NULL)
            })
            .ok_or_else(|| AudioError::Unsupported("no decodable audio track".to_owned()))?;
        let codec = symphonia::default::get_codecs()
            .get_codec(track.codec_params.codec)
            .map_or_else(
                || format!("codec-{:?}", track.codec_params.codec),
                |descriptor| descriptor.short_name.to_owned(),
            );
        let decoder = symphonia::default::get_codecs()
            .make(&track.codec_params, &DecoderOptions::default())
            .map_err(map_error)?;
        (
            track.id,
            codec,
            track.codec_params.sample_rate,
            track.codec_params.channels.map(|channels| channels.count()),
            track.codec_params.n_frames,
            decoder,
        )
    };

    if let Some(frames) = declared_frames {
        check_frames(frames, limits)?;
    }
    if let Some(channels) = declared_channels {
        check_channels(channels, limits)?;
    }

    let mut decoded_format: Option<AudioFormat> = None;
    let mut channels: Vec<Vec<f32>> = Vec::new();
    let mut total_frames: u64 = 0;

    loop {
        let packet = match format.next_packet() {
            Ok(packet) => packet,
            Err(SymphoniaError::IoError(error)) if error.kind() == io::ErrorKind::UnexpectedEof => {
                break;
            }
            Err(SymphoniaError::ResetRequired) => {
                return Err(AudioError::Unsupported(
                    "chained stream requires a decoder reset".to_owned(),
                ));
            }
            Err(error) => return Err(map_error(error)),
        };

        if packet.track_id() != track_id {
            continue;
        }

        let decoded = decoder.decode(&packet).map_err(map_error)?;
        let spec = *decoded.spec();
        let rate = spec.rate;
        let channel_count = spec.channels.count();
        if rate == 0 {
            return Err(AudioError::Malformed(
                "decoder reported a zero sample rate".to_owned(),
            ));
        }
        if channel_count == 0 {
            return Err(AudioError::Malformed(
                "decoder reported zero channels".to_owned(),
            ));
        }
        if let Some(declared) = declared_rate {
            if declared != rate {
                return Err(AudioError::FormatMismatch(format!(
                    "track declares {declared} Hz, decoder reports {rate} Hz"
                )));
            }
        }
        if let Some(declared) = declared_channels {
            if declared != channel_count {
                return Err(AudioError::FormatMismatch(format!(
                    "track declares {declared} channels, decoder reports {channel_count}"
                )));
            }
        }
        check_channels(channel_count, limits)?;
        let Ok(channel_count_u16) = u16::try_from(channel_count) else {
            return Err(AudioError::LimitExceeded {
                resource: "channels",
                limit: u16::MAX as u64,
                actual: channel_count as u64,
            });
        };
        let format = AudioFormat::new(rate, channel_count_u16);
        match decoded_format {
            Some(existing) => existing.compare(format)?,
            None => {
                format.validate()?;
                decoded_format = Some(format);
                channels = vec![Vec::new(); channel_count];
            }
        }

        let frames = decoded.frames();
        if frames == 0 {
            continue;
        }
        let next_total = total_frames.saturating_add(frames as u64);
        check_frames(next_total, limits)?;
        check_decoded_bytes(next_total, channel_count, limits)?;

        let mut sample_buffer = SampleBuffer::<f32>::new(frames as u64, spec);
        sample_buffer.copy_interleaved_ref(decoded);
        let samples = sample_buffer.samples();
        let expected = frames.saturating_mul(channel_count);
        if samples.len() < expected {
            return Err(AudioError::Malformed(format!(
                "decoded {} samples for {frames} frames and {channel_count} channels",
                samples.len()
            )));
        }

        for (channel_index, channel) in channels.iter_mut().enumerate() {
            channel.reserve(frames);
            for frame in 0..frames {
                channel.push(samples[frame * channel_count + channel_index]);
            }
        }
        total_frames = next_total;
    }

    let Some(format) = decoded_format else {
        return Err(AudioError::Malformed(
            "stream contained no decodable audio frames".to_owned(),
        ));
    };
    if total_frames == 0 {
        return Err(AudioError::Malformed(
            "stream contained no audio frames".to_owned(),
        ));
    }
    let buffer = AudioBuffer::from_planar(format, channels)?;
    Ok(DecodedAudio::new(buffer, codec))
}

fn map_error(error: SymphoniaError) -> AudioError {
    match error {
        SymphoniaError::IoError(error) => AudioError::Io(error.to_string()),
        SymphoniaError::DecodeError(message) => AudioError::Malformed(message.to_owned()),
        SymphoniaError::SeekError(kind) => AudioError::Io(format!("seek error: {kind:?}")),
        SymphoniaError::Unsupported(message) => AudioError::Unsupported(message.to_owned()),
        SymphoniaError::LimitError(message) => {
            AudioError::Malformed(format!("decoder limit: {message}"))
        }
        SymphoniaError::ResetRequired => {
            AudioError::Unsupported("stream reset required".to_owned())
        }
    }
}

struct BytesSource {
    cursor: Cursor<Vec<u8>>,
}

impl Read for BytesSource {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.cursor.read(buffer)
    }
}

impl Seek for BytesSource {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        self.cursor.seek(position)
    }
}

impl MediaSource for BytesSource {
    fn is_seekable(&self) -> bool {
        true
    }

    fn byte_len(&self) -> Option<u64> {
        Some(self.cursor.get_ref().len() as u64)
    }
}
