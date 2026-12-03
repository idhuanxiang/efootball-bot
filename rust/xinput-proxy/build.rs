use std::env;
use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-env-changed=XINPUT_PROXY_VARIANT");
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let variant = env::var("XINPUT_PROXY_VARIANT").unwrap_or_else(|_| "1_3".to_string());
    let def_name = if variant == "1_4" {
        "xinput1_4.def"
    } else {
        "xinput1_3.def"
    };
    let def_path = manifest_dir
        .join("..")
        .join("..")
        .join("tools")
        .join("xinput-proxy")
        .join(def_name);
    assert!(def_path.is_file(), "missing .def file: {}", def_path.display());
    let def_str = def_path.to_string_lossy().replace('\\', "/");

    let target_env = env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if target_env == "msvc" {
        println!("cargo:rustc-cdylib-link-arg=/DEF:{def_str}");
    } else {
        println!("cargo:rustc-cdylib-link-arg={def_str}");
    }
}
