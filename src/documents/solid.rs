//! 3D models: geometry for the viewer, checks, pictures and exports. Meshes
//! reach the viewer as files in the document's folder, named by their contents,
//! so a slider that changes one part loads one part.
use super::*;
use helix_cad::{
    Built, Cache, Model,
    analyze::{self, Limits},
    export::{self, Bed, Fidelity},
    import,
    picture::{self, Camera, Paint, Shot},
    shade::Shaded,
};
use serde_json::Map;
use std::collections::{BTreeMap, HashSet, VecDeque};

/// Documents whose geometry stays in memory.
const KEPT: usize = 6;
/// Replies whose files stay on disk. The viewer loads them before it asks again.
const REPLIES: usize = 3;
/// A common printer, for laying parts out.
const BED: Bed = Bed {
    width: 220.0,
    depth: 220.0,
    height: 250.0,
    gap: 5.0,
};

pub struct Scene {
    pub model: Model,
    pub built: Vec<Built>,
    pub shaded: Vec<Shaded>,
}

#[derive(Default)]
struct Entry {
    cache: Cache,
    /// The newest scene and what it was built from.
    scene: Mutex<Option<(String, Arc<Scene>)>>,
    files: Mutex<VecDeque<HashSet<String>>>,
}

#[derive(Default)]
pub struct Solids(Mutex<VecDeque<(String, Arc<Entry>)>>);

impl Solids {
    fn entry(&self, id: &str) -> Arc<Entry> {
        let mut kept = self.0.lock();
        let entry = match kept.iter().position(|(known, _)| known == id) {
            Some(at) => kept.remove(at).expect("just found").1,
            None => Arc::default(),
        };
        kept.push_front((id.to_owned(), entry.clone()));
        kept.truncate(KEPT);
        entry
    }
}

/// The values a slider or Astra tries without writing the file.
fn set(args: &Value) -> Result<BTreeMap<String, f64>> {
    match &args["set"] {
        Value::Null => Ok(BTreeMap::new()),
        set => serde_json::from_value(set.clone())
            .context("Expected set as {parameter: number}, such as {\"wall\": 2.4}."),
    }
}

impl Scene {
    fn build(
        path: &Path,
        bytes: &[u8],
        set: &BTreeMap<String, f64>,
        cache: &Cache,
    ) -> Result<Self> {
        let (model, built) = match helix_documents::kind(path, bytes) {
            Kind::Model => {
                let source = std::str::from_utf8(bytes).context("The model is not UTF-8 text.")?;
                let model = Model::with(source, set)?;
                let built = model.build(cache)?;
                (model, built)
            }
            Kind::Mesh => {
                ensure!(set.is_empty(), "Only .hcad models have parameters.");
                let format = import::Format::of(&name(path)).context("Unknown 3D format.")?;
                let title = path.file_stem().unwrap_or_default().to_string_lossy();
                import::model(&title, import::import(bytes, format)?)
            }
            _ => bail!("This is not a 3D model. Use hcad, stl, 3mf, obj, glb, gltf or step."),
        };
        let shaded = std::thread::scope(|scope| {
            let work: Vec<_> = (built.iter())
                .map(|b| scope.spawn(|| Shaded::new(&b.mesh)))
                .collect();
            (work.into_iter())
                .map(|w| {
                    w.join()
                        .map_err(|_| anyhow::anyhow!("A part could not be drawn."))
                })
                .collect::<Result<_>>()
        })?;
        Ok(Self {
            model,
            built,
            shaded,
        })
    }

