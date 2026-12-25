//! Draws the usual views of models: `sheet OUT_DIR FILES`.
use helix_cad::{
    Cache, Model, analyze,
    picture::{Camera, Item, Paint, Shot, sheet},
    shade::Shaded,
};
fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let out = std::path::PathBuf::from(args.next().expect("a folder"));
    for file in args {
        let model = Model::parse(&std::fs::read_to_string(&file)?)?;
        let built = model.build(&Cache::default())?;
        let start = std::time::Instant::now();
        let shaded: Vec<_> = built.iter().map(|b| Shaded::new(&b.mesh)).collect();
        let shading = start.elapsed();
        let poses = model.poses();
        let items: Vec<_> = (model.parts.iter().zip(&shaded).zip(&poses))
            .map(|((part, shaded), pose)| Item {
                shaded,
                material: &part.material,
                pose: *pose,
                explode: part.explode,
            })
            .collect();
        let limits = analyze::Limits::default();
        let marks = (model.parts.iter().zip(&built))
            .map(|(p, b)| {
                analyze::print(p, &b.mesh, analyze::best_up(&b.mesh, &limits), &limits).marks
            })
            .collect();
        let view = |name: &str| Shot::new(name, Camera::parse(name).unwrap());
        let mut hang = view("30,-25");
        hang.title = "overhangs, from below".into();
        hang.paint = Paint::Marks(marks);
        let mut apart = view("iso");
        apart.title = "exploded".into();
        apart.explode = 1.0;
        let shots = [
            view("iso"),
            view("front"),
            view("right"),
            view("top"),
            Shot::section(1, 0.0),
            if model.parts.len() > 1 { apart } else { hang },
        ];
        let start = std::time::Instant::now();
        let image = sheet(&items, &shots, 480)?;
        let drawn = start.elapsed();
        let png = image.png()?;
        let name = std::path::Path::new(&file).with_extension("png");
        std::fs::write(out.join(name.file_name().unwrap()), &png)?;
        println!(
            "{file}: shading {shading:.1?}, picture {drawn:.1?}, {} KB",
            png.len() / 1024
        );
    }
    Ok(())
}
