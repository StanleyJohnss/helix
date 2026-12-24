use std::{env, fs, path::PathBuf, process::Command};

fn main() -> std::io::Result<()> {
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let ui = PathBuf::from("../macos");
    let mut sources = Vec::new();
    for file in [
        "Transport.swift",
        "System/Services.swift",
        "System/WakeProtocol.swift",
    ] {
        let path = ui.join(file);
        println!("cargo::rerun-if-changed={}", path.display());
        sources.push(path);
    }
    for directory in [
        "UI",
        "Settings",
        "Artifacts",
        "Planner",
        "Browser",
        "Workspace",
    ] {
        let path = ui.join(directory);
        println!("cargo::rerun-if-changed={}", path.display());
        for entry in fs::read_dir(path)? {
            let path = entry?.path();
            if path.extension().is_some_and(|ext| ext == "swift") {
                sources.push(path);
            }
        }
    }
    sources.sort();

    // Swift's driver tracks the declarations each source file uses. A stable file
    // map lets it reuse unaffected objects across Cargo build script invocations.
    let map_path = out.join("outputs.json");
    let mut outputs = serde_json::json!({"":{"swift-dependencies":out.join("HelixUI.swiftdeps")}});
    let mut objects = Vec::new();
    for path in &sources {
        let base = out.join(path.file_name().unwrap());
        let object = base.with_extension("o");
        outputs[path.to_str().unwrap()] = serde_json::json!({
            "object":object, "swift-dependencies":base.with_extension("swiftdeps"),
            "dependencies":base.with_extension("d"),
        });
        objects.push(object);
    }
    fs::write(&map_path, serde_json::to_vec(&outputs)?)?;

    let target = match env::var("CARGO_CFG_TARGET_ARCH").unwrap().as_str() {
        "aarch64" => "arm64-apple-macosx14.4",
        "x86_64" => "x86_64-apple-macosx14.4",
        arch => panic!("Unsupported Mac architecture {arch}"),
    };
    let mut compiler = Command::new("xcrun");
    compiler
        .args([
            "swiftc",
            "-target",
            target,
            "-swift-version",
            "5",
            "-parse-as-library",
            "-emit-object",
            "-module-name",
            "HelixUI",
            "-incremental",
            "-enable-batch-mode",
            "-j",
            "4",
            "-output-file-map",
        ])
        .arg(map_path);
    if env::var_os("CARGO_FEATURE_FIXTURE").is_some() {
        compiler.args(["-D", "HELIX_UI_TESTING"]);
    }
    if env::var("PROFILE").as_deref() == Ok("release") {
        compiler.arg("-O");
    }
    let status = compiler.args(sources).status()?;
    assert!(status.success(), "Could not compile the Helix interface");
    // Link the objects directly to retain hardened library validation with ad hoc signatures.
    println!("cargo::rustc-link-arg-bin=Helix=-Wl,-rpath,/usr/lib/swift");
    println!("cargo::rustc-link-arg-bin=Helix=-mmacosx-version-min=14.4");
    for object in objects {
        println!("cargo::rustc-link-arg-bin=Helix={}", object.display());
    }
    Ok(())
}
