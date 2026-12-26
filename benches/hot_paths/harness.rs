//! A sample is elapsed wall time divided by the number of operations in a batch.
//! Set up each batch outside the timer. Black-box and drop each result inside it.
use anyhow::Result;
use std::{hint::black_box, time::Instant};

const WARMUP: usize = 3;
const SAMPLES: usize = 31;

pub fn measure<T>(name: &str, batch: u32, mut run: impl FnMut() -> Result<T>) -> Result<()> {
    with_setup(name, batch, || Ok(()), |_| run())
}

pub fn with_setup<I, T>(
    name: &str,
    batch: u32,
    mut setup: impl FnMut() -> Result<I>,
    mut run: impl FnMut(&mut I) -> Result<T>,
) -> Result<()> {
    let mut samples = Vec::with_capacity(SAMPLES);
    for n in 0..WARMUP + SAMPLES {
        let mut input = setup()?;
        let start = Instant::now();
        for _ in 0..batch {
            black_box(run(black_box(&mut input))?);
        }
        let per_op = start.elapsed().as_nanos() / u128::from(batch);
        if n >= WARMUP {
            samples.push(per_op);
        }
    }
    samples.sort_unstable();
    let result = serde_json::json!({
        "benchmark": name, "batch": batch, "samples": SAMPLES,
        "median_ns": samples[SAMPLES / 2],
        "p95_ns": samples[(95 * SAMPLES).div_ceil(100) - 1],
    });
    println!("\n{result}");
    Ok(())
}
