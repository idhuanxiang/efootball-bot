//! Release-only EBDP1 generator. Tests and post-generation validation use the
//! actual V2 client decoder; the desktop runtime is not changed.
#[path = "../../../src-tauri/src/delta_patch.rs"]
mod delta_patch;
mod gear;
mod writer;

use std::path::PathBuf;

fn main() {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.len() != 3 {
        eprintln!("Usage: v2-patchgen <old-exe> <new-exe> <patch-output>");
        std::process::exit(2);
    }
    let [old, new, patch] = std::array::from_fn(|i| PathBuf::from(&args[i]));
    let start = std::time::Instant::now();
    match writer::create_verified(&old, &new, &patch) {
        Ok((patch_bytes, new_bytes)) => println!(
            "PATCH OK: {} — {}，elapsed {}ms",
            patch.display(),
            delta_patch::describe(patch_bytes, new_bytes),
            start.elapsed().as_millis()
        ),
        Err(e) => {
            eprintln!("PATCH FAIL: {e}");
            std::process::exit(1);
        }
    }
}
