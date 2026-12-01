param(
    [string]$ExePath = "src\EfootballBot\bin\Release\net10.0-windows10.0.22621.0\win-x64\EfootballBot.exe",
    [string]$OutDir = "artifacts\ui-baseline"
)

$ErrorActionPreference = "Stop"
if (-not (Test-Path $ExePath)) {
    Write-Host "未找到可执行文件：$ExePath，请先执行 Release 构建。"
    exit 1
}

New-Item -ItemType Directory -Force $OutDir | Out-Null
Add-Type -AssemblyName System.Drawing
Add-Type -AssemblyName System.Windows.Forms

$themes = @("Obsidian", "Silver", "Violet", "Emerald", "Crimson")
$pages = @("home", "game", "settings:important", "network:0", "logs", "about")

foreach ($theme in $themes) {
    foreach ($page in $pages) {
        $safePage = $page.Replace(":", "_")
        $proc = Start-Process -FilePath $ExePath -ArgumentList "--page $page --theme $theme" -PassThru
        Start-Sleep -Seconds 3
        if (-not $proc.HasExited) {
            $bounds = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
            $bmp = New-Object System.Drawing.Bitmap $bounds.Width, $bounds.Height
            $g = [System.Drawing.Graphics]::FromImage($bmp)
            $g.CopyFromScreen($bounds.Location, [System.Drawing.Point]::Empty, $bounds.Size)
            $file = Join-Path $OutDir "${theme}_${safePage}.png"
            $bmp.Save($file, [System.Drawing.Imaging.ImageFormat]::Png)
            $g.Dispose()
            $bmp.Dispose()
            $proc.Kill()
            $proc.WaitForExit(2000) | Out-Null
            Write-Host "已截取：$file"
        }
    }
}
