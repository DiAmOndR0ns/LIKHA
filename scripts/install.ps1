# Likha Programming Language — Windows SDK Installer
# Usage (PowerShell):
#   irm https://raw.githubusercontent.com/DiAmOndR0ns/LIKHA/main/scripts/install.ps1 | iex
#
# Optional environment overrides:
#   $env:LIKHA_VERSION = "v2.0.0"             # default: latest release
#   $env:LIKHA_HOME    = "$HOME\.likha"       # default: $HOME\.likha
#   $env:LIKHA_REPO    = "DiAmOndR0ns/LIKHA"  # default: DiAmOndR0ns/LIKHA

$ErrorActionPreference = "Stop"

$Repo      = if ($env:LIKHA_REPO)    { $env:LIKHA_REPO }    else { "DiAmOndR0ns/LIKHA" }
$Version   = if ($env:LIKHA_VERSION) { $env:LIKHA_VERSION } else { "latest" }
$LikhaHome = if ($env:LIKHA_HOME)    { $env:LIKHA_HOME }    else { Join-Path $HOME ".likha" }
$BinDir    = Join-Path $LikhaHome "bin"
$AssetName = "likha-x86_64-windows-msvc.zip"

Write-Host "Installing Likha SDK..." -ForegroundColor Cyan

if ($Version -eq "latest") {
    $DownloadUrl = "https://github.com/$Repo/releases/latest/download/$AssetName"
} else {
    if (-not $Version.StartsWith("v")) { $Version = "v$Version" }
    $DownloadUrl = "https://github.com/$Repo/releases/download/$Version/$AssetName"
}

New-Item -ItemType Directory -Force -Path $BinDir | Out-Null

$TempDir = Join-Path ([System.IO.Path]::GetTempPath()) ("likha-install-" + [System.Guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Force -Path $TempDir | Out-Null
$ZipPath = Join-Path $TempDir $AssetName

try {
    Write-Host "Downloading $DownloadUrl ..." -ForegroundColor Gray
    Invoke-WebRequest -Uri $DownloadUrl -OutFile $ZipPath -UseBasicParsing

    Write-Host "Extracting to $LikhaHome ..." -ForegroundColor Gray
    Expand-Archive -Path $ZipPath -DestinationPath $TempDir -Force

    $ExeSource = Join-Path $TempDir "likha.exe"
    if (-not (Test-Path $ExeSource)) {
        throw "Downloaded archive did not contain likha.exe."
    }

    Copy-Item -Path $ExeSource -Destination (Join-Path $BinDir "likha.exe") -Force
    $LspSource = Join-Path $TempDir "likha-lsp.exe"
    if (Test-Path $LspSource) {
        Copy-Item -Path $LspSource -Destination (Join-Path $BinDir "likha-lsp.exe") -Force
    }
    foreach ($Doc in @("README.md", "LANGUAGE_SPEC.md", "ARCHITECTURE.md", "CHANGELOG.md")) {
        $DocSrc = Join-Path $TempDir $Doc
        if (Test-Path $DocSrc) {
            Copy-Item -Path $DocSrc -Destination (Join-Path $LikhaHome $Doc) -Force
        }
    }
} finally {
    if (Test-Path $TempDir) {
        Remove-Item -Path $TempDir -Recurse -Force -ErrorAction SilentlyContinue
    }
}

# Add %USERPROFILE%\.likha\bin to User PATH if not already present.
$UserPath = [Environment]::GetEnvironmentVariable("Path", "User")
$PathEntries = if ($UserPath) { $UserPath -split ";" | Where-Object { $_ -ne "" } } else { @() }
if (-not ($PathEntries | Where-Object { $_.TrimEnd("\") -ieq $BinDir.TrimEnd("\") })) {
    $NewPath = ($PathEntries + $BinDir) -join ";"
    [Environment]::SetEnvironmentVariable("Path", $NewPath, "User")
    Write-Host "Added '$BinDir' to your User PATH." -ForegroundColor Green
}

# Also update current session PATH so `likha` works immediately.
if (-not (($env:Path -split ";") | Where-Object { $_.TrimEnd("\") -ieq $BinDir.TrimEnd("\") })) {
    $env:Path = "$BinDir;$env:Path"
}

$InstalledExe = Join-Path $BinDir "likha.exe"
$InstalledVersion = & $InstalledExe --version
Write-Host ""
Write-Host "Successfully installed $InstalledVersion to $InstalledExe" -ForegroundColor Green
Write-Host "Restart your terminal if 'likha' is not recognized in other windows." -ForegroundColor Yellow
Write-Host "Get started: likha init my-api" -ForegroundColor Cyan
