<#
.SYNOPSIS
Builds the Windows packages from a release build: a portable zip and a per-user MSI.

.DESCRIPTION
Expects `cargo build --release -p kukka-windows --target <Target>` and
`apps/windows/scripts/fetch-conpty.sh <Target> release` to have run. Writes
<OutDir>/kukka-<version>-<arch>.zip and .msi; both hold the same layout:

    kukka.exe, conpty.dll, OpenConsole.exe   the app and its sideloaded ConPTY
    bin\kukka.exe                            the console CLI (the kukka-console binary)
    LICENSE.txt, licenses.md

The MSI needs the WiX v7 dotnet tool (`wix`) and its EULA accepted: pass the EULA id in
WIX_EULA (wix7), see docs/windows.md#packaging. When KUKKA_SIGNTOOL_ARGS is set, the
binaries and then the MSI are signed with `signtool sign <those arguments> <file>`.
#>
param(
    [Parameter(Mandatory)]
    [ValidateSet('x86_64-pc-windows-msvc', 'aarch64-pc-windows-msvc')]
    [string] $Target,
    [string] $OutDir = 'dist'
)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true

$root = (Resolve-Path (Join-Path $PSScriptRoot '../../..')).Path
$targetDir = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $root 'target/windows' }
$build = Join-Path $targetDir "$Target/release"
$arch = @{ 'x86_64-pc-windows-msvc' = 'x64'; 'aarch64-pc-windows-msvc' = 'arm64' }[$Target]
$metadata = cargo metadata --no-deps --format-version 1 --manifest-path (Join-Path $root 'Cargo.toml') | ConvertFrom-Json
$version = ($metadata.packages | Where-Object name -EQ 'kukka-windows').version
$name = "kukka-$version-$arch"

New-Item -ItemType Directory -Force $OutDir | Out-Null
$out = (Resolve-Path $OutDir).Path
$stage = Join-Path $out $name
Remove-Item -Recurse -Force $stage -ErrorAction Ignore
New-Item -ItemType Directory (Join-Path $stage 'bin') | Out-Null
foreach ($file in 'kukka.exe', 'conpty.dll', 'OpenConsole.exe') {
    Copy-Item (Join-Path $build $file) $stage
}
Copy-Item (Join-Path $build 'kukka-console.exe') (Join-Path $stage 'bin/kukka.exe')
Copy-Item (Join-Path $root 'LICENSE') (Join-Path $stage 'LICENSE.txt')
Copy-Item (Join-Path $root 'docs/licenses.md') $stage

# Code signing hook: off unless KUKKA_SIGNTOOL_ARGS (a CI secret) says how to sign.
function Sign([string[]] $Files) {
    if (-not $env:KUKKA_SIGNTOOL_ARGS) { return }
    $hostArch = if ($env:PROCESSOR_ARCHITECTURE -eq 'ARM64') { 'arm64' } else { 'x64' }
    $signtool = Get-ChildItem "${env:ProgramFiles(x86)}\Windows Kits\10\bin\10.*\$hostArch\signtool.exe" |
        Sort-Object FullName | Select-Object -Last 1
    if (-not $signtool) { throw "signtool.exe ($hostArch) not found in the Windows SDK" }
    $signArgs = $env:KUKKA_SIGNTOOL_ARGS -split ' ' | Where-Object { $_ }
    & $signtool.FullName sign @signArgs @Files
}
Sign @(
    (Join-Path $stage 'kukka.exe'),
    (Join-Path $stage 'bin/kukka.exe')
)
# conpty.dll and OpenConsole.exe keep Microsoft's signatures.

$zip = Join-Path $out "$name.zip"
Remove-Item -Force $zip -ErrorAction Ignore
Compress-Archive -Path (Join-Path $stage '*') -DestinationPath $zip

if (-not $env:WIX_EULA) { throw 'WIX_EULA is not set: accept the WiX EULA (docs/windows.md#packaging)' }
$msi = Join-Path $out "$name.msi"
wix build (Join-Path $PSScriptRoot 'kukka.wxs') -arch $arch -d "Version=$version" -d "Stage=$stage" `
    -acceptEula $env:WIX_EULA -o $msi
Sign @($msi)

Get-Item $zip, $msi | ForEach-Object {
    '{0}  {1:N1} MB  SHA-256 {2}' -f $_.Name, ($_.Length / 1MB), (Get-FileHash $_ -Algorithm SHA256).Hash
}
