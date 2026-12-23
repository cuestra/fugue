//! The real-time contract is stronger than "it works": processing a prepared
//! block must not allocate. This test binary has one test and a counting global
//! allocator so the check is deterministic.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use fugue_lang_core::sdk::{AudioConfig, AudioContext, AudioProcessor, AudioView, AudioViewMut};

struct CountingAllocator;

static ARMED: AtomicBool = AtomicBool::new(false);
static ALLOCATIONS: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if ARMED.load(Ordering::SeqCst) {
            ALLOCATIONS.fetch_add(1, Ordering::SeqCst);
        }
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        unsafe { System.dealloc(pointer, layout) }
    }

    unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        if ARMED.load(Ordering::SeqCst) {
            ALLOCATIONS.fetch_add(1, Ordering::SeqCst);
        }
        unsafe { System.realloc(pointer, layout, new_size) }
    }
}

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator;

struct Gain;

impl AudioProcessor for Gain {
    fn process(&mut self, _ctx: &AudioContext, input: AudioView<'_>, mut output: AudioViewMut<'_>) {
        for channel in 0..output.channels() {
            let Some(out) = output.channel_mut(channel) else {
                continue;
            };
            if let Some(source) = input.channel(channel) {
                for (out, source) in out.iter_mut().zip(source.iter()) {
                    *out = *source * 0.5;
                }
            }
        }
    }
}

#[test]
fn process_does_not_allocate() {
    let config = AudioConfig::new(48_000, 2, 128);
    let ctx = AudioContext::from_config(&config, 128, 0);
    let left = vec![0.25f32; 128];
    let right = vec![-0.25f32; 128];
    let input_planes: [&[f32]; 2] = [&left, &right];
    let mut out_left = vec![0.0f32; 128];
    let mut out_right = vec![0.0f32; 128];
    let mut out_planes: [&mut [f32]; 2] = [&mut out_left, &mut out_right];

    let input = AudioView::new(&input_planes, 128);
    let output = AudioViewMut::new(&mut out_planes, 128);

    ALLOCATIONS.store(0, Ordering::SeqCst);
    ARMED.store(true, Ordering::SeqCst);
    Gain.process(&ctx, input, output);
    ARMED.store(false, Ordering::SeqCst);

    assert_eq!(ALLOCATIONS.load(Ordering::SeqCst), 0);
    assert_eq!(out_left[0], 0.125);
    assert_eq!(out_right[0], -0.125);
}
