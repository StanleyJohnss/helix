//! `cargo run --release -p helix-cad --example check FILE.hcad` prints the
//! print checks, the fit of the parts and the bill of materials.
use helix_cad::{
    Cache, Model,
    analyze::{self, Limits},
};
use std::time::Instant;

fn main() -> anyhow::Result<()> {
    for file in std::env::args().skip(1) {
        let model = Model::parse(&std::fs::read_to_string(&file)?)?;
        let built = model.build(&Cache::default())?;
        let limits = Limits::default();
        println!("# {}", model.title);
        let start = Instant::now();
        for (part, b) in (model.parts.iter().zip(&built)).filter(|(p, _)| !p.bought) {
            let p = analyze::print(part, &b.mesh, analyze::best_up(&b.mesh, &limits), &limits);
            println!(
                "{}: {} triangles, {:?} mm, {:.2} cm³, {:.1} g, up {:?}",
                p.part, p.triangles, p.size, p.volume_cm3, p.mass_g, p.up
            );
            p.warnings.iter().for_each(|w| println!("  {w}"));
        }
        let printed = start.elapsed();
        let start = Instant::now();
        for p in analyze::clearance(&model, &built, &model.poses(), &limits)? {
            println!("{} – {}: {:?} {:?}", p.a, p.b, p.fit, p.gap_mm);
            p.warning.iter().for_each(|w| println!("  {w}"));
        }
        println!("checks {printed:.1?}, fit {:.1?}\n", start.elapsed());
        println!("{}", analyze::bill(&model, &built).markdown());
    }
    Ok(())
}
