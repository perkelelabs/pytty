<#
.SYNOPSIS
Builds the Windows packages from a release build: the installer and a portable zip.

.DESCRIPTION
Expects `cargo build --release -p pytty-windows --target <Target>` and
`apps/windows/scripts/fetch-conpty.sh <Target> release` to have run, and
`apps/web/build.sh target/windows/web` for the web page. Writes, in <OutDir>:

    pytty-setup-<version>-<arch>.exe   the installer (apps/windows-installer, one exe)
    pytty-<version>-<arch>.zip         the same app, portable

Both hold this layout (the installer also installs its uninstaller, pytty-setup.exe):

    pytty.exe, conpty.dll, OpenConsole.exe   the app and its sideloaded ConPTY
    bin\pytty.exe                            the console CLI (the pytty-console binary)
    web\                                    the files of the web page (docs/web.md)
    LICENSE.txt, licenses.md

pytty-setup is built twice: without a payload (that build is the uninstaller), then with
the staged files packed in (PYTTY_SETUP_STAGE). When PYTTY_SIGNTOOL_ARGS is set, the exes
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
$version = ($metadata.packages | Where-Object name -EQ 'pytty-windows').version
$name = "pytty-$version-$arch"

New-Item -ItemType Directory -Force $OutDir | Out-Null
$out = (Resolve-Path $OutDir).Path
$stage = Join-Path $out $name
Remove-Item -Recurse -Force $stage -ErrorAction Ignore
New-Item -ItemType Directory (Join-Path $stage 'bin') | Out-Null
foreach ($file in 'pytty.exe', 'conpty.dll', 'OpenConsole.exe') {
    Copy-Item (Join-Path $build $file) $stage
}
Copy-Item (Join-Path $build 'pytty-console.exe') (Join-Path $stage 'bin/pytty.exe')
Copy-Item -Recurse (Join-Path $targetDir 'web') $stage
Copy-Item (Join-Path $root 'LICENSE') (Join-Path $stage 'LICENSE.txt')
Copy-Item (Join-Path $root 'docs/licenses.md') $stage

# Code signing hook: off unless PYTTY_SIGNTOOL_ARGS (a CI secret) says how to sign.
function Sign([string[]] $Files) {
    if (-not $env:PYTTY_SIGNTOOL_ARGS) { return }
    $hostArch = if ($env:PROCESSOR_ARCHITECTURE -eq 'ARM64') { 'arm64' } else { 'x64' }
    $signtool = Get-ChildItem "${env:ProgramFiles(x86)}\Windows Kits\10\bin\10.*\$hostArch\signtool.exe" |
        Sort-Object FullName | Select-Object -Last 1
    if (-not $signtool) { throw "signtool.exe ($hostArch) not found in the Windows SDK" }
    $signArgs = $env:PYTTY_SIGNTOOL_ARGS -split ' ' | Where-Object { $_ }
    & $signtool.FullName sign @signArgs @Files
}

function Build-Setup([string] $Stage) {
    if ($Stage) { $env:PYTTY_SETUP_STAGE = $Stage } else { Remove-Item Env:PYTTY_SETUP_STAGE -ErrorAction Ignore }
    try {
        # Out-Host: only the path below is the function's result.
        cargo build --release -p pytty-setup --target $Target | Out-Host
    } finally {
        Remove-Item Env:PYTTY_SETUP_STAGE -ErrorAction Ignore
    }
    Join-Path $build 'pytty-setup.exe'
}

# The uninstaller: pytty-setup without a payload, installed next to the app.
Copy-Item (Build-Setup '') (Join-Path $stage 'pytty-setup.exe')
Sign @(
    (Join-Path $stage 'pytty.exe'),
    (Join-Path $stage 'bin/pytty.exe'),
    (Join-Path $stage 'pytty-setup.exe')
)
# conpty.dll and OpenConsole.exe keep Microsoft's signatures.

# The portable zip has no use for the uninstaller.
$zip = Join-Path $out "$name.zip"
Remove-Item -Force $zip -ErrorAction Ignore
Compress-Archive -Path (Get-ChildItem $stage -Exclude 'pytty-setup.exe').FullName -DestinationPath $zip

# The installer: the stage packed into pytty-setup (zstd level 19, SHA-256 checked).
$setup = Join-Path $out "pytty-setup-$version-$arch.exe"
Copy-Item (Build-Setup $stage) $setup -Force
Sign @($setup)

Get-Item $setup, $zip | ForEach-Object {
    '{0}  {1:N1} MB  SHA-256 {2}' -f $_.Name, ($_.Length / 1MB), (Get-FileHash $_ -Algorithm SHA256).Hash
}
