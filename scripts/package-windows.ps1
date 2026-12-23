# Rustman — Portable Windows Packaging Script
# Builds the release binary (if not skipped) and bundles it into dist/rustman-<version>-windows-x64.zip.

param(
    [switch]$SkipBuild
)

$ErrorActionPreference = "Stop"

$RepoRoot = Split-Path -Parent $PSScriptRoot
Push-Location $RepoRoot
try {
    $CargoToml = Get-Content -Path (Join-Path $RepoRoot "Cargo.toml") -Raw
    if ($CargoToml -match '(?m)^version\s*=\s*"([^"]+)"') {
        $Version = $Matches[1]
    } else {
        $Version = "0.1.0"
    }

    if (-not $SkipBuild) {
        Write-Host "Building Rustman release binary..." -ForegroundColor Cyan
        cargo build --release -p app-ui
        if ($LASTEXITCODE -ne 0) {
            throw "Release build failed with exit code $LASTEXITCODE"
        }
    }

    $SourceExe = Join-Path $RepoRoot "target\release\app-ui.exe"
    if (-not (Test-Path $SourceExe)) {
        throw "Release executable not found at $SourceExe. Run without -SkipBuild first."
    }

    $DistDir = Join-Path $RepoRoot "dist"
    $StageDir = Join-Path $DistDir "rustman-v$Version-windows-x64"
    $ZipPath = "$StageDir.zip"

    if (Test-Path $StageDir) { Remove-Item -Recurse -Force $StageDir }
    if (Test-Path $ZipPath) { Remove-Item -Force $ZipPath }
    New-Item -ItemType Directory -Force -Path $StageDir | Out-Null

    Copy-Item -Path $SourceExe -Destination (Join-Path $StageDir "rustman.exe")
    Copy-Item -Path (Join-Path $RepoRoot "USER_GUIDE.md") -Destination (Join-Path $StageDir "USER_GUIDE.md")
    Copy-Item -Path (Join-Path $RepoRoot "README.md") -Destination (Join-Path $StageDir "README.md")

    Compress-Archive -Path "$StageDir\*" -DestinationPath $ZipPath -CompressionLevel Optimal
    Remove-Item -Recurse -Force $StageDir

    $ExeSizeMB = [Math]::Round((Get-Item $SourceExe).Length / 1MB, 2)
    $ZipSizeMB = [Math]::Round((Get-Item $ZipPath).Length / 1MB, 2)
    Write-Host "Packaged successfully:" -ForegroundColor Green
    Write-Host "  Binary : $SourceExe ($ExeSizeMB MB)"
    Write-Host "  Archive: $ZipPath ($ZipSizeMB MB)"
}
finally {
    Pop-Location
}
