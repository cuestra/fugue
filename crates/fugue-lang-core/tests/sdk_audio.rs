//! The audio contract is borrowed, block-oriented and callback-safe.

use fugue_lang_core::sdk::{
    AudioConfig, AudioContext, AudioPrepareError, AudioProcessor, AudioView, AudioViewMut,
};

struct Gain {
    gain: f32,
}

impl AudioProcessor for Gain {
    fn prepare(&mut self, config: &AudioConfig) -> Result<(), AudioPrepareError> {
        config.validate()
    }

    fn process(&mut self, _ctx: &AudioContext, input: AudioView<'_>, mut output: AudioViewMut<'_>) {
        for channel in 0..output.channels() {
            let Some(out) = output.channel_mut(channel) else {
                continue;
            };
            if let Some(source) = input.channel(channel) {
                for (out, source) in out.iter_mut().zip(source.iter()) {
                    *out = *source * self.gain;
                }
            } else {
                out.fill(0.0);
            }
        }
    }
}

struct Constant(f32);

impl AudioProcessor for Constant {
    fn process(
        &mut self,
        _ctx: &AudioContext,
        _input: AudioView<'_>,
        mut output: AudioViewMut<'_>,
    ) {
        for channel in 0..output.channels() {
            if let Some(out) = output.channel_mut(channel) {
                out.fill(self.0);
            }
        }
    }
}

#[test]
fn a_processor_reads_and_writes_planar_blocks() {
    let config = AudioConfig::new(48_000, 2, 4);
    config.validate().unwrap();
    let ctx = AudioContext::from_config(&config, 4, 480);

    let left = [0.5f32, 0.25, -0.5, 0.0];
    let right = [-0.25f32, 0.1, 0.0, 0.75];
    let input_planes: [&[f32]; 2] = [&left, &right];
    let input = AudioView::new(&input_planes, 4);
    assert_eq!(input.channels(), 2);
    assert_eq!(input.frames(), 4);

    let mut out_left = vec![0.0f32; 4];
    let mut out_right = vec![0.0f32; 4];
    let mut out_planes: [&mut [f32]; 2] = [&mut out_left, &mut out_right];
    let output = AudioViewMut::new(&mut out_planes, 4);

    let mut gain = Gain { gain: 0.5 };
    gain.prepare(&config).unwrap();
    gain.process(&ctx, input, output);

    assert_eq!(out_left, vec![0.25, 0.125, -0.25, 0.0]);
    assert_eq!(out_right, vec![-0.125, 0.05, 0.0, 0.375]);
    assert_eq!(ctx.frames, 4);
    assert!((ctx.seconds() - 0.01).abs() < 1e-9);
}

#[test]
fn a_source_can_write_without_an_input_buffer() {
    let config = AudioConfig::new(44_100, 2, 8);
    let ctx = AudioContext::from_config(&config, 8, 0);
    let mut left = vec![0.0f32; 8];
    let mut right = vec![0.0f32; 8];
    let mut planes: [&mut [f32]; 2] = [&mut left, &mut right];
    let output = AudioViewMut::new(&mut planes, 8);

    Constant(0.25).process(&ctx, AudioView::empty(), output);

    assert!(left.iter().all(|sample| *sample == 0.25));
    assert!(right.iter().all(|sample| *sample == 0.25));
}

#[test]
fn invalid_configs_are_refused_at_prepare() {
    assert!(AudioConfig::new(0, 2, 128).validate().is_err());
    assert!(AudioConfig::new(48_000, 0, 128).validate().is_err());
    assert!(AudioConfig::new(48_000, 2, 0).validate().is_err());

    let mut gain = Gain { gain: 1.0 };
    let error = gain
        .prepare(&AudioConfig::new(0, 2, 128))
        .expect_err("zero sample rate");
    assert!(error.message.contains("sample rate"));
}

#[test]
fn output_can_be_cleared_without_allocating() {
    let mut left = vec![1.0f32; 4];
    let mut right = vec![1.0f32; 4];
    {
        let mut planes: [&mut [f32]; 2] = [&mut left, &mut right];
        let mut output = AudioViewMut::new(&mut planes, 4);
        output.clear();
    }
    assert!(left.iter().all(|sample| *sample == 0.0));
    assert!(right.iter().all(|sample| *sample == 0.0));
}

#[test]
fn views_are_trimmed_to_the_declared_frame_count() {
    let left = [1.0f32; 8];
    let right = [2.0f32; 8];
    let planes: [&[f32]; 2] = [&left, &right];
    let input = AudioView::new(&planes, 4);
    assert_eq!(input.channel(0).unwrap(), &[1.0; 4]);
    assert_eq!(input.channel(1).unwrap(), &[2.0; 4]);

    let mut out_left = [3.0f32; 8];
    let mut out_right = [4.0f32; 8];
    {
        let mut out_planes: [&mut [f32]; 2] = [&mut out_left, &mut out_right];
        let mut output = AudioViewMut::new(&mut out_planes, 4);
        assert_eq!(output.channel_mut(0).unwrap().len(), 4);
        output.clear();
    }
    assert_eq!(out_left[..4], [0.0; 4]);
    assert_eq!(out_right[..4], [0.0; 4]);
    assert_eq!(out_left[4..], [3.0; 4], "padding is left alone");
    assert_eq!(out_right[4..], [4.0; 4], "padding is left alone");
}
