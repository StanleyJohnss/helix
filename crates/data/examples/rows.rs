//! Generate matching fixtures for the data_windows example, outside the timed
//! process. Start with an empty destination directory.
#[path = "support/orders.rs"]
mod orders;

use anyhow::{Context, Result, ensure};
use std::path::Path;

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
    orders::csv(&dir.join("500k.csv"), 500_000, false)?;
    orders::csv(&dir.join("1m.csv"), 1_000_000, false)?;
    orders::csv(&dir.join("damaged.csv"), 1_000_000, true)?;
    orders::parquet(&dir.join("100k.parquet"), 100_000)
}
