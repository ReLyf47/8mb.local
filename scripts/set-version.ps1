[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [string]$Version,
    [string]$RepositoryRoot
)

$ErrorActionPreference = 'Stop'

if ([string]::IsNullOrWhiteSpace($RepositoryRoot)) {
    $RepositoryRoot = Split-Path -Parent (Split-Path -Parent $MyInvocation.MyCommand.Path)
}
$Root = [System.IO.Path]::GetFullPath((Resolve-Path -LiteralPath $RepositoryRoot).Path)
$FullVersion = $Version.Trim()

function Join-RepoPath {
    param([string[]]$Parts)
    $path = $Root
    foreach ($part in $Parts) {
        $path = Join-Path $path $part
    }
    return $path
}

$match = [regex]::Match($FullVersion, '^(?<a>[0-9]+)\.(?<b>[0-9]+)\.(?<c>[0-9]+)\.(?<d>[0-9]+)$')
if (-not $match.Success) {
    throw "Version '$Version' is invalid. Use four numeric components such as 144.0.1.0."
}

$Parts = @($match.Groups['a'].Value, $match.Groups['b'].Value, $match.Groups['c'].Value, $match.Groups['d'].Value)
foreach ($part in $Parts) {
    $number = 0
    if (-not [int]::TryParse($part, [ref]$number) -or $number -gt 65535) {
        throw "Version '$Version' contains a component outside 0..65535."
    }
}
$DisplayVersion = ($Parts[0..2] -join '.')
$Utf8NoBom = New-Object System.Text.UTF8Encoding -ArgumentList $false
$Changed = New-Object System.Collections.Generic.List[string]

function Write-GeneratedText {
    param([string]$Path, [string]$Content)
    $old = $null
    if (Test-Path -LiteralPath $Path) {
        $old = [System.IO.File]::ReadAllText($Path)
    }
    if ($old -ne $Content) {
        [System.IO.File]::WriteAllText($Path, $Content, $Utf8NoBom)
        $Changed.Add($Path) | Out-Null
    }
}

function Update-Text {
    param([string]$Path, [scriptblock]$Transform)
    if (-not (Test-Path -LiteralPath $Path)) {
        return
    }
    $old = [System.IO.File]::ReadAllText($Path)
    $new = & $Transform $old
    if ($new -ne $old) {
        [System.IO.File]::WriteAllText($Path, $new, $Utf8NoBom)
        $Changed.Add($Path) | Out-Null
    }
}

Write-GeneratedText (Join-RepoPath @('VERSION')) ($FullVersion + [Environment]::NewLine)

Update-Text (Join-RepoPath @('Cargo.toml')) {
    param($text)
    [regex]::Replace($text, '(?m)^(version\s*=\s*")[^"]+("\s*)$', { param($m) $m.Groups[1].Value + $DisplayVersion + $m.Groups[2].Value })
}

$androidGradle = Join-RepoPath @('android', 'app', 'build.gradle.kts')
if (Test-Path -LiteralPath $androidGradle -PathType Leaf) {
    $androidVersionCode = ([int64]$Parts[0] * 1000000) + ([int64]$Parts[1] * 10000) + ([int64]$Parts[2] * 100) + [int64]$Parts[3]
    if ($androidVersionCode -gt 2100000000) {
        throw "Version '$Version' produces Android versionCode $androidVersionCode, above the Play limit."
    }
    Update-Text $androidGradle {
        param($text)
        $result = [regex]::Replace($text, '(?m)^(\s*versionCode\s*=\s*)\d+', { param($m) $m.Groups[1].Value + $androidVersionCode })
        [regex]::Replace($result, '(?m)^(\s*versionName\s*=\s*")[^"]+("\s*)$', { param($m) $m.Groups[1].Value + $DisplayVersion + $m.Groups[2].Value })
    }
}

$androidEngine = Join-RepoPath @('android', 'app', 'src', 'main', 'java', 'com', 'jms1717', 'eightmblocal', 'compression', 'CompressionEngine.kt')
Update-Text $androidEngine {
    param($text)
    [regex]::Replace($text, '(?m)(\.put\("version",\s*")[^"]+("\))', { param($m) $m.Groups[1].Value + $DisplayVersion + $m.Groups[2].Value })
}

Write-Output ("VERSION_SET=" + $FullVersion)
Write-Output ("VERSION_DISPLAY=" + $DisplayVersion)
if ($Changed.Count -eq 0) {
    Write-Output 'CHANGED_FILES=none'
} else {
    Write-Output 'CHANGED_FILES='
    foreach ($path in $Changed) {
        Write-Output ("CHANGED: " + $path)
    }
}
