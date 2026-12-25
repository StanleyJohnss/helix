//! `cargo run --release -p helix-cad --example time FILE.hcad PARAM [RUNS]`
//! prints how long a part takes to build, and to rebuild after a parameter
//! moves the way a slider moves it.
use helix_cad::{Cache, Model};
use std::{collections::BTreeMap, time::Instant};

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [file, param, rest @ ..] = &args[..] else {
        anyhow::bail!("Usage: time FILE.hcad PARAM [RUNS]");
    };
    let runs: usize = rest.first().map_or(Ok(40), |r| r.parse())?;
    let source = std::fs::read_to_string(file)?;
    let cache = Cache::default();
    let start = Instant::now();
    let model = Model::parse(&source)?;
    let built = model.build(&cache)?;
    let triangles: usize = built.iter().map(|b| b.mesh.triangles.len()).sum();
    println!("first {:.1} ms, {triangles} triangles", ms(start));
    let p = model
        .params
        .iter()
        .find(|p| p.name == *param)
        .ok_or_else(|| anyhow::anyhow!("No parameter {param}."))?;
    let (low, high) = (p.min.unwrap_or(p.value), p.max.unwrap_or(p.value * 1.2));
    let mut times = vec![];
    for i in 0..runs {
        let value = low + (high - low) * (i as f64 + 0.5) / runs as f64;
        let start = Instant::now();
        Model::with(&source, &BTreeMap::from([(param.clone(), value)]))?.build(&cache)?;
        times.push(ms(start));
    }
    times.sort_by(f64::total_cmp);
    println!(
        "{param}: median {:.1} ms, p95 {:.1} ms, worst {:.1} ms",
        times[runs / 2],
        times[(runs * 95 / 100).min(runs - 1)],
        times[runs - 1]
    );
    Ok(())
}

fn ms(start: Instant) -> f64 {
    start.elapsed().as_secs_f64() * 1e3
}
