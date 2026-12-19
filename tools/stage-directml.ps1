param([string]$Vendor=(Join-Path $PSScriptRoot '../v2/vendor'))
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
Add-Type -AssemblyName System.IO.Compression.FileSystem
$Vendor=(Resolve-Path -LiteralPath $Vendor).Path
function CopyPackage($id,$ver,$sha,$members) {
  $p=[IO.Path]::GetTempFileName()
  try {
    Invoke-WebRequest "https://api.nuget.org/v3-flatcontainer/$id/$ver/$id.$ver.nupkg" -OutFile $p -TimeoutSec 120
    if ((Get-FileHash -LiteralPath $p -Algorithm SHA256).Hash -ne $sha) { throw "NuGet checksum mismatch: $id" }
    $z=[IO.Compression.ZipFile]::OpenRead($p)
    try { foreach($k in $members.Keys) {
      $e=$z.GetEntry($k)
      if($null -eq $e -or $e.Length -eq 0){throw "Missing NuGet resource: $k"}
      [IO.Compression.ZipFileExtensions]::ExtractToFile($e,(Join-Path $Vendor $members[$k]),$true)
    } } finally { $z.Dispose() }
  } finally { Remove-Item -LiteralPath $p }
}
CopyPackage 'microsoft.ml.onnxruntime.directml' '1.24.4' '57E9F11B73437BEF7A309496135D4C1F96B1A8E9DDBA60013FA27BFC1D788681' @{
  'runtimes/win-x64/native/onnxruntime.dll'='onnxruntime.dll'
  'runtimes/win-x64/native/onnxruntime_providers_shared.dll'='onnxruntime_providers_shared.dll'
  'LICENSE'='ONNXRuntime-LICENSE.txt'
  'ThirdPartyNotices.txt'='ONNXRuntime-ThirdPartyNotices.txt'
}
CopyPackage 'microsoft.ai.directml' '1.15.4' '4E7CB7DDCE8CF837A7A75DC029209B520CA0101470FCDF275C1F49736A3615B9' @{
  'bin/x64-win/DirectML.dll'='DirectML.dll'
  'LICENSE.txt'='DirectML-LICENSE.txt'
  'ThirdPartyNotices.txt'='DirectML-ThirdPartyNotices.txt'
}
