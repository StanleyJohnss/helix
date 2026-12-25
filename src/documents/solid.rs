//! 3D models: geometry for the viewer, checks, pictures and exports. Meshes
//! reach the viewer as files in the document's folder, named by their contents,
//! so a slider that changes one part loads one part.
use super::*;
use helix_cad::{
    Built, Cache, Model,
    analyze::{self, Limits},
    export::{self, Bed, Fidelity},
    import,
    motion::{self, World},
    picture::{self, Camera, Paint, Shot},
    shade::Shaded,
    stress,
};
use serde_json::Map;
use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    sync::atomic::{AtomicU64, Ordering},
};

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
    files: Mutex<Kept>,
    world: Mutex<Option<World>>,
    /// Counts simulations as they are asked for, so a slow start cannot
    /// replace a newer one.
    starts: AtomicU64,
}

/// Mesh files that must stay on disk.
#[derive(Default)]
struct Kept {
    /// What the newest replies named.
    replies: VecDeque<HashSet<String>>,
    /// What requests at work have named so far, and how many of them.
    busy: HashMap<String, usize>,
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

/// Errors are shown by their outermost words, so the reason goes into those.
fn whole<T>(result: Result<T>) -> Result<T> {
    result.map_err(|error| anyhow::anyhow!("{error:#}"))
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
            let scene = Arc::new(whole(Scene::build(path, bytes, &set, &entry.cache))?);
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
        // Named first: another request may be clearing the folder right now.
        if self.names.insert(name.clone()) {
            *(self.entry.files.lock().busy.entry(name.clone())).or_default() += 1;
        }
        let file = self.folder.join(&name);
        if !file.exists() {
            store::write_private(&file, bytes)?;
        }
        Ok(name)
    }

    /// Lets go of the files that only older replies named.
    fn done(self) -> PathBuf {
        let mut kept = self.entry.files.lock();
        kept.replies.push_front(self.names.clone());
        kept.replies.truncate(REPLIES);
        for file in fs::read_dir(&self.folder).into_iter().flatten().flatten() {
            let name = file.file_name();
            let name = name.to_string_lossy();
            // Files still being written have other names.
            let ours = name.len() == 32 && name.bytes().all(|b| b.is_ascii_hexdigit());
            let used =
                kept.busy.contains_key(&*name) || kept.replies.iter().any(|k| k.contains(&*name));
            if ours && !used {
                let _ = fs::remove_file(file.path());
            }
        }
        drop(kept);
        self.folder.clone()
    }
}

