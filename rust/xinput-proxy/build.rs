use std::env;
use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-env-changed=XINPUT_PROXY_VARIANT");
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let variant = env::var("XINPUT_PROXY_VARIANT").unwrap_or_else(|_| "1_3".to_string());
    let def_name = match variant.as_str() {
        "1_3" => "xinput1_3.def",
        "1_4" => "xinput1_4.def",
        _ => panic!("Unknown XINPUT_PROXY_VARIANT: {variant}"),
    };
    let def_path = manifest_dir
        .join("..")
        .join("..")
        .join("tools")
        .join("xinput-proxy")
        .join(def_name);
    println!("cargo:rerun-if-changed={}", def_path.display());
    assert!(def_path.is_file(), "missing .def file: {}", def_path.display());
    let def_str = def_path.to_string_lossy().replace('\\', "/");

    let target_env = env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if target_env == "msvc" {
        println!("cargo:rustc-cdylib-link-arg=/DEF:{def_str}");
    } else {
        println!("cargo:rustc-cdylib-link-arg={def_str}");
    }
}
