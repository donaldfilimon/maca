# Package the maca release artifact for Windows, matching the self-update
# convention (src/selfupdate.rs pick_asset / extract_zip_binary):
#   maca-<target>.zip          exactly one regular file, maca.exe, at the root
#   maca-<target>.zip.sha256   "<lowercase hex>  maca-<target>.zip"
#
#   pwsh scripts/package-release.ps1 [-Target <triple>]   default: this host
#
# NOT YET RUN on a Windows host (no Windows machine or CI runner has been
# available); statically reviewed only.
[CmdletBinding()]
param(
    [string]$Target = ""
)

$ErrorActionPreference = "Stop"
Set-Location (Join-Path $PSScriptRoot "..")

$meta = cargo metadata --no-deps --format-version 1 | ConvertFrom-Json
$Version = $meta.packages[0].version

$HostTriple = ((rustc -vV | Select-String '^host: ').Line -replace '^host: ', '').Trim()
if (-not $Target) { $Target = $HostTriple }

# Like package-release.sh: a binary is only ever labelled with the triple
# cargo built it for, and the host linker cannot link another OS.
if ($Target -notlike "*-pc-windows-msvc") {
    Write-Error "target $Target is not a Windows target; build it on that OS"
    exit 1
}
$BinSrc = "target/release/maca.exe"
if ($Target -eq $HostTriple) {
    Write-Host "Building maca v$Version for $Target..."
    cargo build --release --locked
} else {
    Write-Host "Cross-building maca v$Version for $Target on $HostTriple..."
    cargo build --release --locked --target $Target
    $BinSrc = "target/$Target/release/maca.exe"
}
if ($LASTEXITCODE -ne 0) { Write-Error "cargo build failed"; exit 1 }
if (-not (Test-Path -LiteralPath $BinSrc -PathType Leaf)) {
    Write-Error "$BinSrc not found"
    exit 1
}

$DistDir = "target/dist"
$StageDir = "target/release-stage"
New-Item -ItemType Directory -Force -Path $DistDir | Out-Null
if (Test-Path $StageDir) { Remove-Item -Recurse -Force $StageDir }
New-Item -ItemType Directory -Force -Path $StageDir | Out-Null
Copy-Item -LiteralPath $BinSrc -Destination (Join-Path $StageDir "maca.exe")

$ArchiveName = "maca-$Target.zip"
$Archive = Join-Path $DistDir $ArchiveName
if (Test-Path $Archive) { Remove-Item -Force $Archive }
Write-Host "Creating $Archive..."
# One file named explicitly, so the archive root holds only maca.exe.
Compress-Archive -LiteralPath (Join-Path $StageDir "maca.exe") -DestinationPath $Archive

# sha256sum format; WriteAllText writes UTF-8 without a BOM.
$Hash = (Get-FileHash -Algorithm SHA256 -LiteralPath $Archive).Hash.ToLowerInvariant()
[System.IO.File]::WriteAllText(
    (Join-Path (Resolve-Path $DistDir) "$ArchiveName.sha256"),
    "$Hash  $ArchiveName`n")

Remove-Item -Recurse -Force $StageDir
Write-Host "Release packaging complete:"
Get-ChildItem $DistDir | Format-Table Name, Length
