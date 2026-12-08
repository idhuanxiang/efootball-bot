# SimdPaddle OCR helper

The v2 app uses this private .NET 10 process for the same CPU OCR as the C
edition: Sdcb.SimdPaddleOCR 2.0.0 (Apache-2.0), FP32 PP-OCRv6 Small/Tiny, no direction classification. It consumes padded or tightly-packed screenshot data through
anonymous local pipes (the Rust adapter packs rows). No screenshots are written
to disk or sent over a network. The existing RapidV6 backend remains the fallback.
Both model tiers are shared with the C edition; missing Tiny files fall back to Small.

For a local Windows bundle, from the repository root:

```powershell
dotnet publish v2/tools/SimdPaddleWorker -c Release -r win-x64 --self-contained -p:PublishSingleFile=true -p:IncludeNativeLibrariesForSelfExtract=true -p:EnableCompressionInSingleFile=true -o v2/target/simd-worker
$env:EFOOTBALL_SIMD_WORKER_SOURCE = (Resolve-Path v2/target/simd-worker/SimdPaddleWorker.exe).Path
```

Keep that variable set while running the existing v2 portable or installer build.
The helper is staged into both bundles. The host only launches the packaged
helper that matches the build's digest; an ordinary Cargo build without it uses
RapidV6. Users of the bundled helper do not need a system .NET installation.

The bundle carries the Sdcb Apache-2.0 license and the Microsoft .NET runtime
license and third-party notices in `simd-paddle/licenses`.
