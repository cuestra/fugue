//! Device-callback core checks. No audio device is opened.

use std::sync::Arc;

use fugue_lang_core::media::{AudioBuffer, AudioFormat, DecodedAudio, DeviceRenderer};

fn source(format: AudioFormat, channels: Vec<Vec<f32>>) -> Arc<DecodedAudio> {
    Arc::new(DecodedAudio::new(
        AudioBuffer::from_planar(format, channels).unwrap(),
        "test",
    ))
}

#[test]
fn the_device_renderer_interleaves_and_applies_gain() {
    let format = AudioFormat::new(48_000, 2);
    let decoded = source(
        format,
        vec![vec![0.1, 0.2, 0.3, 0.4], vec![-0.1, -0.2, -0.3, -0.4]],
    );
    let mut renderer = DeviceRenderer::new(decoded, 2).unwrap();
    let mut output = [0.0f32; 6];

    let report = renderer.render_into(&mut output, true, 2.0, |sample| sample);

    assert_eq!(report.frames, 3);
    assert_eq!(report.underrun_frames, 0);
    assert_eq!(report.position, 3);
    assert!(!report.finished);
    assert_eq!(output, [0.2, -0.2, 0.4, -0.4, 0.6, -0.6]);
}

#[test]
fn extra_device_channels_are_left_silent() {
    let format = AudioFormat::new(48_000, 1);
    let decoded = source(format, vec![vec![0.5, -0.5]]);
    let mut renderer = DeviceRenderer::new(decoded, 2).unwrap();
    let mut output = [1.0f32; 4];

    let report = renderer.render_into(&mut output, true, 1.0, |sample| sample);

    assert_eq!(report.frames, 2);
    assert_eq!(output, [0.5, 0.0, -0.5, 0.0]);
}

#[test]
fn stop_is_explicit_and_the_end_is_a_finished_underrun() {
    let format = AudioFormat::new(8_000, 1);
    let decoded = source(format, vec![vec![0.25, 0.25, 0.25, 0.25]]);
    let mut renderer = DeviceRenderer::new(decoded, 1).unwrap();
    let mut output = [1.0f32; 2];

    let report = renderer.render_into(&mut output, true, 1.0, |sample| sample);
    assert_eq!(output, [0.25, 0.25]);
    assert_eq!(report.position, 2);
    assert!(!report.finished);

    let report = renderer.render_into(&mut output, false, 1.0, |sample| sample);
    assert_eq!(output, [0.0, 0.0]);
    assert_eq!(report.position, 2);
    assert_eq!(report.underrun_frames, 0);

    let report = renderer.render_into(&mut output, true, 1.0, |sample| sample);
    assert_eq!(output, [0.25, 0.25]);
    assert_eq!(report.position, 4);
    assert!(report.finished);

    let report = renderer.render_into(&mut output, true, 1.0, |sample| sample);
    assert_eq!(output, [0.0, 0.0]);
    assert_eq!(report.underrun_frames, 2);
    assert_eq!(report.position, 4);
    assert!(report.finished);
}

#[test]
fn device_format_conversion_is_declared_by_the_caller() {
    let format = AudioFormat::new(8_000, 1);
    let decoded = source(format, vec![vec![0.5]]);
    let mut renderer = DeviceRenderer::new(decoded, 1).unwrap();
    let mut output = [0i16; 1];

    renderer.render_into(&mut output, true, 1.0, |sample| (sample * 32767.0) as i16);
    assert_eq!(output, [16_383]);
}

#[test]
fn a_downmix_is_refused_instead_of_silently_dropping_channels() {
    let format = AudioFormat::new(48_000, 2);
    let decoded = source(format, vec![vec![0.5; 2], vec![0.5; 2]]);
    assert!(DeviceRenderer::new(decoded, 1).is_err());
}
