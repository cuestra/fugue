//! Manual device check: play a decoded file on the default CPAL output.
//!
//! Run with:
//! `cargo run -p fugue-lang-core --example cpal_play --features cpal-backend -- FILE.wav`
//!
//! This is intentionally an example rather than a CI test: it requires a real
//! output device and a matching sample rate.

#[cfg(feature = "cpal-backend")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use fugue_lang_core::media::{CpalOutput, DecodeLimits, decode_file};

    let path = std::env::args().nth(1).ok_or("usage: cpal_play <file>")?;
    let decoded = Arc::new(decode_file(path, &DecodeLimits::default())?);
    let source_frames = decoded.frames() as u64;
    let output = CpalOutput::open_default(decoded, 0.5)?;
    println!(
        "source {:?}, device {:?}, sample format {}",
        output.source_format(),
        output.device_format(),
        output.sample_format()
    );

    output.play();
    let started = Instant::now();
    loop {
        let stats = output.stats();
        if stats.position_frames >= source_frames
            || stats.stream_errors > 0
            || started.elapsed() > Duration::from_secs(60)
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    output.stop();
    println!("{:?}", output.stats());
    Ok(())
}

#[cfg(not(feature = "cpal-backend"))]
fn main() {
    eprintln!("run with --features cpal-backend to enable the CPAL output");
}
