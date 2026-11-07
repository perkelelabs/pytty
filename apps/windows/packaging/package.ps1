<#
.SYNOPSIS
Builds the Windows packages from a release build: the installer and a portable zip.

.DESCRIPTION
Expects `cargo build --release -p kukka-windows --target <Target>` and
`apps/windows/scripts/fetch-conpty.sh <Target> release` to have run. Writes, in <OutDir>:

    kukka-setup-<version>-<arch>.exe   the installer (apps/windows-installer, one exe)
    kukka-<version>-<arch>.zip         the same app, portable

Both hold this layout (the installer also installs its uninstaller, kukka-setup.exe):

    kukka.exe, conpty.dll, OpenConsole.exe   the app and its sideloaded ConPTY
    bin\kukka.exe                            the console CLI (the kukka-console binary)
    LICENSE.txt, licenses.md

kukka-setup is built twice: without a payload (that build is the uninstaller), then with
the staged files packed in (KUKKA_SETUP_STAGE). When KUKKA_SIGNTOOL_ARGS is set, the exes
are signed with `signtool sign <those arguments> <file>` before they are packed, and then
the installer itself. See docs/windows.md#packaging.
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

function Build-Setup([string] $Stage) {
    if ($Stage) { $env:KUKKA_SETUP_STAGE = $Stage } else { Remove-Item Env:KUKKA_SETUP_STAGE -ErrorAction Ignore }
    try {
        # Out-Host: only the path below is the function's result.
        cargo build --release -p kukka-setup --target $Target | Out-Host
    } finally {
        Remove-Item Env:KUKKA_SETUP_STAGE -ErrorAction Ignore
    }
    Join-Path $build 'kukka-setup.exe'
}

# The uninstaller: kukka-setup without a payload, installed next to the app.
Copy-Item (Build-Setup '') (Join-Path $stage 'kukka-setup.exe')
Sign @(
    (Join-Path $stage 'kukka.exe'),
    (Join-Path $stage 'bin/kukka.exe'),
    (Join-Path $stage 'kukka-setup.exe')
)
# conpty.dll and OpenConsole.exe keep Microsoft's signatures.

# The portable zip has no use for the uninstaller.
$zip = Join-Path $out "$name.zip"
Remove-Item -Force $zip -ErrorAction Ignore
Compress-Archive -Path (Get-ChildItem $stage -Exclude 'kukka-setup.exe').FullName -DestinationPath $zip

# The installer: the stage packed into kukka-setup (zstd level 19, SHA-256 checked).
$setup = Join-Path $out "kukka-setup-$version-$arch.exe"
Copy-Item (Build-Setup $stage) $setup -Force
Sign @($setup)

Get-Item $setup, $zip | ForEach-Object {
    '{0}  {1:N1} MB  SHA-256 {2}' -f $_.Name, ($_.Length / 1MB), (Get-FileHash $_ -Algorithm SHA256).Hash
}
