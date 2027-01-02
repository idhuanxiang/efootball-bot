# V2 Rust differential patch generator

The release generator produces EBDP2 patches using bsdiff4 and bzip2 via
qbsdiff. Each patch is independently applied by the production client decoder;
the reconstructed bytes must match the new executable before reporting success.

From the repository root:

    cargo test --locked --manifest-path v2/Cargo.toml -p v2-patchgen
    cargo run --locked --manifest-path v2/Cargo.toml -p v2-patchgen --release -- OLD.exe NEW.exe PATCH.ebdp2

The generator refuses to overwrite existing output files. Releases build direct
patches from up to three previous versions. Missing or invalid patches fall back
to the SHA-256-verified full package. Historical release assets are unchanged.
