//! Release-only EBDP2 generator. Validate each patch with the production decoder.
#[path = "../../../src-tauri/src/delta_patch.rs"]
mod delta_patch;
mod writer;

use std::path::PathBuf;

fn main() {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.len() != 3 {
        eprintln!("Usage: v2-patchgen <old-exe> <new-exe> <patch-output>");
        std::process::exit(2);
    }
    let [old, new, patch] = std::array::from_fn(|i| PathBuf::from(&args[i]));
    if !patch
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("ebdp2"))
    {
        eprintln!("PATCH FAIL: output must use the .ebdp2 extension");
        std::process::exit(2);
    }
    let start = std::time::Instant::now();
    let result = writer::create_verified_v2(&old, &new, &patch);
    match result {
        Ok((patch_bytes, new_bytes)) => println!(
            "PATCH OK (EBDP2): {} — {}，elapsed {}ms",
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
