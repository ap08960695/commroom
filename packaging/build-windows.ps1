# Portable Windows zip: dist\commroom_<version>_windows_x86_64.zip (commroom.exe + license files). Unsigned.
# Run ON Windows (PowerShell 5+) with rustup's MSVC toolchain and the Visual Studio C++ Build Tools:
#   rustup target add x86_64-pc-windows-msvc        (default target of the MSVC toolchain)
#   powershell -ExecutionPolicy Bypass -File packaging\build-windows.ps1
# Cross-building from Linux would instead need target x86_64-pc-windows-gnu plus mingw-w64; not used here.
# NOT RUN YET: written on a Linux host without a Windows target. See LANE-REPORT-pkg.md for known gaps.
$ErrorActionPreference = 'Stop'
$Root = Split-Path -Parent $PSScriptRoot
$Version = $null; $inPkg = $false
foreach ($l in Get-Content (Join-Path $Root 'Cargo.toml')) {          # [workspace.package] version, as common.sh
  if ($l -match '^\[workspace\.package\]') { $inPkg = $true; continue }
  if ($l -match '^\[') { $inPkg = $false }
  if ($inPkg -and $l -match '^version\s*=\s*"([^"]+)"') { $Version = $Matches[1]; break }
}
if (-not $Version) { throw 'version not found' }
$Dist = Join-Path $Root 'dist'; New-Item -ItemType Directory -Force $Dist | Out-Null

# Remap build-host paths so panic messages in the binary carry none (as common.sh).
$sys = (& rustc --print sysroot).Trim()
$cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE '.cargo' }
# CARGO_ENCODED_RUSTFLAGS (0x1f-separated) keeps paths with spaces (C:\Users\First Last) in one flag.
$env:CARGO_ENCODED_RUSTFLAGS = @("--remap-path-prefix=$cargoHome=/cargo", "--remap-path-prefix=$Root=/src", "--remap-path-prefix=$sys=/rust") -join [char]0x1f
Push-Location $Root
try { & cargo build --offline --release -p commroom; if ($LASTEXITCODE) { throw "cargo build failed ($LASTEXITCODE)" } }
finally { Pop-Location }

$Out = "commroom_${Version}_windows_x86_64.zip"
$Stage = Join-Path ([IO.Path]::GetTempPath()) ("commroom-" + [guid]::NewGuid())
$App = Join-Path $Stage 'Commroom'
try {
  New-Item -ItemType Directory -Force $App | Out-Null
  Copy-Item (Join-Path $Root 'target\release\commroom.exe') (Join-Path $App 'Commroom.exe')
  Copy-Item (Join-Path $Root 'LICENSE') (Join-Path $App 'LICENSE.txt')
  Copy-Item (Join-Path $Root 'THIRD_PARTY_NOTICES.md') $App
  $Zip = Join-Path $Dist $Out
  if (Test-Path $Zip) { Remove-Item $Zip }
  Compress-Archive -Path $App -DestinationPath $Zip
} finally { Remove-Item -Recurse -Force $Stage -ErrorAction SilentlyContinue }

# Replace this file's line in SHA256SUMS (same "hash  name" format as sha256sum; LF endings).
$Sums = Join-Path $Dist 'SHA256SUMS'
$hash = (Get-FileHash -Algorithm SHA256 $Zip).Hash.ToLower()
$lines = @(); if (Test-Path $Sums) { $lines = @(Get-Content $Sums | Where-Object { $_ -notmatch " $([regex]::Escape($Out))$" }) }
$lines += "$hash  $Out"
[IO.File]::WriteAllText($Sums, (($lines -join "`n") + "`n"))
Write-Output $Zip
