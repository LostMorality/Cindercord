<#
.SYNOPSIS
Builds the Cindercord Windows launcher and runtime DLL (x86_64) with the GNU
toolchain and copies them out under their release asset names.

.DESCRIPTION
1. Installs the stable-x86_64-pc-windows-gnu toolchain if it is missing.
2. Fills <BuildRoot>\wintools with dlltool.exe from that toolchain and as.exe
   from PATH. Git's MinGW dlltool writes raw-dylib import libraries its ld
   cannot link, so the toolchain's own dlltool has to come first on PATH.
3. Builds phoenix-loader and phoenix-inject in release mode into
   <BuildRoot>\target.
4. Copies the results to <BuildRoot>\out as Cindercord-windows-x86_64.exe and
   phoenix-windows-x86_64.dll, plus discord.json from web\.

Needs a MinGW gcc (for rquickjs, rusqlite and sunhook-sys) and as.exe on PATH,
for example from the WinLibs winget package; windres.exe on PATH adds the
version info and icon resources.

.EXAMPLE
pwsh scripts/build-win.ps1
#>
[CmdletBinding()]
param(
   # Defaults to the `build` folder next to the repository.
   [string] $BuildRoot
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

$toolchain = 'stable-x86_64-pc-windows-gnu'
$repo = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
if (-not $BuildRoot) { $BuildRoot = Join-Path (Split-Path $repo -Parent) 'build' }
New-Item -ItemType Directory -Force $BuildRoot | Out-Null
$BuildRoot = (Resolve-Path $BuildRoot).Path
$tools = Join-Path $BuildRoot 'wintools'
$target = Join-Path $BuildRoot 'target'
$out = Join-Path $BuildRoot 'out'

function Invoke-Native([string] $what, [scriptblock] $run) {
   & $run
   if ($LASTEXITCODE -ne 0) { throw "$what failed with exit code $LASTEXITCODE" }
}

if (-not (Get-Command rustup -ErrorAction SilentlyContinue)) { throw 'rustup is not on PATH; install it from https://rustup.rs' }
if (-not ((rustup toolchain list) -match "^$([regex]::Escape($toolchain))")) {
   Invoke-Native "Installing $toolchain" { rustup toolchain install $toolchain --profile minimal }
}

if (-not (Get-Command gcc.exe -ErrorAction SilentlyContinue) -and (Test-Path 'C:\Program Files\Git\mingw64\bin\gcc.exe')) {
   $env:PATH = "$env:PATH;C:\Program Files\Git\mingw64\bin"
}
if (-not (Get-Command gcc.exe -ErrorAction SilentlyContinue)) {
   throw 'No gcc.exe on PATH. Install a MinGW-w64 gcc, for example: winget install BrechtSanders.WinLibs.POSIX.UCRT'
}

New-Item -ItemType Directory -Force $tools | Out-Null
$dlltool = Join-Path $tools 'dlltool.exe'
if (-not (Test-Path $dlltool)) {
   $sysroot = rustup run $toolchain rustc --print sysroot
   if ($LASTEXITCODE -ne 0 -or -not $sysroot) { throw "rustc --print sysroot failed for $toolchain" }
   $sysroot = "$sysroot".Trim()
   $source = Join-Path $sysroot 'lib\rustlib\x86_64-pc-windows-gnu\bin\self-contained\dlltool.exe'
   if (-not (Test-Path $source)) { throw "No dlltool.exe in $toolchain at $source" }
   Copy-Item $source $dlltool
}
$as = Join-Path $tools 'as.exe'
if (-not (Test-Path $as)) {
   $found = Get-Command as.exe -ErrorAction SilentlyContinue
   if (-not $found) { throw 'No as.exe on PATH to copy into wintools; it comes with MinGW binutils' }
   Copy-Item $found.Source $as
}
if (-not (Get-Command windres.exe -ErrorAction SilentlyContinue)) {
   Write-Warning 'No windres.exe on PATH: the exe and DLL will have no version info or icon'
}

$env:PATH = "$tools;$env:PATH"
$env:CARGO_TARGET_DIR = $target
Push-Location $repo
try {
   Invoke-Native 'cargo build' { cargo "+$toolchain" build --release -p phoenix-loader -p phoenix-inject }
} finally {
   Pop-Location
}

$release = Join-Path $target 'release'
$dll = Join-Path $release 'phoenix.dll'
if (-not (Test-Path $dll)) { throw "The build left no $dll" }
# The launcher binary may be named after either crate or product; take the newest.
$exe = 'Cindercord.exe', 'phoenix-inject.exe' |
   ForEach-Object { Join-Path $release $_ } |
   Where-Object { Test-Path $_ } |
   Get-Item |
   Sort-Object LastWriteTimeUtc -Descending |
   Select-Object -First 1
if (-not $exe) { throw "The build left no launcher exe in $release" }

New-Item -ItemType Directory -Force $out | Out-Null
Copy-Item $exe.FullName (Join-Path $out 'Cindercord-windows-x86_64.exe') -Force
Copy-Item $dll (Join-Path $out 'phoenix-windows-x86_64.dll') -Force
Copy-Item (Join-Path $repo 'web\discord.json') (Join-Path $out 'discord.json') -Force

# latest.json lists every asset's SHA-256, so an old one would make clients
# reject these files; write it again for exactly what was just built.
$cargoToml = Get-Content -Raw (Join-Path $repo 'Cargo.toml')
if ($cargoToml -notmatch '(?ms)^\[workspace\.package\].*?^version\s*=\s*"([^"]+)"') {
   throw "No [workspace.package] version in Cargo.toml"
}
& (Join-Path $PSScriptRoot 'make-latest.ps1') -Assets $out -Version $Matches[1]

Get-ChildItem $out -File | Sort-Object Name | Format-Table Name, Length, LastWriteTime -AutoSize | Out-String | Write-Host
Write-Host "Built into $out"
