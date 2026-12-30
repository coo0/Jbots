# Exercise the exact legacy supervisor command on a signed 1.0.13 installation.
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$stem = 'OpenBitFun-Desktop-2.0.0-preview.2-windows-x64'
$source = @(Get-ChildItem release-assets -Recurse -File -Filter "$stem.exe")
if ($source.Count -ne 1) { throw 'Expected one Preview installer' }
& ./scripts/ci/sign-windows.ps1 -Path $source[0].FullName -VerifyOnly
New-Item -Type Directory -Path preview-assets | Out-Null
Copy-Item $source[0].FullName preview-assets
Copy-Item scripts/ci/preview/legacy.nsi preview-assets
$compiler = "${env:ProgramFiles(x86)}\NSIS\makensis.exe"
if (!(Test-Path $compiler)) {
    choco install nsis -y --no-progress
    if ($LASTEXITCODE) { throw 'Cannot install NSIS' }
}
& $compiler /V2 preview-assets\legacy.nsi
if ($LASTEXITCODE) { throw 'Cannot build the legacy update installer' }
$bridge = (Resolve-Path "preview-assets\$stem-from-v1.exe").Path
& ./scripts/ci/sign-windows.ps1 -Path $bridge
$bytes = [Text.Encoding]::ASCII.GetString([IO.File]::ReadAllBytes($bridge))
if (!$bytes.Contains('NullsoftInst') -or $bytes.Contains('OPENBITFUN_MAINTENANCE_V1')) {
    throw '1.x would not select its NSIS supervisor'
}
$old = Join-Path $env:RUNNER_TEMP 'OpenBitFun-1.0.13.exe'
curl.exe -fsSL --retry 4 -o $old 'https://github.com/openBitFun/OpenBitFun/releases/download/v1.0.13/OpenBitFun_1.0.13_windows-x86_64-setup.exe'
if ($LASTEXITCODE -or (Get-FileHash $old).Hash -ne '7182e9d40ad39bca7144a2374f2b59c437b844a6c47519ac003e69e272c65423') {
    throw 'Unexpected 1.0.13 installer'
}
# 1.0.13 appends OpenBitFun to new install targets unless it is already the leaf.
$dir = Join-Path $env:RUNNER_TEMP 'OpenBitFun Preview Migration\OpenBitFun'
function Install-MigrationPackage([string] $File, [string] $Parameters) {
    $process = Start-Process -FilePath $File -ArgumentList $Parameters -Wait -PassThru
    if ($process.ExitCode -ne 0) { throw "Installer failed with exit code $($process.ExitCode)" }
    if (!(Test-Path "$dir\openbitfun-desktop.exe")) { throw "Missing restart path in $dir after installing $File" }
}
Install-MigrationPackage $old "/S /D=$dir"
Install-MigrationPackage $bridge "/S /UPDATE /D=$dir"
if ((Get-Content "$dir\openbitfun-package.json" -Raw | ConvertFrom-Json).version -ne '2.0.0-preview.2') {
    throw 'Wrong installed version'
}
& ./scripts/ci/sign-windows.ps1 -Path "$dir\openbitfun-desktop.exe" -VerifyOnly
node tests/e2e/native/smoke.mjs --app "$dir\openbitfun-desktop.exe"
if ($LASTEXITCODE) { throw 'Migrated application failed its smoke test' }
Remove-Item "preview-assets\$stem.exe", 'preview-assets\legacy.nsi'
