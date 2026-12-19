<#
.SYNOPSIS
Installs the build tools into pytty-win-vm, matching CI's windows-11-arm job
(.github/actions/windows-setup): Rust stable (aarch64-pc-windows-msvc), MSVC Build Tools with
the ARM64 compilers and the Windows SDK, Zig 0.16.0 (the x86_64 build under emulation, pinned by
SHA-256 as on CI), Git for Windows (git for the Ghostty fetch, bash for fetch-conpty.sh) and
PowerShell 7 (the scripts' shell; also made the SSH shell). Idempotent: skips what is there.
Run by apps/windows/scripts/vm.sh provision over SSH, elevated (admin).
#>
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$ua = 'pytty-dev (https://github.com/perkelelabs/pytty)'
$dl = 'C:\pytty-vm\downloads'
New-Item -ItemType Directory -Force $dl, C:\tools | Out-Null

function Get-Release([string] $repo, [string] $pattern) {
    $rel = Invoke-RestMethod "https://api.github.com/repos/$repo/releases/latest" -Headers @{ 'User-Agent' = $ua }
    $asset = $rel.assets | Where-Object name -like $pattern | Select-Object -First 1
    if (-not $asset) { throw "no $pattern in $repo $($rel.tag_name)" }
    $file = Join-Path $dl $asset.name
    if (-not (Test-Path $file)) { Invoke-WebRequest $asset.browser_download_url -OutFile $file -UserAgent $ua }
    $file
}
function Add-MachinePath([string] $dir) {
    $path = [Environment]::GetEnvironmentVariable('Path', 'Machine')
    if (($path -split ';') -notcontains $dir) { [Environment]::SetEnvironmentVariable('Path', "$path;$dir", 'Machine') }
}

if (-not (Test-Path 'C:\Program Files\PowerShell\7\pwsh.exe')) {
    Write-Host '== PowerShell 7'
    $msi = Get-Release PowerShell/PowerShell 'PowerShell-*-win-arm64.msi'
    Start-Process msiexec -Wait -ArgumentList '/i', $msi, '/qn', 'ADD_PATH=1', 'ENABLE_PSREMOTING=0'
}
New-ItemProperty -Path HKLM:\SOFTWARE\OpenSSH -Name DefaultShell -Value 'C:\Program Files\PowerShell\7\pwsh.exe' -PropertyType String -Force | Out-Null

if (-not (Test-Path 'C:\Program Files\Git\bin\git.exe')) {
    Write-Host '== Git for Windows'
    $exe = Get-Release git-for-windows/git 'Git-*-arm64.exe'
    Start-Process $exe -Wait -ArgumentList '/VERYSILENT', '/NORESTART', '/NOCANCEL', '/SP-', '/SUPPRESSMSGBOXES'
}
Add-MachinePath 'C:\Program Files\Git\bin'

$vswhere = 'C:\Program Files (x86)\Microsoft Visual Studio\Installer\vswhere.exe'
$haveVC = (Test-Path $vswhere) -and (& $vswhere -products * -requires Microsoft.VisualStudio.Component.VC.Tools.ARM64 -property installationPath)
if (-not $haveVC) {
    Write-Host '== MSVC Build Tools (ARM64 compilers, Windows SDK)'
    $bt = Join-Path $dl vs_buildtools.exe
    Invoke-WebRequest https://aka.ms/vs/17/release/vs_buildtools.exe -OutFile $bt -UserAgent $ua
    $p = Start-Process $bt -Wait -PassThru -ArgumentList '--quiet', '--wait', '--norestart', '--nocache',
        '--add', 'Microsoft.VisualStudio.Workload.VCTools',
        '--add', 'Microsoft.VisualStudio.Component.VC.Tools.ARM64',
        '--add', 'Microsoft.VisualStudio.Component.Windows11SDK.26100',
        '--includeRecommended'
    # 3010: done, a restart is pending.
    if ($p.ExitCode -notin 0, 3010) { throw "vs_buildtools exit code $($p.ExitCode)" }
}

$zigDir = 'C:\tools\zig-x86_64-windows-0.16.0'
if (-not (Test-Path "$zigDir\zig.exe")) {
    Write-Host '== Zig 0.16.0 (x86_64, as on CI)'
    $zip = Join-Path $dl zig.zip
    Invoke-WebRequest https://ziglang.org/download/0.16.0/zig-x86_64-windows-0.16.0.zip -OutFile $zip -UserAgent $ua
    # Same pin as .github/actions/windows-setup/action.yml.
    if ((Get-FileHash $zip -Algorithm SHA256).Hash -ne '68659eb5f1e4eb1437a722f1dd889c5a322c9954607f5edcf337bc3684a75a7e') { throw 'Zig checksum mismatch' }
    Expand-Archive $zip -DestinationPath C:\tools -Force
}
Add-MachinePath $zigDir

if (-not (Test-Path "$env:USERPROFILE\.cargo\bin\rustup.exe")) {
    Write-Host '== Rust (stable, aarch64-pc-windows-msvc)'
    $init = Join-Path $dl rustup-init.exe
    Invoke-WebRequest https://static.rust-lang.org/rustup/dist/aarch64-pc-windows-msvc/rustup-init.exe -OutFile $init -UserAgent $ua
    & $init -y --profile minimal --default-toolchain stable --default-host aarch64-pc-windows-msvc
    if ($LASTEXITCODE) { throw "rustup-init exit code $LASTEXITCODE" }
}
& "$env:USERPROFILE\.cargo\bin\rustup.exe" update stable --no-self-update
Write-Host 'provision: done'
