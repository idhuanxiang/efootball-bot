# V2 Rust differential patch generator

EBDP1 is unchanged. Only the offline release generator migrated from C# to Rust;
the existing consumer implementation and full-download fallback remain the same.
The fixed table is captured from .NET 10's seeded Random(0x5EED).NextInt64(),
so the legacy baseline preserves chunk boundaries, candidate ordering and SHA-256.
The default second pass samples bounded old-file anchors and scans only INSERT
ranges for byte-verified matches. It replaces profitable ranges with COPY
operations without changing EBDP1. If refinement is not smaller, the exact
legacy baseline is written instead.

From the repository root:

```sh
cargo test --locked --manifest-path v2/Cargo.toml -p v2-patchgen
cargo run --locked --manifest-path v2/Cargo.toml -p v2-patchgen --release -- OLD.exe NEW.exe PATCH.bin
```

The generator refuses to overwrite an existing output file. It validates the
generated patch with the existing V2 client decoder, and checks the reconstructed
bytes match the new input before reporting success. A failed release delta step
continues to use the full-package fallback.

The previous C# implementation remains available in the repository history
and as a compatibility reference at src/EfootballBot/Core/System/DeltaPatch.cs.
Optional C# diagnostics such as tools/pingfind are not part of V2 CI or releases;
their SDK pin is scoped to that tool (run from its directory).
