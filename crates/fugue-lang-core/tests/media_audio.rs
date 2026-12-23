//! Decoding, DSP and offline-render checks. Fixtures are generated in memory;
//! no test opens an audio device.

use std::f64::consts::TAU;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use fugue_lang_core::media::{
    AssetStore, AudioBuffer, AudioError, AudioFormat, DecodeLimits, DecodedAudio, DecodedSource,
    Gain, MixPolicy, Mixer, OfflineRenderConfig, RmsMeter, decode_asset, decode_bytes, decode_file,
    encode_wav, render_offline, write_wav,
};
use fugue_lang_core::sdk::{AudioConfig, AudioContext, AudioProcessor, AudioView, AudioViewMut};

static NEXT: AtomicU64 = AtomicU64::new(0);

struct Scratch {
    path: PathBuf,
}

impl Scratch {
    fn new(name: &str) -> Self {
        let counter = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "fugue-audio-{}-{name}-{counter}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn sine(format: AudioFormat, frames: usize, frequency: f64, amplitude: f32) -> AudioBuffer {
    let mut audio = AudioBuffer::silent(format, frames);
    for channel in 0..audio.channels() {
        let samples = audio.channel_mut(channel).unwrap();
        for (frame, sample) in samples.iter_mut().enumerate() {
            let phase = TAU * frequency * frame as f64 / format.sample_rate as f64;
            *sample = amplitude * phase.sin() as f32;
        }
    }
    audio
}

fn constant(format: AudioFormat, frames: usize, value: f32) -> AudioBuffer {
    let mut audio = AudioBuffer::silent(format, frames);
    for channel in 0..audio.channels() {
        audio.channel_mut(channel).unwrap().fill(value);
    }
    audio
}

fn test_wav() -> Vec<u8> {
    encode_wav(&sine(AudioFormat::new(48_000, 2), 4_800, 1_000.0, 0.5)).unwrap()
}

#[test]
fn a_generated_sine_decodes_with_the_expected_format_and_phase() {
    let wav = test_wav();
    let decoded = decode_bytes(&wav, &DecodeLimits::default()).unwrap();

    assert_eq!(decoded.format(), AudioFormat::new(48_000, 2));
    assert_eq!(decoded.frames(), 4_800);
    assert_eq!(decoded.channels(), 2);
    assert_eq!(decoded.duration_ns(), 100_000_000);
    assert!(!decoded.codec().is_empty());

    let expected_rms = 0.5 / 2f64.sqrt();
    assert!((decoded.buffer().rms() - expected_rms).abs() < 2e-3);
    let left = decoded.channel(0).unwrap();
    assert!(left[0].abs() < 1e-3);
    assert!((left[12] - 0.5).abs() < 2e-3, "quarter cycle is +amplitude");
    assert!(
        (left[36] + 0.5).abs() < 2e-3,
        "three-quarter cycle is -amplitude"
    );
}

#[test]
fn a_store_asset_decodes_only_after_verification() {
    let scratch = Scratch::new("asset");
    let mut store = AssetStore::open(scratch.path()).unwrap();
    let wav = test_wav();
    let id = store.put(&wav).unwrap();

    let decoded = decode_asset(&mut store, &id, &DecodeLimits::default()).unwrap();
    assert_eq!(decoded.frames(), 4_800);

    let missing = fugue_lang_core::media::AssetId::digest(b"not in this store");
    assert!(matches!(
        decode_asset(&mut store, &missing, &DecodeLimits::default()),
        Err(AudioError::Asset(_))
    ));
}

#[test]
fn offline_gain_scales_rms_and_peak() {
    let decoded = decode_bytes(&test_wav(), &DecodeLimits::default()).unwrap();
    let base_config = OfflineRenderConfig {
        block_frames: 128,
        gain: 1.0,
        duration_frames: None,
        rms_window_frames: 960,
    };

    let base = render_offline(&decoded, &base_config).unwrap();
    let louder = render_offline(
        &decoded,
        &OfflineRenderConfig {
            gain: 2.0,
            ..base_config
        },
    )
    .unwrap();
    let quieter = render_offline(
        &decoded,
        &OfflineRenderConfig {
            gain: 0.5,
            ..base_config
        },
    )
    .unwrap();

    let expected_rms = 0.5 / 2f64.sqrt();
    assert!(!base.audio.is_empty());
    assert!((base.overall_rms - expected_rms).abs() < 2e-3);
    assert!((louder.overall_rms - expected_rms * 2.0).abs() < 4e-3);
    assert!((quieter.overall_rms - expected_rms * 0.5).abs() < 2e-3);
    assert!((base.peak - 0.5).abs() < 2e-3);
    assert!((louder.peak - 1.0).abs() < 4e-3);
    assert_eq!(base.blocks.len(), 4_800usize.div_ceil(128));
    assert_eq!(base.rms.len(), 5);
    assert!(base.rms.iter().all(|reading| reading.latency_frames == 960));
    assert!(base.rms.iter().all(|reading| reading.rms > 0.34));
    assert_eq!(base.rms.last().unwrap().end_frame, 4_800);
}

#[test]
fn offline_rendering_honours_a_requested_duration_and_block_bounds() {
    let decoded = decode_bytes(&test_wav(), &DecodeLimits::default()).unwrap();
    let render = render_offline(
        &decoded,
        &OfflineRenderConfig {
            block_frames: 100,
            gain: 1.0,
            duration_frames: Some(250),
            rms_window_frames: 64,
        },
    )
    .unwrap();

    assert_eq!(render.audio.frames(), 250);
    assert_eq!(render.audio.channels(), 2);
    assert_eq!(
        render
            .blocks
            .iter()
            .map(|block| (block.frame_offset, block.frames))
            .collect::<Vec<_>>(),
        vec![(0, 100), (100, 100), (200, 50)]
    );
}

#[test]
fn source_play_stop_and_seek_are_explicit() {
    let format = AudioFormat::new(8_000, 1);
    let decoded = DecodedAudio::new(constant(format, 8, 0.5), "test");
    let mut source = DecodedSource::new(&decoded);

    assert_eq!(source.position_frames(), 0);
    assert_eq!(
        source.next_block(4).channel(0).unwrap(),
        &[0.5f32, 0.5, 0.5, 0.5]
    );
    assert_eq!(source.position_frames(), 4);

    source.stop();
    let stopped = source.next_block(2);
    assert!(
        stopped
            .channel(0)
            .unwrap()
            .iter()
            .all(|sample| *sample == 0.0)
    );
    assert_eq!(source.position_frames(), 4);

    source.play();
    source.seek(6);
    let tail = source.next_block(4);
    assert_eq!(tail.channel(0).unwrap(), &[0.5f32, 0.5, 0.0, 0.0]);
    assert_eq!(source.position_frames(), 8);
}

#[test]
fn the_rms_window_reports_its_latency_and_splits_blocks() {
    let format = AudioFormat::new(48_000, 2);
    let block = AudioBuffer::from_planar(format, vec![vec![0.5; 6], vec![-0.5; 6]]).unwrap();
    let mut meter = RmsMeter::new(4).unwrap();

    let readings = meter.push_block(&block).unwrap();
    assert_eq!(readings.len(), 1);
    assert!((readings[0].rms - 0.5).abs() < 1e-9);
    assert!((readings[0].peak - 0.5).abs() < 1e-9);
    assert_eq!(readings[0].latency_frames, 4);
    assert_eq!(readings[0].end_frame, 4);

    let readings = meter.push_block(&block).unwrap();
    assert_eq!(readings.len(), 2);
    assert_eq!(readings[0].end_frame, 8);
    assert_eq!(readings[1].end_frame, 12);
}

#[test]
fn the_mixer_averages_or_clamps_by_declared_policy() {
    let format = AudioFormat::new(48_000, 1);
    let a = constant(format, 4, 0.5);
    let b = constant(format, 4, 0.25);

    let averaged = Mixer::new(2, MixPolicy::Average).mix(&[&a, &b]).unwrap();
    assert_eq!(averaged.channel(0).unwrap(), &[0.375f32; 4]);

    let clamped = Mixer::new(2, MixPolicy::SumClamped { ceiling: 0.6 })
        .mix(&[&a, &b])
        .unwrap();
    assert_eq!(clamped.channel(0).unwrap(), &[0.6f32; 4]);

    assert!(Mixer::new(2, MixPolicy::Average).mix(&[&a]).is_err());
    assert!(Mixer::new(1, MixPolicy::Average).mix(&[&a, &b]).is_err());
}

#[test]
fn a_gain_change_ramps_across_one_block() {
    let format = AudioFormat::new(8_000, 1);
    let mut block = constant(format, 4, 1.0);
    let mut gain = Gain::new(0.0);
    gain.set_gain(1.0);
    gain.apply(&mut block);
    assert_eq!(block.channel(0).unwrap(), &[0.25f32, 0.5, 0.75, 1.0]);
    assert_eq!(gain.gain(), 1.0);
}

#[test]
fn gain_also_satisfies_the_sdk_processor_contract() {
    let config = AudioConfig::new(8_000, 2, 4);
    let ctx = AudioContext::from_config(&config, 4, 0);
    let left = [1.0f32; 4];
    let right = [-1.0f32; 4];
    let input_planes: [&[f32]; 2] = [&left, &right];
    let mut out_left = [0.0f32; 4];
    let mut out_right = [0.0f32; 4];
    let mut out_planes: [&mut [f32]; 2] = [&mut out_left, &mut out_right];

    let mut gain = Gain::new(0.5);
    gain.process(
        &ctx,
        AudioView::new(&input_planes, 4),
        AudioViewMut::new(&mut out_planes, 4),
    );

    assert_eq!(out_left, [0.5f32; 4]);
    assert_eq!(out_right, [-0.5f32; 4]);
}

#[test]
fn wav_output_is_a_riff_file_that_decodes_again() {
    let scratch = Scratch::new("wav");
    let format = AudioFormat::new(32_000, 1);
    let audio = sine(format, 1_600, 440.0, 0.25);
    let path = scratch.path().join("rendered.wav");

    write_wav(&path, &audio).unwrap();
    let bytes = std::fs::read(&path).unwrap();
    assert_eq!(&bytes[..4], b"RIFF");
    assert_eq!(&bytes[8..12], b"WAVE");

    let decoded = decode_file(&path, &DecodeLimits::default()).unwrap();
    assert_eq!(decoded.format(), format);
    assert_eq!(decoded.frames(), 1_600);
}

#[test]
fn the_decoder_rejects_junk_and_bounds_resource_use() {
    assert!(decode_bytes(b"not a media container", &DecodeLimits::default()).is_err());

    let wav = test_wav();
    let byte_limited = DecodeLimits {
        max_bytes: 10,
        ..DecodeLimits::default()
    };
    assert!(matches!(
        decode_bytes(&wav, &byte_limited),
        Err(AudioError::LimitExceeded {
            resource: "encoded bytes",
            ..
        })
    ));

    let frame_limited = DecodeLimits {
        max_frames: 100,
        ..DecodeLimits::default()
    };
    assert!(matches!(
        decode_bytes(&wav, &frame_limited),
        Err(AudioError::LimitExceeded {
            resource: "decoded frames",
            ..
        })
    ));

    let channel_limited = DecodeLimits {
        max_channels: 1,
        ..DecodeLimits::default()
    };
    assert!(matches!(
        decode_bytes(&wav, &channel_limited),
        Err(AudioError::LimitExceeded {
            resource: "channels",
            ..
        })
    ));
}
