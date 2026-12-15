<#
.SYNOPSIS
    Packages the Likha VS Code extension into an installable .vsix archive with zero npm/vsce dependencies.
.EXAMPLE
    powershell -ExecutionPolicy Bypass -File scripts\package-vsix.ps1
    code --install-extension dist\likha-lang-1.5.0.vsix
#>
[CmdletBinding()]
param(
    [string]$OutputDir = "dist"
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

$RepoRoot = Split-Path -Parent $PSScriptRoot
$ExtDir = Join-Path $RepoRoot "editors\vscode-likha"
$PkgPath = Join-Path $ExtDir "package.json"

if (-not (Test-Path $PkgPath)) {
    throw "Could not find package.json at '$PkgPath'."
}

$Pkg = Get-Content -Path $PkgPath -Raw -Encoding UTF8 | ConvertFrom-Json
$Name = $Pkg.name
$Version = $Pkg.version
$Publisher = $Pkg.publisher
$DisplayName = $Pkg.displayName
$Description = $Pkg.description

$OutDirFull = if ([System.IO.Path]::IsPathRooted($OutputDir)) {
    $OutputDir
} else {
    Join-Path $RepoRoot $OutputDir
}

if (-not (Test-Path $OutDirFull)) {
    New-Item -ItemType Directory -Path $OutDirFull -Force | Out-Null
}

$VsixPath = Join-Path $OutDirFull "$Name-$Version.vsix"
if (Test-Path $VsixPath) {
    Remove-Item -Path $VsixPath -Force
}

Add-Type -AssemblyName System.IO.Compression
Add-Type -AssemblyName System.IO.Compression.FileSystem

function Add-TextEntry {
    param(
        [System.IO.Compression.ZipArchive]$Archive,
        [string]$EntryName,
        [string]$Text
    )
    $entry = $Archive.CreateEntry($EntryName, [System.IO.Compression.CompressionLevel]::Optimal)
    $stream = $entry.Open()
    try {
        $bytes = [System.Text.Encoding]::UTF8.GetBytes($Text)
        $stream.Write($bytes, 0, $bytes.Length)
    } finally {
        $stream.Dispose()
    }
}

$EscDesc = [System.Security.SecurityElement]::Escape($Description)
$EscDisplay = [System.Security.SecurityElement]::Escape($DisplayName)

$ContentTypesXml = @"
<?xml version="1.0" encoding="utf-8"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension=".json" ContentType="application/json"/>
  <Default Extension=".js" ContentType="application/javascript"/>
  <Default Extension=".md" ContentType="text/markdown"/>
  <Default Extension=".vsixmanifest" ContentType="text/xml"/>
  <Default Extension=".xml" ContentType="text/xml"/>
</Types>
"@

$VsixManifestXml = @"
<?xml version="1.0" encoding="utf-8"?>
<PackageManifest Version="2.0.0" xmlns="http://schemas.microsoft.com/developer/vsx-schema/2011" xmlns:d="http://schemas.microsoft.com/developer/vsx-schema-design/2011">
  <Metadata>
    <Identity Language="en-US" Id="$Name" Version="$Version" Publisher="$Publisher"/>
    <DisplayName>$EscDisplay</DisplayName>
    <Description xml:space="preserve">$EscDesc</Description>
    <Tags>likha,programming-language,lsp,debugger,formatter</Tags>
    <Categories>Programming Languages,Snippets,Linters,Formatters,Debuggers</Categories>
  </Metadata>
  <Installation>
    <InstallationTarget Id="Microsoft.VisualStudio.Code"/>
  </Installation>
  <Dependencies/>
  <Assets>
    <Asset Type="Microsoft.VisualStudio.Code.Manifest" Path="extension/package.json" Addressable="true"/>
    <Asset Type="Microsoft.VisualStudio.Services.Content.Details" Path="extension/README.md" Addressable="true"/>
  </Assets>
</PackageManifest>
"@

$FilesToInclude = @(
    "package.json",
    "extension.js",
    "language-configuration.json",
    "README.md",
    "syntaxes\likha.tmLanguage.json",
    "snippets\likha.json"
)

$FileStream = [System.IO.File]::Open($VsixPath, [System.IO.FileMode]::Create)
try {
    $Archive = New-Object System.IO.Compression.ZipArchive($FileStream, [System.IO.Compression.ZipArchiveMode]::Create, $false)
    try {
        Add-TextEntry -Archive $Archive -EntryName "[Content_Types].xml" -Text $ContentTypesXml
        Add-TextEntry -Archive $Archive -EntryName "extension.vsixmanifest" -Text $VsixManifestXml

        foreach ($rel in $FilesToInclude) {
            $src = Join-Path $ExtDir $rel
            if (-not (Test-Path $src)) {
                throw "Missing extension file: $src"
            }
            $entryName = "extension/" + ($rel -replace '\\', '/')
            $entry = $Archive.CreateEntry($entryName, [System.IO.Compression.CompressionLevel]::Optimal)
            $entryStream = $entry.Open()
            try {
                $bytes = [System.IO.File]::ReadAllBytes($src)
                $entryStream.Write($bytes, 0, $bytes.Length)
            } finally {
                $entryStream.Dispose()
            }
        }
    } finally {
        $Archive.Dispose()
    }
} finally {
    $FileStream.Dispose()
}

Write-Host "Packaged VSIX: $VsixPath" -ForegroundColor Green
Write-Host "Install in VS Code with:"
Write-Host "  code --install-extension `"$VsixPath`""
