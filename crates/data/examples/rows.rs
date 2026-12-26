//! Generate matching fixtures for the data_windows example, outside the timed
//! process. Start with an empty destination directory.
#[path = "support/parquet.rs"]
mod sample;

use anyhow::{Context, Result, ensure};
use std::{
    fs::File,
    io::{BufWriter, Write},
    path::Path,
};

fn csv(path: &Path, count: usize, damaged: bool) -> Result<()> {
    let mut out = BufWriter::new(File::create_new(path)?);
    writeln!(out, "id,city,amount,comment")?;
    for id in 0..count {
        let city = ["Moscow", "Berlin", "Paris", "Tokyo"][id % 4];
        let quote = if damaged && id == count / 2 { "\"" } else { "" };
        writeln!(out, "{id},{city},{},{quote}Отчёт {id}", id % 1000)?;
    }
    out.flush()?;
    Ok(())
}

fn main() -> Result<()> {
    let dir = std::env::args_os()
        .nth(1)
        .context("Choose an empty destination directory.")?;
    let dir = Path::new(&dir);
    std::fs::create_dir_all(dir)?;
    ensure!(
        dir.read_dir()?.next().is_none(),
        "Choose an empty destination directory."
    );
    csv(&dir.join("500k.csv"), 500_000, false)?;
    csv(&dir.join("1m.csv"), 1_000_000, false)?;
    csv(&dir.join("damaged.csv"), 1_000_000, true)?;
    sample::write_benchmark(&dir.join("100k.parquet"), 100_000)
}