impl Drop for Files<'_> {
    fn drop(&mut self) {
        let mut kept = self.entry.files.lock();
        for name in &self.names {
            if let Some(count) = kept.busy.get_mut(name) {
                *count -= 1;
                if *count == 0 {
                    kept.busy.remove(name);
                }
            }
        }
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

/// `document.export {path, to, part?, version?, set?, replace?}` after a save
/// panel, which has asked about replacing a file unless `replace` is false.
pub fn save(app: &Service, args: &Value) -> Result<Value> {
    let (path, _, scene) = wanted(app, args)?;
    let to = resolve(app, None, required(args, "to")?)?;
    write(&path, &scene, args, to, args["replace"] != false)
}

fn triple(args: &Value, name: &str) -> Result<[f64; 3]> {
    serde_json::from_value(args[name].clone())
        .with_context(|| format!("Expected {name} as [x, y, z]."))
}

impl Scene {
    fn meshes(&self) -> Vec<helix_cad::Mesh> {
        self.built.iter().map(|b| b.mesh.clone()).collect()
    }

    /// The case that `case` names or counts, the first one by default.
    fn case(&self, case: &Value) -> Result<usize> {
        let cases = &self.model.stress;
        let known = || {
            let names: Vec<_> = cases.iter().map(|c| c.name.as_str()).collect();
            format!(
                "Unknown stress case {case}. The model has: {}.",
                names.join(", ")
            )
        };
        ensure!(
            !cases.is_empty(),
            "The model has no stress case. Add simulation.stress with what is fixed and the loads."
        );
        match case {
            Value::Null => Some(0),
            Value::String(name) => cases.iter().position(|c| c.name == *name),
            _ => (case.as_u64().map(|i| i as usize)).filter(|i| *i < cases.len()),
        }
        .with_context(known)
    }

    fn estimate(&self, case: usize) -> Result<stress::Estimate> {
        let case = &self.model.stress[case];
        let part = &self.model.parts[case.part];
        whole(stress::estimate(
            &self.built[case.part].mesh,
            &part.material,
            part.infill,
            case,
        ))
    }
}

fn model_part(scene: &Scene, case: usize) -> usize {
    scene.model.stress[case].part
}

fn brief(scene: &Scene, case: usize, found: &stress::Estimate) -> Value {
    let case = &scene.model.stress[case];
    json!({"case":case.name,"part":scene.model.parts[case.part].id,"safety":found.safety,
        "peak":{"stress":found.peak.stress,"at":found.peak.at,"face":found.peak.face},
        "deflection":found.deflection,"deflection_at":found.deflection_at,
        "load":found.load,"cell":found.cell,"warnings":found.warnings,
        "milliseconds":found.milliseconds})
}

/// `document.stress {path, case?, set?}`: a mesh that carries the stress and
/// how far each point moves.
pub fn strain(app: &Service, args: &Value) -> Result<Value> {
    let (path, entry, scene) = wanted(app, args)?;
    let case = scene.case(&args["case"])?;
    let found = scene.estimate(case)?;
    let extra: Vec<_> = (found.stress.iter().zip(&found.moved))
        .map(|(stress, moved)| [*stress, moved[0] as f32, moved[1] as f32, moved[2] as f32])
        .collect();
    let packed = Shaded::new(&found.mesh).pack(&found.mesh, Some(&extra));
    let mut files = Files::new(app, &path, &entry);
    let mut out = brief(&scene, case, &found);
    out["file"] = json!(files.add(&packed)?);
    out["folder"] = json!(files.done());
    Ok(out)
}

/// `document.motion {path, op, ...}`: `start` builds the simulation, `step`
/// moves on by `seconds` with the hand at `to`, `push`, `grab` and `release`
/// act on it. The file is read only at the start, so a step stays cheap.
pub fn motion(app: &Service, args: &Value) -> Result<Value> {
    let op = required(args, "op")?;
    if op == "start" {
        let path = existing(app, None, required(args, "path")?)?;
        let entry = app.documents.solids.entry(&store::path_id(&path));
        let turn = entry.starts.fetch_add(1, Ordering::SeqCst) + 1;
        let (_, _, scene) = wanted(app, args)?;
        let meshes = scene.meshes();
        let world = whole(World::new(&scene.model, &meshes))?;
        let steady = motion::stability(&scene.model, &meshes).ok();
        let mut out = seen(&world);
        out["notes"] = json!(world.notes);
        out["stability"] = json!(steady);
        let mut kept = entry.world.lock();
        ensure!(
            entry.starts.load(Ordering::SeqCst) == turn,
            "The simulation was started again meanwhile."
        );
        *kept = Some(world);
        return Ok(out);
    }
    let path = existing(app, None, required(args, "path")?)?;
    let entry = app.documents.solids.entry(&store::path_id(&path));
    let mut kept = entry.world.lock();
    let world = kept.as_mut().context("Start the simulation first.")?;
    let part = || -> Result<usize> {
        // The viewer counts parts as `document.solid` lists them.
        Ok(args["part"].as_u64().context("Expected a part number")? as usize)
    };
    match op {
        "step" => {
            if !args["to"].is_null() {
                world.drag(triple(args, "to")?);
            }
            // A viewer that was away does not owe the whole pause.
            let seconds = args["seconds"].as_f64().unwrap_or(0.0).clamp(0.0, 0.25);
            world.step(seconds);
        }
        "push" => {
            let (part, way) = (part()?, triple(args, "direction")?);
            // As if tapped: 0.3 m/s for what is loose.
            let much = 0.3 * world.mass(part)?;
            world.push(part, triple(args, "at")?, way.map(|c| c * much))?;
        }
        "grab" => world.grab(part()?, triple(args, "at")?)?,
        "release" => world.release(),
        _ => bail!("Unknown motion op {op}. Use start, step, push, grab or release."),
    }
    Ok(seen(world))
}

fn seen(world: &World) -> Value {
    json!({"poses":world.poses(),"values":world.values(),"moving":world.moving(),"time":world.time()})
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

    /// Every stress case or the named one, whether it stands, and where moving
    /// parts end up.
    pub fn simulate(&self) -> Result<Value> {
        let scene = self.scene()?;
        let model = &scene.model;
        let cases = match &self.args["case"] {
            Value::Null => (0..model.stress.len()).collect(),
            case => vec![scene.case(case)?],
        };
        let stress = (cases.into_iter())
            .map(|case| {
                // One case that cannot be solved leaves the others.
                let found = match scene.estimate(case) {
                    Ok(found) => found,
                    Err(error) => {
                        let case = &model.stress[case];
                        return json!({"case":case.name,"part":model.parts[case.part].id,
                            "error":error.to_string()});
                    }
                };
                let mut out = brief(&scene, case, &found);
                out.as_object_mut()
                    .expect("an object")
                    .remove("milliseconds");
                out
            })
            .collect::<Vec<_>>();
        let mut out = json!({"stress":stress,
            "note":"Linear estimates. Below a safety factor of 2 change the shape or the material."});
        if !self.args["case"].is_null() {
            return Ok(out);
        }
        let meshes = scene.meshes();
        match motion::stability(model, &meshes) {
            Ok(steady) => {
                out["stability"] = json!({"mass_kg":steady.mass,"center":steady.center,
                    "margin_mm":steady.margin,"tips_at_degrees":steady.angle,"toward":steady.toward,
                    "impulse_ns":steady.impulse});
            }
            Err(error) => out["stability"] = json!({"error":format!("{error:#}")}),
        }
        let mut world = match World::new(model, &meshes) {
            Ok(world) => world,
            Err(error) => {
                out["motion"] = json!({"error":format!("{error:#}")});
                return Ok(out);
            }
        };
        let start = world.poses();
        let seconds = (self.args["seconds"].as_f64())
            .unwrap_or(model.motion.seconds)
            .clamp(0.0, 20.0);
        let began = std::time::Instant::now();
        while world.time() < seconds - 1e-6 && began.elapsed().as_secs() < 20 {
            world.step(0.05_f64.min(seconds - world.time()));
        }
        let moved: Map<_, _> = (model
            .parts
            .iter()
            .zip(start.iter().zip(world.poses()))
            .enumerate())
        .filter_map(|(i, (part, (a, b)))| {
            let middle = scene.built[i].mesh.bounds().center();
            let (a, b) = (a.point(middle), b.point(middle));
            let far = helix_cad::mesh::norm(helix_cad::mesh::sub(a, b));
            (far > 0.05).then(|| (part.id.clone(), json!({"by_mm":far,"center":b})))
        })
        .collect();
        let joints: Map<_, _> = (model.joints.iter().zip(world.values()))
            .map(|(joint, value)| (joint.id.clone(), json!(value)))
            .collect();
        out["motion"] = json!({"seconds":world.time(),"moved":moved,"joints":joints,
            "moving":world.moving(),"notes":world.notes});
        Ok(out)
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
                view if view == "stress" || view.starts_with("stress ") => {
                    let name = view.strip_prefix("stress ").map(|name| json!(name.trim()));
                    let case = scene.case(&name.unwrap_or(Value::Null))?;
                    let part = model_part(&scene, case);
                    if let Some(only) = only {
                        ensure!(
                            only == part,
                            "Stress case {} loads part={}, not part={}.",
                            scene.model.stress[case].name,
                            scene.model.parts[part].id,
                            scene.model.parts[only].id
                        );
                    }
                    let found = scene.estimate(case)?;
                    // The surface has extra vertices, but the first ones are the part's own.
                    let values = (scene.built.iter().enumerate())
                        .filter(|(i, _)| only.is_none_or(|only| only == *i))
                        .map(|(i, b)| {
                            let count = b.mesh.positions.len();
                            if i == part { found.stress[..count].to_vec() } else { vec![0.0; count] }
                        })
                        .collect();
                    let title = format!(
                        "stress {}: {:.1} MPa, safety {:.1}",
                        scene.model.stress[case].name, found.peak.stress, found.safety
                    );
                    let mut shot = Shot::new(&title, Camera::parse("iso").expect("a camera"));
                    shot.paint = Paint::Heat { values, max: found.peak.stress, unit: "MPa".into() };
                    Ok(shot)
                }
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
                        "Unknown view {view:?}. Use {}, \"az,el\", \"section x=5\", exploded, overhangs or stress.",
                        Camera::NAMES.join(", ")
                    )
                }),
            })
            .collect::<Result<Vec<_>>>()?;
        let side = if shots.len() == 1 { 900 } else { 480 };
        picture::sheet(&scene.items(only), &shots, side)?.png()
    }
}
