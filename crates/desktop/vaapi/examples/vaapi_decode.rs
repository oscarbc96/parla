//! Decodes an Annex B H.264 file with the VA-API decoder and writes raw I420.
//!
//! `cargo run --release -p vaapi --example vaapi_decode -- in.h264 out.yuv` (Linux with a GPU).
//! The file is cut into access units (a new one starts at a parameter set, delimiter or SEI after
//! a slice, or at a slice with `first_mb_in_slice == 0`) and fed one at a time. Prints the wall
//! time per decoded frame (average, worst) and the CPU time of this thread.

use std::io::Write;
use std::time::Instant;

use vaapi::{DecodedI420, Decoder};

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

/// Byte offsets of every `00 00 01` start code (the first byte of the 3-byte code).
fn start_codes(data: &[u8]) -> Vec<usize> {
    let mut at = Vec::new();
    let mut i = 0;
    while i + 3 <= data.len() {
        if data[i] == 0 && data[i + 1] == 0 && data[i + 2] == 1 {
            at.push(i);
            i += 3;
        } else {
            i += 1;
        }
    }
    at
}

/// Start offsets (of the `00 00 01`) of each access unit.
fn access_units(data: &[u8]) -> Vec<usize> {
    let mut units = Vec::new();
    let mut has_slice = false;
    for &s in &start_codes(data) {
        let Some(&header) = data.get(s + 3) else {
            break;
        };
        let kind = header & 0x1f;
        let first_mb_zero = data.get(s + 4).is_some_and(|b| b & 0x80 != 0);
        let starts = match kind {
            1 | 5 => has_slice && first_mb_zero,
            6..=9 => has_slice,
            _ => false,
        };
        if starts || units.is_empty() {
            units.push(s);
            has_slice = false;
        }
        has_slice |= matches!(kind, 1 | 5);
    }
    units
}

fn write_frame(out: &mut impl Write, f: &DecodedI420) -> std::io::Result<()> {
    out.write_all(&f.y)?;
    out.write_all(&f.u)?;
    out.write_all(&f.v)
}

fn run(input: &str, output: &str) -> Result<(), String> {
    let data = std::fs::read(input).map_err(|e| format!("{input}: {e}"))?;
    let mut out = std::fs::File::create(output).map_err(|e| format!("{output}: {e}"))?;
    let mut decoder = Decoder::new().map_err(|e| e.to_string())?;
    let starts = access_units(&data);
    let (mut frames, mut errors, mut worst, mut total) = (0usize, 0usize, 0.0f64, 0.0f64);
    let mut size = (0, 0);
    let cpu_start = thread_cpu_seconds();
    for (n, &s) in starts.iter().enumerate() {
        let end = starts.get(n + 1).copied().unwrap_or(data.len());
        let started = Instant::now();
        let result = decoder.decode(&data[s..end]);
        let ms = started.elapsed().as_secs_f64() * 1000.0;
        match result {
            Ok(mut frame) => {
                while let Some(f) = frame {
                    size = (f.width, f.height);
                    write_frame(&mut out, &f).map_err(|e| format!("{output}: {e}"))?;
                    frames += 1;
                    worst = worst.max(ms);
                    total += ms;
                    frame = decoder.next_frame();
                }
            }
            Err(e) => {
                errors += 1;
                eprintln!("access unit {n}: {e}");
            }
        }
    }
    let cpu = thread_cpu_seconds() - cpu_start;
    let per = if frames == 0 {
        0.0
    } else {
        total / frames as f64
    };
    println!(
        "{}x{}: {frames} frames, {errors} errors, {per:.2} ms/frame avg, {worst:.2} ms worst, \
         {:.2} ms thread CPU/frame, {output}",
        size.0,
        size.1,
        if frames == 0 {
            0.0
        } else {
            cpu * 1000.0 / frames as f64
        },
    );
    Ok(())
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [input, output] = args.as_slice() else {
        eprintln!("usage: vaapi_decode <in.h264> <out.yuv>");
        std::process::exit(2);
    };
    if let Err(e) = run(input, output) {
        eprintln!("{e}");
        std::process::exit(1);
    }
}
