fn main() {
    cc::Build::new()
        .file("src/native.m")
        .flag("-fobjc-arc")
        .flag("-fblocks")
        .compile("helix_probe");
    println!("cargo:rerun-if-changed=src/native.m");
    println!("cargo:rustc-link-lib=framework=WebKit");
    println!("cargo:rustc-link-lib=framework=AppKit");
}
