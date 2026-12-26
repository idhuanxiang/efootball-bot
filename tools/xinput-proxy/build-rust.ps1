# Build both production Rust DLLs from one locked source tree. Nothing is installed into a game.
param([Parameter(Mandatory=$true)][string]$OutputDir)
$ErrorActionPreference = 'Stop'
$here = Split-Path -Parent $MyInvocation.MyCommand.Path
$repo = (Resolve-Path -LiteralPath (Join-Path $here '../..')).Path
$manifest = Join-Path $repo 'rust/Cargo.toml'
$target = Join-Path $repo 'rust/target'
$Out = New-Item -ItemType Directory -Path $OutputDir -Force
$OutputDir = $Out.FullName
# rustc cdylib exports all no_mangle symbols, including DllMain at reserved ordinals.
# Link one Rust archive twice with the same explicit export lists as the C reference.
$gcc = if ($env:EFB_PROXY_GCC) { $env:EFB_PROXY_GCC } else { (Get-Command gcc -ErrorAction Stop).Source }
$triple = 'x86_64-pc-windows-gnu'
cargo rustc --locked --release --manifest-path $manifest --target-dir $target --target $triple -p xinput-proxy --lib --crate-type staticlib
if ($LASTEXITCODE) { throw 'Rust static library build failed' }
$archive = Join-Path $target "$triple/release/libxinput_proxy.a"
foreach ($variant in '1_3','1_4') {
    $dll = Join-Path $OutputDir "xinput$variant.dll"
    & $gcc -shared -s -static-libgcc -o $dll (Join-Path $here "xinput$variant.def") $archive -lkernel32 -lntdll -luserenv -lws2_32 -ldbghelp -lsynchronization -lkernel32
    if ($LASTEXITCODE) { throw "Rust DLL link failed: $variant" }
    & (Join-Path $here 'verify-dll.ps1') -Path $dll
    if ($LASTEXITCODE -ne 0) { throw "DLL ordinal check failed: $dll" }
    $bytes = [IO.File]::ReadAllBytes($dll)
    if ($bytes.Length -gt 2097152 -or $bytes.Length -lt 64 -or $bytes[0] -ne 77 -or $bytes[1] -ne 90) {
        throw "PE size/signature is incompatible with proxy ownership checks: $dll"
    }
    $ascii = [Text.Encoding]::ASCII.GetString($bytes)
    $wide = [Text.Encoding]::Unicode.GetString($bytes)
    foreach ($marker in 'xinput_proxy.ini','EfootballBot-Intl.Pad.v1') {
        # UTF-16 may start at an odd byte offset, so check both alignments.
        $wideOdd = [Text.Encoding]::Unicode.GetString($bytes, 1, $bytes.Length - 1)
        if (-not ($ascii.Contains($marker) -or $wide.Contains($marker) -or $wideOdd.Contains($marker))) {
            throw "Missing ownership/ABI marker $marker in $dll"
        }
    }
    if (-not $ascii.Contains('EFOOTBALL_BOT_PROXY_RUST_V2') -or -not $ascii.Contains('EFOOTBALL_BOT_PROXY_V2')) { throw "Missing current ABI telemetry marker: $dll" }
    Write-Host ("Rust proxy " + $variant + " SHA256=" + (Get-FileHash -LiteralPath $dll -Algorithm SHA256).Hash)
}
if ((Get-FileHash -LiteralPath (Join-Path $OutputDir 'xinput1_3.dll')).Hash -eq
    (Get-FileHash -LiteralPath (Join-Path $OutputDir 'xinput1_4.dll')).Hash) {
    throw 'Both proxy variants unexpectedly produced identical binaries'
}
