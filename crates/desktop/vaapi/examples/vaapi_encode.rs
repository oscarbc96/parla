//! Encodes synthetic frames with the VA-API H.264 encoder and prints the cost per frame.
//!
//! `cargo run --release -p vaapi --example vaapi_encode` (Linux with an Intel or AMD GPU).
//! Writes `/tmp/vaapi_640x360.h264` (150 frames) and `/tmp/vaapi_1280x720.h264` (50 frames);
//! `ffplay /tmp/vaapi_640x360.h264` plays them. Prints the wall time of each `encode` call
//! (average, worst) and the CPU time of this thread (`CLOCK_THREAD_CPUTIME_ID`).

use std::io::Write;
use std::time::Instant;

use vaapi::{Encoder, EncoderConfig};

/// CPU time this thread has used, in seconds.
#[cfg(target_os = "linux")]
fn thread_cpu_seconds() -> f64 {
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: `ts` is a valid out pointer; the clock id is a constant of libc.
    unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut ts) };
    ts.tv_sec as f64 + ts.tv_nsec as f64 * 1e-9
}

/// No per-thread CPU clock here; the example only runs on Linux anyway.
#[cfg(not(target_os = "linux"))]
fn thread_cpu_seconds() -> f64 {
    0.0
}

/// A moving gradient with a bouncing square, so the encoder has motion to find.
fn fill(frame: usize, w: usize, h: usize, y: &mut [u8], u: &mut [u8], v: &mut [u8]) {
    let (sx, sy) = ((frame * 7) % (w - 64), (frame * 3) % (h - 64));
    for row in 0..h {
        for col in 0..w {
            let inside = col >= sx && col < sx + 64 && row >= sy && row < sy + 64;
            y[row * w + col] = if inside {
                235
            } else {
                ((col + row + frame * 2) % 200 + 16) as u8
            };
        }
    }
    for row in 0..h / 2 {
        for col in 0..w / 2 {
            u[row * (w / 2) + col] = (96 + (col + frame) % 64) as u8;
            v[row * (w / 2) + col] = (96 + (row + frame) % 64) as u8;
        }
    }
}

fn run(
    width: u32,
    height: u32,
    frames: usize,
    bitrate_kbps: u32,
    path: &str,
) -> Result<(), String> {
    let cfg = EncoderConfig {
        width,
        height,
        fps: 30,
        bitrate_kbps,
    };
    let mut encoder = Encoder::new(cfg).map_err(|e| format!("{width}x{height}: {e}"))?;
    let (w, h) = (width as usize, height as usize);
    let (mut y, mut u, mut v) = (vec![0; w * h], vec![0; w * h / 4], vec![0; w * h / 4]);
    let mut out = std::fs::File::create(path).map_err(|e| format!("{path}: {e}"))?;
    let (mut worst, mut total, mut bytes, mut keys) = (0.0f64, 0.0f64, 0usize, 0);
    let cpu_start = thread_cpu_seconds();
    for n in 0..frames {
        fill(n, w, h, &mut y, &mut u, &mut v);
        let started = Instant::now();
        let frame = encoder
            .encode(&y, &u, &v, (w, w / 2, w / 2), false)
            .map_err(|e| format!("frame {n}: {e}"))?;
        let ms = started.elapsed().as_secs_f64() * 1000.0;
        worst = worst.max(ms);
        total += ms;
        bytes += frame.annexb.len();
        keys += usize::from(frame.keyframe);
        out.write_all(&frame.annexb)
            .map_err(|e| format!("{path}: {e}"))?;
    }
    let cpu = thread_cpu_seconds() - cpu_start;
    println!(
        "{width}x{height}: {frames} frames, {keys} keyframes, {} kbit/s coded, {path}",
        bytes * 8 * 30 / frames / 1000
    );
    println!(
        "  encode {:.2} ms/frame (worst {worst:.2}), thread CPU {:.2} ms/frame ({:.1}% of one core at 30 fps)",
        total / frames as f64,
        cpu * 1000.0 / frames as f64,
        cpu / frames as f64 * 30.0 * 100.0
    );
    Ok(())
}

fn main() {
    let probe = vaapi::probe();
    println!(
        "driver: {}, encode: {}",
        probe.driver.as_deref().unwrap_or("none"),
        probe.encode
    );
    let mut failed = false;
    for (w, h, frames, kbps, path) in [
        (640, 360, 150, 800, "/tmp/vaapi_640x360.h264"),
        (1280, 720, 50, 2500, "/tmp/vaapi_1280x720.h264"),
    ] {
        if let Err(e) = run(w, h, frames, kbps, path) {
            eprintln!("{e}");
            failed = true;
        }
    }
    if failed {
        std::process::exit(1);
    }
}
