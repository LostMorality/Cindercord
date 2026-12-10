<#
.SYNOPSIS
Writes latest.json, the update manifest of a Cindercord release.

.DESCRIPTION
Reads every file directly inside -Assets (except latest.json itself) and writes
<Assets>\latest.json with:
  version        the release version (-Version)
  loader         the loader's baked version, read from the `phoenix-version:<v>;`
                 marker in the shipped loaders (they must all agree)
  loader_crcs    CRC-32 of each loader (phoenix-*.dll, libphoenix-*.so/.dylib)
  launcher_crcs  CRC-32 of each launcher (Cindercord-windows-*.exe)
  plugins        CRC-32 of each JavaScript plugin, keyed by name without .js
  wasm_plugins   CRC-32 of each WebAssembly plugin, keyed by name without .wasm
  sha256         lowercase SHA-256 of every asset, keyed by file name
  size           byte size of every asset, keyed by file name
The first six match Sunbird's version.json (web/tools/bundle-plugins.ts), so
the runtime's parser reads latest.json unchanged; sha256 and size are what
every download is checked against.

.EXAMPLE
pwsh scripts/make-latest.ps1 -Assets ..\build\out -Version 0.6.9
#>
[CmdletBinding()]
param(
   [Parameter(Mandatory)] [string] $Assets,
   [Parameter(Mandatory)] [string] $Version,
   # Overrides the loader version read from the loaders' markers.
   [string] $Loader
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

if (-not (Test-Path -LiteralPath $Assets -PathType Container)) { throw "No assets folder at $Assets" }
$Assets = (Resolve-Path -LiteralPath $Assets).Path
if ($Version -notmatch '^[0-9A-Za-z][0-9A-Za-z.+-]*$') { throw "Not a version: $Version" }

if (-not ('Cindercord.Crc32' -as [type])) {
   Add-Type -TypeDefinition @'
namespace Cindercord {
   public static class Crc32 {
      static readonly uint[] Table = Build();
      static uint[] Build() {
         var table = new uint[256];
         for (uint n = 0; n < 256; n++) {
            uint c = n;
            for (int k = 0; k < 8; k++) c = (c & 1) != 0 ? 0xEDB88320u ^ (c >> 1) : c >> 1;
            table[n] = c;
         }
         return table;
      }
      public static uint Hash(byte[] data) {
         uint crc = 0xFFFFFFFFu;
         foreach (byte b in data) crc = Table[(crc ^ b) & 0xFF] ^ (crc >> 8);
         return crc ^ 0xFFFFFFFFu;
      }
   }
}
'@
}

function Get-Sorted([System.Collections.IDictionary] $map) {
   $sorted = [ordered]@{}
   foreach ($key in ($map.Keys | Sort-Object -CaseSensitive)) { $sorted[$key] = $map[$key] }
   $sorted
}

$files = @(Get-ChildItem -LiteralPath $Assets -File | Where-Object Name -ne 'latest.json' | Sort-Object Name)
if ($files.Count -eq 0) { throw "$Assets holds no assets" }

$sha256 = @{}
$size = @{}
$loaderCrcs = @{}
$launcherCrcs = @{}
$plugins = @{}
$wasmPlugins = @{}
$markers = @{}
$latin1 = [System.Text.Encoding]::GetEncoding(28591)
# ASCII only: .NET's \w also takes Latin-1 letters, and the format-string copy of
# 'phoenix-version:' in the loader's rodata can be followed by such padding bytes.
$markerPattern = [regex]::new('phoenix-version:([0-9A-Za-z._-]+);', [System.Text.RegularExpressions.RegexOptions]::CultureInvariant)

foreach ($file in $files) {
   $bytes = [System.IO.File]::ReadAllBytes($file.FullName)
   $sha = [System.Security.Cryptography.SHA256]::Create()
   try { $hash = $sha.ComputeHash($bytes) } finally { $sha.Dispose() }
   $sha256[$file.Name] = -join ($hash | ForEach-Object { $_.ToString('x2') })
   $size[$file.Name] = [int64]$bytes.Length
   $crc = [Cindercord.Crc32]::Hash($bytes)
   switch -Regex -CaseSensitive ($file.Name) {
      '^(libphoenix-.*\.(so|dylib)|phoenix-.*\.dll)$' {
         $loaderCrcs[$file.Name] = $crc
         $found = @($markerPattern.Matches($latin1.GetString($bytes)) | ForEach-Object { $_.Groups[1].Value } | Sort-Object -Unique)
         if ($found.Count -gt 0) { $markers[$file.Name] = $found }
         break
      }
      '^Cindercord-windows-.*\.exe$' { $launcherCrcs[$file.Name] = $crc; break }
      '^(.+)\.wasm$' { $wasmPlugins[$Matches[1]] = $crc; break }
      '^(.+)\.js$' { $plugins[$Matches[1]] = $crc; break }
   }
}

if (-not $Loader) {
   foreach ($entry in $markers.GetEnumerator()) {
      if ($entry.Value.Count -gt 1) { throw "$($entry.Name) carries several phoenix-version markers ($($entry.Value -join ', ')); pass -Loader" }
   }
   $versions = @($markers.Values | ForEach-Object { $_ } | Sort-Object -Unique)
   if ($versions.Count -eq 0) { throw "No loader in $Assets carries a phoenix-version marker; pass -Loader" }
   if ($versions.Count -gt 1) {
      $listed = ($markers.GetEnumerator() | Sort-Object Name | ForEach-Object { "$($_.Name)=$($_.Value -join '|')" }) -join ', '
      throw "The loaders carry different versions: $listed"
   }
   $Loader = $versions[0]
}

# Installed runtimes refuse a download over `fetch::LIMIT`, so a larger loader never reaches them.
$fetchRs = Join-Path $PSScriptRoot '..\crates\runtime\src\fetch.rs'
$limitMatch = if (Test-Path -LiteralPath $fetchRs) {
   [regex]::Match((Get-Content -LiteralPath $fetchRs -Raw), 'pub const LIMIT: usize = (\d+) << 20;')
}
if ($limitMatch -and $limitMatch.Success) {
   $limit = [int64]$limitMatch.Groups[1].Value * 1MB
   foreach ($name in $loaderCrcs.Keys) {
      if ($size[$name] -gt $limit) { throw "$name is $($size[$name]) bytes, over the $limit byte download limit" }
   }
} else {
   Write-Warning "No LIMIT in crates/runtime/src/fetch.rs, loader sizes are unchecked"
}

$manifest = [ordered]@{
   version       = $Version
   loader        = $Loader
   loader_crcs   = Get-Sorted $loaderCrcs
   launcher_crcs = Get-Sorted $launcherCrcs
   plugins       = Get-Sorted $plugins
   wasm_plugins  = Get-Sorted $wasmPlugins
   sha256        = Get-Sorted $sha256
   size          = Get-Sorted $size
}
$out = Join-Path $Assets 'latest.json'
$json = ($manifest | ConvertTo-Json -Depth 4) -replace "`r`n", "`n"
[System.IO.File]::WriteAllText($out, "$json`n", [System.Text.UTF8Encoding]::new($false))
Write-Host "Wrote ${out}: loader $Loader, $($files.Count) assets"
