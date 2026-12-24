[CmdletBinding()]
param(
    [string]$Arch = '',
    [string]$BinaryPath = '',
    [string]$FfmpegBinDir = ''
)

$ErrorActionPreference = 'Stop'

$RepoRoot = Split-Path -Parent (Split-Path -Parent $MyInvocation.MyCommand.Path)
$FullVersion = ([System.IO.File]::ReadAllText((Join-Path $RepoRoot 'VERSION'))).Trim()
$Parts = $FullVersion.Split('.')
if ($Parts.Count -lt 3) {
    throw "Invalid VERSION format: '$FullVersion'"
}
$DisplayVersion = ($Parts[0..2] -join '.')

if ([string]::IsNullOrWhiteSpace($Arch)) {
    $osArch = [System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture.ToString().ToLowerInvariant()
    switch ($osArch) {
        'arm64' { $Arch = 'arm64' }
        'x64'   { $Arch = 'x86_64' }
        default {
            if ($env:PROCESSOR_ARCHITECTURE -eq 'ARM64') {
                $Arch = 'arm64'
            } else {
                $Arch = 'x86_64'
            }
        }
    }
}

if ([string]::IsNullOrWhiteSpace($BinaryPath)) {
    $BinaryPath = Join-Path $RepoRoot 'target\release\8mblocal.exe'
}
if (-not (Test-Path -LiteralPath $BinaryPath)) {
    throw "Release binary not found at $BinaryPath. Build it first with: cargo build --release --locked --bin 8mblocal"
}

$PkgName = "8mblocal-v$DisplayVersion-windows-$Arch"
$DistDir = Join-Path $RepoRoot 'dist'
$StageDir = Join-Path $DistDir "stage\$PkgName"
$ZipPath = Join-Path $DistDir "$PkgName.zip"
$ShaPath = "$ZipPath.sha256"

if (Test-Path -LiteralPath $StageDir) {
    Remove-Item -LiteralPath $StageDir -Recurse -Force
}
New-Item -ItemType Directory -Path $StageDir -Force | Out-Null
New-Item -ItemType Directory -Path $DistDir -Force | Out-Null

Copy-Item -LiteralPath $BinaryPath -Destination (Join-Path $StageDir '8mblocal.exe') -Force
Copy-Item -LiteralPath (Join-Path $RepoRoot 'LICENSE') -Destination (Join-Path $StageDir 'LICENSE') -Force
Copy-Item -LiteralPath (Join-Path $RepoRoot 'README.md') -Destination (Join-Path $StageDir 'README.md') -Force

if (-not [string]::IsNullOrWhiteSpace($FfmpegBinDir)) {
    foreach ($tool in @('ffmpeg.exe', 'ffprobe.exe')) {
        $toolPath = Join-Path $FfmpegBinDir $tool
        if (Test-Path -LiteralPath $toolPath) {
            Copy-Item -LiteralPath $toolPath -Destination (Join-Path $StageDir $tool) -Force
        }
    }
}

if (Test-Path -LiteralPath $ZipPath) {
    Remove-Item -LiteralPath $ZipPath -Force
}
Compress-Archive -Path $StageDir -DestinationPath $ZipPath -Force

$Hash = (Get-FileHash -LiteralPath $ZipPath -Algorithm SHA256).Hash.ToLowerInvariant()
$ZipFileName = [System.IO.Path]::GetFileName($ZipPath)
[System.IO.File]::WriteAllText($ShaPath, "$Hash  $ZipFileName`n", [System.Text.Encoding]::ASCII)

Write-Output "Created: $ZipPath"
Write-Output "SHA256:  $Hash"
