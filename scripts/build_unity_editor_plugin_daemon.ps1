#!/usr/bin/env pwsh
param(
  [ValidateSet("Debug", "Release")]
  [string]$Profile = "Release"
)

$ErrorActionPreference = "Stop"

$repoRoot = Split-Path -Parent $PSScriptRoot
Set-Location $repoRoot

$targetDir = Join-Path $repoRoot "repo-ref/UnityAssetHero/Tools~/win-x64"
New-Item -ItemType Directory -Force -Path $targetDir | Out-Null

$cargoProfileArgs = @()
if ($Profile -eq "Release") {
  $cargoProfileArgs += "--release"
}

Write-Host "Building unity-asset-search-daemon ($Profile)..."
$metadata = cargo metadata --manifest-path tools/search/Cargo.toml --no-deps --format-version 1 | ConvertFrom-Json
if ($LASTEXITCODE -ne 0 -or !$metadata.target_directory) { throw "Cannot locate the search build directory" }
cargo build --manifest-path tools/search/Cargo.toml -p unity-asset-search-daemon @cargoProfileArgs
if ($LASTEXITCODE -ne 0) { throw "Search daemon build failed" }

$exeName = "unity-asset-search-daemon.exe"
$builtExe = Join-Path $metadata.target_directory "$($Profile.ToLowerInvariant())/$exeName"
if (!(Test-Path $builtExe)) {
  throw "Built binary not found: $builtExe"
}

$destExe = Join-Path $targetDir $exeName
Copy-Item -Force $builtExe $destExe
Write-Host "Copied: $builtExe -> $destExe"
