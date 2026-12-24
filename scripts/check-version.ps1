[CmdletBinding()]
param(
    [string]$RepositoryRoot
)

$ErrorActionPreference = 'Stop'
if ([string]::IsNullOrWhiteSpace($RepositoryRoot)) {
    $RepositoryRoot = Split-Path -Parent (Split-Path -Parent $MyInvocation.MyCommand.Path)
}
$Root = [System.IO.Path]::GetFullPath((Resolve-Path -LiteralPath $RepositoryRoot).Path)
$Failures = New-Object System.Collections.Generic.List[string]

function Join-RepoPath {
    param([string[]]$Parts)
    $path = $Root
    foreach ($part in $Parts) {
        $path = Join-Path $path $part
    }
    return $path
}

function Fail([string]$message) {
    $Failures.Add($message) | Out-Null
}

$versionPath = Join-RepoPath @('VERSION')
if (-not (Test-Path -LiteralPath $versionPath)) {
    throw "VERSION is missing: $versionPath"
}
$FullVersion = ([System.IO.File]::ReadAllText($versionPath)).Trim()
$match = [regex]::Match($FullVersion, '^(?<a>[0-9]+)\.(?<b>[0-9]+)\.(?<c>[0-9]+)\.(?<d>[0-9]+)$')
if (-not $match.Success) {
    Fail "VERSION is not a full four-part numeric version: '$FullVersion'"
} else {
    foreach ($name in @('a','b','c','d')) {
        $component = 0
        if (-not [int]::TryParse($match.Groups[$name].Value, [ref]$component) -or $component -gt 65535) {
            Fail "VERSION component '$name' is outside 0..65535."
        }
    }
}
if ($FullVersion) {
    $Parts = $FullVersion.Split('.')
    $DisplayVersion = ($Parts[0..2] -join '.')
}

$cargoToml = Join-RepoPath @('Cargo.toml')
if (-not (Test-Path -LiteralPath $cargoToml)) {
    Fail 'Root Cargo.toml is missing.'
} else {
    $cargoText = [System.IO.File]::ReadAllText($cargoToml)
    if ($cargoText -notmatch ('(?m)^version\s*=\s*"' + [regex]::Escape($DisplayVersion) + '"\s*$')) {
        Fail "Root Cargo.toml workspace version does not match $DisplayVersion."
    }
}

foreach ($member in @(@('crates', 'core', 'Cargo.toml'), @('crates', 'app', 'Cargo.toml'))) {
    $memberPath = Join-RepoPath $member
    if (-not (Test-Path -LiteralPath $memberPath)) {
        Fail ("Missing member manifest: " + ($member -join '/'))
    } else {
        $memberText = [System.IO.File]::ReadAllText($memberPath)
        if ($memberText -notmatch '(?m)^version\.workspace\s*=\s*true\s*$') {
            Fail (($member -join '/') + ' must inherit version.workspace = true.')
        }
    }
}

$androidGradle = Join-RepoPath @('android', 'app', 'build.gradle.kts')
if (Test-Path -LiteralPath $androidGradle) {
    $androidText = [IO.File]::ReadAllText($androidGradle)
    $expectedAndroidCode = ([int64]$Parts[0] * 1000000) + ([int64]$Parts[1] * 10000) + ([int64]$Parts[2] * 100) + [int64]$Parts[3]
    if ($androidText -notmatch ('(?m)^\s*versionCode\s*=\s*' + $expectedAndroidCode + '\s*$')) {
        Fail "Android versionCode does not match VERSION: expected $expectedAndroidCode."
    }
    if ($androidText -notmatch ('(?m)^\s*versionName\s*=\s*"' + [regex]::Escape($DisplayVersion) + '"\s*$')) {
        Fail "Android versionName does not match VERSION: expected $DisplayVersion."
    }
    $androidEngine = Join-RepoPath @('android', 'app', 'src', 'main', 'java', 'com', 'jms1717', 'eightmblocal', 'compression', 'CompressionEngine.kt')
    if (Test-Path -LiteralPath $androidEngine) {
        $engineText = [System.IO.File]::ReadAllText($androidEngine)
        if ($engineText -notmatch ('\.put\("version",\s*"' + [regex]::Escape($DisplayVersion) + '"\)')) {
            Fail 'Android diagnostic version does not match VERSION.'
        }
    }
}

$workflowRoot = Join-RepoPath @('.github', 'workflows')
if (Test-Path -LiteralPath $workflowRoot) {
    foreach ($file in Get-ChildItem -LiteralPath $workflowRoot -Recurse -File -Include *.yml,*.yaml) {
        $text = [System.IO.File]::ReadAllText($file.FullName)
        if ($text -match '(?m)^\s*APP_VERSION\s*=\s*[0-9]+(?:\.[0-9]+){0,3}\s*$') {
            Fail ("Workflow contains a hardcoded active APP_VERSION: " + $file.FullName)
        }
        if ($text -match 'BUILD_VERSION\s*:\s*[0-9]+') {
            Fail ("Workflow contains a hardcoded active BUILD_VERSION: " + $file.FullName)
        }
    }
}

if ($Failures.Count -gt 0) {
    $message = 'VERSION_CHECK_FAILED' + [Environment]::NewLine + ' - ' + ($Failures -join ([Environment]::NewLine + ' - '))
    Write-Error $message
    exit 1
}
Write-Output ("VERSION_CHECK_PASSED=" + $FullVersion)
Write-Output ("VERSION_DISPLAY=" + $DisplayVersion)