    fn items(&self, only: Option<usize>) -> Vec<picture::Item<'_>> {
        let poses = self.model.poses();
        (self
            .model
            .parts
            .iter()
            .zip(&self.shaded)
            .zip(poses)
            .enumerate())
        .filter(|(i, _)| only.is_none_or(|only| only == *i))
        .map(|(_, ((part, shaded), pose))| picture::Item {
            shaded,
            material: &part.material,
            pose,
            explode: part.explode,
        })
        .collect()
    }

    fn middle(&self) -> [f64; 3] {
        let poses = self.model.poses();
        let ends = self.built.iter().zip(&poses).flat_map(|(b, pose)| {
            let bounds = b.mesh.bounds();
            [bounds.min, bounds.max].map(|p| pose.point(p))
        });
        helix_cad::mesh::Bounds::of(ends)
            .unwrap_or_default()
            .center()
    }

    /// Print checks of what is printed; bought parts are `None`.
    fn prints(&self) -> Vec<Option<analyze::Print>> {
        let limits = Limits::default();
        std::thread::scope(|scope| {
            let work: Vec<_> = (self.model.parts.iter().zip(&self.built))
                .map(|(part, built)| {
                    let limits = &limits;
                    scope.spawn(move || {
                        (!part.bought).then(|| {
                            let up = analyze::best_up(&built.mesh, limits);
                            analyze::print(part, &built.mesh, up, limits)
                        })
                    })
                })
                .collect();
            (work.into_iter())
                .map(|w| w.join().unwrap_or_default())
                .collect()
        })
    }

    fn analysis(&self) -> Result<(Value, Vec<Option<analyze::Print>>)> {
        let prints = self.prints();
        let poses = self.model.poses();
        let fits = analyze::clearance(&self.model, &self.built, &poses, &Limits::default())?;
        let warnings: Vec<_> = (prints.iter().flatten().flat_map(|p| &p.warnings))
            .chain(fits.iter().filter_map(|f| f.warning.as_ref()))
            .collect();
        // Pairs that are far apart say nothing.
        let near: Vec<_> = fits.iter().filter(|f| f.gap_mm.is_some()).collect();
        let bill = analyze::bill(&self.model, &self.built);
        Ok((
            json!({"warnings":warnings,"prints":prints.iter().flatten().collect::<Vec<_>>(),
                "fits":near,"bill":bill}),
            prints,
        ))
    }
}

fn scene(
    app: &Service,
    path: &Path,
    bytes: &[u8],
    args: &Value,
) -> Result<(Arc<Entry>, Arc<Scene>)> {
    let set = set(args)?;
    let entry = app.documents.solids.entry(&store::path_id(path));
    let key = format!("{} {}", digest(bytes), serde_json::to_string(&set)?);
    // Held while building: a second request for the same scene waits for it.
    let mut kept = entry.scene.lock();
    let scene = match &*kept {
        Some((known, scene)) if *known == key => scene.clone(),
        _ => {
            let scene = Arc::new(Scene::build(path, bytes, &set, &entry.cache)?);
            *kept = Some((key, scene.clone()));
            scene
        }
    };
    drop(kept);
    Ok((entry, scene))
}

/// The scene of the file, or of the earlier version that `args` names.
fn wanted(app: &Service, args: &Value) -> Result<(PathBuf, Arc<Entry>, Arc<Scene>)> {
    let path = existing(app, None, required(args, "path")?)?;
    let bytes = match args["version"].as_str() {
        Some(version) => store::with(app, &store::path_id(&path), |doc| doc.bytes(version))?,
        None => read(&path)?,
    };
    let (entry, scene) = scene(app, &path, &bytes, args)?;
    Ok((path, entry, scene))
}

/// Files of one reply, written once each.
struct Files<'a> {
    folder: PathBuf,
    entry: &'a Entry,
    names: HashSet<String>,
}

impl<'a> Files<'a> {
    fn new(app: &Service, path: &Path, entry: &'a Entry) -> Self {
        Self {
            folder: store::folder(&app.root, &store::path_id(path)).join("solid"),
            entry,
            names: HashSet::new(),
        }
    }

    fn add(&mut self, bytes: &[u8]) -> Result<String> {
        let name = digest(bytes)[..32].to_owned();
        let file = self.folder.join(&name);
        if !file.exists() {
            store::write_private(&file, bytes)?;
        }
        self.names.insert(name.clone());
        Ok(name)
    }

