param([string]$Vendor = 'v2/vendor/viiper-release')
$ErrorActionPreference = 'Stop'
$expected = '813509c17016934e0ed9349c4ff03ab1ad8ba23503aa8c3a9c1b4120f4abdd7f'
$url = 'https://github.com/Alia5/VIIPER/releases/download/v0.10.1/viiper-windows-amd64.exe'
New-Item -ItemType Directory -Force -Path $Vendor | Out-Null
$out = Join-Path $Vendor 'viiper.exe'
if ((Test-Path -LiteralPath $out -PathType Leaf) -and ((Get-FileHash -LiteralPath $out -Algorithm SHA256).Hash -ieq $expected)) {
    Write-Host 'Verified cached official VIIPER v0.10.1 (driver excluded)'
    exit 0
}
$tmp = Join-Path $Vendor ('viiper.download.' + [Guid]::NewGuid().ToString('N'))
try {
    Invoke-WebRequest -Uri $url -OutFile $tmp -TimeoutSec 120
    if ((Get-FileHash -LiteralPath $tmp -Algorithm SHA256).Hash -ine $expected) {
        throw 'Official VIIPER SHA-256 mismatch'
    }
    Move-Item -LiteralPath $tmp -Destination $out -Force
    Write-Host "Verified official VIIPER v0.10.1: $((Get-Item -LiteralPath $out).Length) bytes"
} finally {
    if (Test-Path -LiteralPath $tmp) { Remove-Item -LiteralPath $tmp -Force }
}
