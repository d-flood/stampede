fn main() {
    println!("cargo:rerun-if-changed=windows.manifest");
    if std::env::var("TARGET").is_ok_and(|target| target.ends_with("windows-msvc")) {
        let manifest = std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("windows.manifest");
        println!("cargo:rustc-link-arg-bin=stampede=/MANIFEST:EMBED");
        println!("cargo:rustc-link-arg-bin=stampede=/MANIFESTINPUT:{}", manifest.display());
    }
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=STAMPEDE_BUILD_ROOT");
    if let Ok(root) = std::env::var("STAMPEDE_BUILD_ROOT") {
        println!("cargo:rustc-env=STAMPEDE_BUILD_ROOT={root}");
    }
    if std::env::var("PROFILE").as_deref() == Ok("release") {
        println!("cargo:rerun-if-changed=../../web/build");
    }
    println!("cargo:rerun-if-env-changed=STAMPEDE_BUILD_ID");
    let build = std::env::var("STAMPEDE_BUILD_ID").unwrap_or_else(|_| std::env::var("CARGO_PKG_VERSION").unwrap());
    println!("cargo:rustc-env=STAMPEDE_BUILD_ID={build}");
    println!("cargo:rerun-if-env-changed=STAMPEDE_RELEASE");
    println!("cargo:rustc-env=STAMPEDE_RELEASE={}", std::env::var("STAMPEDE_RELEASE").unwrap_or_default());
    println!("cargo:rerun-if-env-changed=STAMPEDE_COMMIT");
    println!("cargo:rustc-env=STAMPEDE_COMMIT={}", std::env::var("STAMPEDE_COMMIT").unwrap_or_default());
}
