# Stage a self-contained Windows release of copie: the desktop binary plus the
# minimal pi coding agent (its bundled dist/bundle and the jiti loader it
# needs for TypeScript extensions) and the Node runtime that runs it.
#
#   VERSION, OUT_DIR, SKIP_BUILD, NODE_EXE, PI_PACKAGE_DIR, JITI_DIR,
#   PHOTON_DIR may be set.
$ErrorActionPreference = 'Stop'
$Root = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$Version = if ($env:VERSION) { $env:VERSION } else { (Select-String -Path "$Root/Cargo.toml" -Pattern '^version = "([^"]+)"').Matches[0].Groups[1].Value }
$Version = $Version -replace '^desktop-v','' -replace '^v',''
if ($Version -notmatch '^\d+\.\d+\.\d+([.-][0-9A-Za-z.-]+)?$') { throw "Invalid VERSION: $Version" }
$Arch = 'x86_64'
$Out = if ($env:OUT_DIR) { $env:OUT_DIR } else { Join-Path $Root 'dist' }
$Stage = Join-Path $Out "copie-$Version-windows-$Arch"
$env:JCODE_DESKTOP_VERSION = $Version

if ($env:SKIP_BUILD -ne '1') {
  cargo build --manifest-path "$Root/Cargo.toml" --release --bin copie
  if ($LASTEXITCODE) { throw 'Desktop build failed' }
}

$Node = if ($env:NODE_EXE) { $env:NODE_EXE } else { (Get-Command node).Source }
if (-not (Test-Path $Node)) { throw "node.exe not found: $Node" }
$PiPackage = if ($env:PI_PACKAGE_DIR) { $env:PI_PACKAGE_DIR } else {
  Join-Path (Split-Path $Node) 'node_modules/@earendil-works/pi-coding-agent'
}
$PiBundle = Join-Path $PiPackage 'dist/bundle'
if (-not (Test-Path (Join-Path $PiBundle 'cli.js'))) {
  throw "pi bundle not found at $PiBundle (set PI_PACKAGE_DIR)"
}
$Jiti = if ($env:JITI_DIR) { $env:JITI_DIR } else {
  @(
    (Join-Path $PiPackage 'node_modules/jiti'),
    (Join-Path (Split-Path (Split-Path $PiPackage)) 'node_modules/jiti')
  ) | Where-Object { Test-Path (Join-Path $_ 'package.json') } | Select-Object -First 1
}
if (-not $Jiti) { throw 'jiti package not found (set JITI_DIR)' }
$Photon = if ($env:PHOTON_DIR) { $env:PHOTON_DIR } else {
  @(
    (Join-Path $PiPackage 'node_modules/@silvia-odwyer/photon-node'),
    (Join-Path (Split-Path (Split-Path $PiPackage)) '@silvia-odwyer/photon-node')
  ) | Where-Object { Test-Path (Join-Path $_ 'package.json') } | Select-Object -First 1
}
if (-not $Photon) { throw 'photon-node package not found (set PHOTON_DIR)' }

Remove-Item $Stage -Recurse -Force -ErrorAction SilentlyContinue
New-Item "$Stage/pi/node_modules" -ItemType Directory -Force | Out-Null
Copy-Item "$Root/target/release/copie.exe" "$Stage/copie.exe"
Copy-Item $Node "$Stage/pi/node.exe"
Copy-Item $PiBundle "$Stage/pi/bundle" -Recurse
Copy-Item $Jiti "$Stage/pi/node_modules/jiti" -Recurse
New-Item "$Stage/pi/node_modules/@silvia-odwyer" -ItemType Directory -Force | Out-Null
Copy-Item $Photon "$Stage/pi/node_modules/@silvia-odwyer/photon-node" -Recurse

$Zip = Join-Path $Out "copie-$Version-windows-$Arch.zip"
Remove-Item $Zip -Force -ErrorAction SilentlyContinue
# Compress-Archive only offers a weak "Optimal"; deflate level 9 is smaller.
python -c "import sys, zipfile, pathlib
root = pathlib.Path(sys.argv[1]); out = sys.argv[2]
with zipfile.ZipFile(out, 'w', zipfile.ZIP_DEFLATED, compresslevel=9) as z:
    for path in sorted(root.rglob('*')):
        if path.is_file():
            z.write(path, path.relative_to(root.parent))
" $Stage $Zip
if ($LASTEXITCODE) { throw 'Zip compression failed' }
$Hash = (Get-FileHash $Zip -Algorithm SHA256).Hash.ToLower()
Write-Host "$Hash  $(Split-Path $Zip -Leaf)"
Write-Host "Packaged Windows artifact at $Zip"
