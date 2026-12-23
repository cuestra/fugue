//! The device core must not allocate in the callback. One test in this binary
//! keeps the counting allocator unambiguous.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use fugue_lang_core::media::{AudioBuffer, AudioFormat, DecodedAudio, DeviceRenderer};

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

#[test]
fn device_rendering_does_not_allocate() {
    let format = AudioFormat::new(48_000, 2);
    let buffer =
        AudioBuffer::from_planar(format, vec![vec![0.5; 4_800], vec![-0.5; 4_800]]).unwrap();
    let source = Arc::new(DecodedAudio::new(buffer, "test"));
    let mut renderer = DeviceRenderer::new(source, 2).unwrap();
    let mut output = vec![0.0f32; 128 * 2];

    ALLOCATIONS.store(0, Ordering::SeqCst);
    ARMED.store(true, Ordering::SeqCst);
    let report = renderer.render_into(&mut output, true, 0.5, |sample| sample);
    ARMED.store(false, Ordering::SeqCst);

    assert_eq!(ALLOCATIONS.load(Ordering::SeqCst), 0);
    assert_eq!(report.frames, 128);
    assert_eq!(output[0], 0.25);
    assert_eq!(output[1], -0.25);
}
