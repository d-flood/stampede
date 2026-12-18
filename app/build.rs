fn main() {
    println!("cargo:rerun-if-changed=../web/package.json");
    let release = "../crates/stampede/src/release.rs";
    println!("cargo:rerun-if-changed={release}");
    let source = std::fs::read_to_string(release).unwrap();
    for name in ["SIGNING", "RECOVERY"] {
        let prefix = format!("const {name}: &str = \"");
        let value = source
            .lines()
            .find_map(|line| line.strip_prefix(&prefix))
            .unwrap();
        println!(
            "cargo:rustc-env={name}={}",
            value.strip_suffix("\";").unwrap()
        );
    }
    let package: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string("../web/package.json").unwrap()).unwrap();
    println!(
        "cargo:rustc-env=WORK_VERSION={}",
        package["version"].as_str().unwrap()
    );
}