    /// Lets go of the files that only older replies named.
    fn done(self) -> PathBuf {
        let mut kept = self.entry.files.lock();
        kept.push_front(self.names);
        kept.truncate(REPLIES);
        for file in fs::read_dir(&self.folder).into_iter().flatten().flatten() {
            let name = file.file_name();
            if !kept.iter().any(|k| k.contains(&*name.to_string_lossy())) {
                let _ = fs::remove_file(file.path());
            }
        }
        self.folder
    }
}

/// `document.solid {path, version?, set?}`: what the viewer draws.
pub fn show(app: &Service, args: &Value) -> Result<Value> {
    let start = std::time::Instant::now();
    let (path, entry, scene) = wanted(app, args)?;
    let model = &scene.model;
    let mut files = Files::new(app, &path, &entry);
    let mut parts = vec![];
    for (i, (part, pose)) in model.parts.iter().zip(model.poses()).enumerate() {
        let (mesh, shaded) = (&scene.built[i].mesh, &scene.shaded[i]);
        let (bounds, volume) = (mesh.bounds(), mesh.solid().volume);
        parts.push(
            json!({"id":part.id,"name":part.name,"file":files.add(&shaded.pack(mesh, None))?,
            "faces":mesh.faces.iter().map(|f| &f.label).collect::<Vec<_>>(),
            "material":part.material.name,"color":part.material.color,
            "metallic":part.material.metallic,"roughness":part.material.roughness,
            "bought":part.bought,"pose":pose,"explode":part.explode,
            "min":bounds.min,"max":bounds.max,"volume_cm3":volume / 1000.0,
            "mass_g":analyze::mass(part, volume, mesh.area())}),
        );
    }
    let folder = files.done();
    Ok(
        json!({"title":model.title,"folder":folder,"parts":parts,"params":model.params,
        "stress":model.stress.iter().map(|s| json!({"name":s.name,"part":model.parts[s.part].id}))
            .collect::<Vec<_>>(),
        "moves":!model.joints.is_empty(),
        "milliseconds":start.elapsed().as_secs_f64() * 1000.0}),
    )
}

/// `document.check {path, version?, set?}`: print marks, fits and parts list.
pub fn check(app: &Service, args: &Value) -> Result<Value> {
    let (path, entry, scene) = wanted(app, args)?;
    let (mut out, prints) = scene.analysis()?;
    let mut files = Files::new(app, &path, &entry);
    let mut marks = Map::new();
    for (part, print) in scene.model.parts.iter().zip(&prints) {
        if let Some(print) = print {
            marks.insert(part.id.clone(), json!(files.add(&print.marks)?));
        }
    }
    out["marks"] = Value::Object(marks);
    out["folder"] = json!(files.done());
    Ok(out)
}

/// Writes `to`, whose extension picks the format, or a file beside the model.
/// An existing file is replaced only when `replace` says so.
fn write(path: &Path, scene: &Scene, args: &Value, to: PathBuf, replace: bool) -> Result<Value> {
    let extension = to.extension().unwrap_or_default().to_string_lossy();
    let format = export::Format::parse(&extension)?;
    let only = match args["part"].as_str() {
        Some(part) => Some(scene.model.part(part)?),
        None => None,
    };
    ensure!(to != path, "Export to another file than the model itself.");
    let file = export::write(&scene.model, &scene.built, format, only, Some(&BED))?;
    let parent = to.parent().context("Choose a file path")?;
    fs::create_dir_all(parent)?;
    let mut temp = tempfile::Builder::new()
        .prefix(".helix-")
        .permissions(fs::Permissions::from_mode(0o644))
        .tempfile_in(parent)
        .context("Helix can't write in this folder.")?;
    std::io::Write::write_all(&mut temp, &file.bytes)?;
    if replace {
        temp.persist(&to)?;
    } else {
        temp.persist_noclobber(&to)
            .with_context(|| format!("{} already exists. Choose another name.", to.display()))?;
    }
    let mut out = json!({"path":to,"bytes":file.bytes.len()});
    let rough: Vec<_> = (file.parts.iter())
        .filter(|(_, how)| *how != Fidelity::Exact)
        .map(|(part, _)| part)
        .collect();
    if !rough.is_empty() {
        out["faceted"] = json!(rough);
        out["note"] = json!(
            "These parts have surfaces, such as threads and gear flanks, that STEP gets as flat facets."
        );
    }
    Ok(out)
}

