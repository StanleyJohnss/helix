use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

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
    let mut constants = Vec::new();
    for path in &sources {
        let base = out.join(path.file_name().unwrap());
        let object = base.with_extension("o");
        outputs[path.to_str().unwrap()] = serde_json::json!({
            "object":object, "swift-dependencies":base.with_extension("swiftdeps"),
            "dependencies":base.with_extension("d"), "const-values":base.with_extension("swiftconstvalues"),
        });
        constants.push(base.with_extension("swiftconstvalues"));
        objects.push(object);
    }
    fs::write(&map_path, serde_json::to_vec(&outputs)?)?;

    // Shortcuts reads an app's actions from a file in its bundle. The compiler
    // writes the literals of these types out, and Xcode's processor collects them.
    let protocols = out.join("protocols.json");
    fs::write(
        &protocols,
        r#"["AppIntent","AppEntity","EntityQuery","AppEnum","DynamicOptionsProvider"]"#,
    )?;

    let target = match env::var("CARGO_CFG_TARGET_ARCH").unwrap().as_str() {
        "aarch64" => "arm64-apple-macosx14.4",
        "x86_64" => "x86_64-apple-macosx14.4",
        arch => panic!("Unsupported Mac architecture {arch}"),
    };
    // Keep the four-worker ceiling and honor a smaller Cargo job count.
    let jobs = env::var("NUM_JOBS")
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(4)
        .clamp(1, 4);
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
            &jobs.to_string(),
            "-emit-const-values",
            "-Xfrontend",
            "-const-gather-protocols-file",
            "-Xfrontend",
        ])
        .arg(&protocols)
        .arg("-output-file-map")
        .arg(map_path);
    if env::var_os("CARGO_FEATURE_FIXTURE").is_some() {
        compiler.args(["-D", "HELIX_UI_TESTING"]);
    }
    if env::var("PROFILE").as_deref() == Ok("release") {
        compiler.arg("-O");
    }
    let mut compilation = compiler.args(&sources).spawn()?;
    // Shortcuts needs the Xcode build number. Look it up while Swift compiles.
    let lookup = Command::new("xcrun")
        .args(["xcodebuild", "-version"])
        .output();
    let status = compilation.wait()?;
    assert!(status.success(), "Could not compile the Helix interface");
    let output = lookup?;
    let version = String::from_utf8_lossy(&output.stdout);
    let xcode = version.split_whitespace().last().unwrap_or("0");
    actions(&out, target, xcode, &sources, &constants)?;
    // Link the objects directly to retain hardened library validation with ad hoc signatures.
    println!("cargo::rustc-link-arg-bin=Helix=-Wl,-rpath,/usr/lib/swift");
    println!("cargo::rustc-link-arg-bin=Helix=-mmacosx-version-min=14.4");
    for object in objects {
        println!("cargo::rustc-link-arg-bin=Helix={}", object.display());
    }
    Ok(())
}

/// Describe the Shortcuts actions for `package.py`, next to the built programs.
fn actions(
    out: &Path,
    target: &str,
    xcode: &str,
    sources: &[PathBuf],
    constants: &[PathBuf],
) -> std::io::Result<()> {
    let list = |name: &str, paths: &[PathBuf]| {
        let file = out.join(name);
        let text: Vec<_> = paths.iter().map(|p| p.display().to_string()).collect();
        fs::write(&file, text.join("\n")).map(|()| file)
    };
    let xcrun = |args: &[&str]| -> std::io::Result<String> {
        let output = Command::new("xcrun").args(args).output()?;
        assert!(output.status.success(), "xcrun {} failed", args.join(" "));
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
    };
    let compiler = PathBuf::from(xcrun(&["--find", "swiftc"])?);
    let toolchain = compiler.ancestors().nth(3).unwrap();
    // OUT_DIR is somewhere below <target>/<profile>/build. How deep depends on Cargo.
    let build = out.ancestors().find(|path| path.ends_with("build"));
    let folder = build.unwrap().with_file_name("HelixActions");
    if folder.exists() {
        fs::remove_dir_all(&folder)?;
    }
    fs::create_dir_all(&folder)?;
    let result = Command::new("xcrun")
        .args(["appintentsmetadataprocessor", "--force"])
        .args(["--compile-time-extraction", "--deployment-aware-processing"])
        .args(["--module-name", "HelixUI", "--platform-family", "macOS"])
        .args(["--deployment-target", "14.4", "--target-triple", target])
        .args(["--bundle-identifier", "org.helix.desktop"])
        .args(["--xcode-version", xcode])
        .args(["--sdk-root", &xcrun(&["--show-sdk-path"])?])
        .arg("--toolchain-dir")
        .arg(toolchain)
        .arg("--source-file-list")
        .arg(list("sources.txt", sources)?)
        .arg("--swift-const-vals-list")
        .arg(list("constants.txt", constants)?)
        .arg("--output")
        .arg(&folder)
        .output()?;
    // The app works without its actions, so a Mac without this Xcode tool still builds it.
    if !result.status.success() || !folder.join("Metadata.appintents").is_dir() {
        let text = String::from_utf8_lossy(&result.stderr);
        let reason = text.lines().last().unwrap_or("no details");
        println!("cargo::warning=Helix is built without its Shortcuts actions: {reason}");
        fs::remove_dir_all(&folder)?;
    }
    Ok(())
}
