//! A node runs a show for days, so memory must not grow with show time. In
//! its own file because it counts every allocation of the process.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicIsize, Ordering};

use fugue_lang::builtin_registry;
use fugue_lang::bundle::{Project, build, prepare};
use fugue_lang::show::{Outputs, Show};

struct Counting;

static LIVE: AtomicIsize = AtomicIsize::new(0);

// SAFETY: every call is forwarded to the system allocator unchanged.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        LIVE.fetch_add(layout.size() as isize, Ordering::Relaxed);
        // SAFETY: the caller upholds the contract of `alloc`.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        LIVE.fetch_sub(layout.size() as isize, Ordering::Relaxed);
        // SAFETY: the caller upholds the contract of `dealloc`.
        unsafe { System.dealloc(pointer, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

const SHOW: &str = r#"
import time;

module Blink {
    input tick: Event<Unit>;
    state level: F64 = 0.0;
    output result: Signal<F64>;
    result <- level;
    on tick {
        if level < 0.5 { level.emit(1.0); } else { level.emit(0.0); }
    }
}

event tick: Event<Unit> = time::every(100ms);
let blink = Blink { tick: tick; };
let fixture = demo.sacn(blink.result);
"#;

fn run_long_run() {
    const HOUR_NS: i64 = 3_600_000_000_000;
    let dir = std::env::temp_dir().join(format!("fugue-long-run-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("show.fugue");
    std::fs::write(&file, SHOW).unwrap();
    let registry = builtin_registry();
    let packed = dir.join("show.fgb");
    let project = Project {
        file: file.to_str().unwrap().to_owned(),
        ..Project::default()
    };
    build(&project, &registry, &packed).unwrap();
    let bundle = fugue_lang_core::bundle::Bundle::unpack(&packed, &dir.join("tree")).unwrap();
    let show = prepare(&bundle, &registry).unwrap();
    let mut show = Show::start(&show, &registry, &Outputs::default(), &dir.join("audio")).unwrap();

    show.advance_to(HOUR_NS).unwrap();
    let early = LIVE.load(Ordering::Relaxed);
    show.advance_to(24 * HOUR_NS).unwrap();
    let growth = LIVE.load(Ordering::Relaxed) - early;
    assert!(growth < 16 * 1024, "memory grew by {growth} bytes");
    let ticks = show.session().tag().logical_ns / 100_000_000;
    assert_eq!(ticks, 24 * 36_000, "the show stopped ticking");
    show.release().unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn memory_stays_flat_over_a_day_of_show_time() {
    let outcome = std::thread::Builder::new()
        .name("fugue-long-run".to_owned())
        .stack_size(16 * 1024 * 1024)
        .spawn(run_long_run)
        .expect("spawn long-run test")
        .join();
    if let Err(payload) = outcome {
        std::panic::resume_unwind(payload);
    }
}