/// `document.export {path, to, part?, version?, set?}` after a save panel,
/// which has already asked about replacing a file.
pub fn save(app: &Service, args: &Value) -> Result<Value> {
    let (path, _, scene) = wanted(app, args)?;
    let to = resolve(app, None, required(args, "to")?)?;
    write(&path, &scene, args, to, true)
}

/// What Astra asks about a model.
pub struct Ask<'a> {
    pub app: &'a Service,
    pub path: &'a Path,
    pub args: &'a Value,
}

impl Ask<'_> {
    fn scene(&self) -> Result<Arc<Scene>> {
        Ok(scene(self.app, self.path, &read(self.path)?, self.args)?.1)
    }

    pub fn check(&self) -> Result<Value> {
        let scene = self.scene()?;
        let mut out = scene.analysis()?.0;
        // Twenty places of a bad part say no more than five.
        for print in out["prints"].as_array_mut().into_iter().flatten() {
            for list in ["overhangs", "thin"] {
                if let Some(list) = print[list].as_array_mut() {
                    list.truncate(5);
                }
            }
        }
        out["params"] = (scene.model.params.iter())
            .map(|p| (p.name.clone(), json!(p.value)))
            .collect::<Map<_, _>>()
            .into();
        Ok(out)
    }

    pub fn export(&self, to: PathBuf) -> Result<Value> {
        let scene = self.scene()?;
        write(
            self.path,
            &scene,
            self.args,
            to,
            self.args["replace"] == true,
        )
    }

    /// A PNG of the whole model or of the part that `at` names.
    pub fn picture(&self, at: Option<&Location>) -> Result<Vec<u8>> {
        let scene = self.scene()?;
        let place = match at.map(|at| &at.place) {
            Some(address::Place::Solid(solid)) => solid.clone(),
            None | Some(address::Place::Whole) => Default::default(),
            _ => bail!("Use part=ID or view=iso with a 3D model."),
        };
        let only = match &place.part {
            Some(part) => Some(scene.model.part(part)?),
            None => None,
        };
        let mut views: Vec<String> = match &self.args["views"] {
            Value::Null => vec![],
            views => serde_json::from_value(views.clone()).context("Expected views as a list.")?,
        };
        if views.is_empty() {
            views = match place.view {
                Some(view) => vec![view],
                None => {
                    let last = if scene.model.parts.len() > 1 && only.is_none() {
                        "exploded"
                    } else {
                        "overhangs"
                    };
                    ["iso", "front", "right", "top", "section y", last]
                        .map(String::from)
                        .to_vec()
                }
            };
        }
        let middle = scene.middle();
        let shots = (views.iter())
            .map(|view| match view.as_str() {
                "overhangs" => {
                    let camera = Camera::parse("30,-25").expect("a camera");
                    let mut shot = Shot::new("overhangs and thin walls, from below", camera);
                    let marks = (scene.prints().into_iter().zip(&scene.built).enumerate())
                        .filter(|(i, _)| only.is_none_or(|only| only == *i))
                        .map(|(_, (print, b))| {
                            print.map_or_else(|| vec![0; b.mesh.triangles.len()], |p| p.marks)
                        });
                    shot.paint = Paint::Marks(marks.collect());
                    Ok(shot)
                }
                view => Shot::parse(view, middle).with_context(|| {
                    format!(
                        "Unknown view {view:?}. Use {}, \"az,el\", \"section x=5\", exploded or overhangs.",
                        Camera::NAMES.join(", ")
                    )
                }),
            })
            .collect::<Result<Vec<_>>>()?;
        let side = if shots.len() == 1 { 900 } else { 480 };
        picture::sheet(&scene.items(only), &shots, side)?.png()
    }
}
