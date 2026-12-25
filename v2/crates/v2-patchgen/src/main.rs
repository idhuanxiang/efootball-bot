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
    let use_v2 = patch
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("ebdp2"));
    let start = std::time::Instant::now();
    let result = if use_v2 {
        writer::create_verified_v2(&old, &new, &patch)
    } else {
        writer::create_verified(&old, &new, &patch)
    };
    match result {
        Ok((patch_bytes, new_bytes)) => println!(
            "PATCH OK ({}): {} — {}，elapsed {}ms",
            if use_v2 { "EBDP2" } else { "EBDP1" },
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
