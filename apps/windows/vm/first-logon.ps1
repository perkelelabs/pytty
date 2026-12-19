# First logon of pytty-win-vm (autounattend.xml runs it from the config disk; docs/building.md,
# Local VMs): virtio drivers, OpenSSH Server, no sleep or lock screen, no automatic restarts,
# Defender exclusions for the work folders. Writes C:\pytty-vm\ready when done; the build tools
# come later over SSH (provision.ps1), where their progress can be watched.
$ErrorActionPreference = 'Continue'
$ProgressPreference = 'SilentlyContinue'
New-Item -ItemType Directory -Force C:\pytty-vm | Out-Null
Start-Transcript C:\pytty-vm\first-logon.log -Append

# The network card and the other virtio devices (drivers from the virtio-win disk).
$virtio = Get-Volume | Where-Object { $_.DriveLetter -and (Test-Path "$($_.DriveLetter):\NetKVM") } | Select-Object -First 1
if ($virtio) {
    foreach ($driver in 'NetKVM', 'viostor', 'vioserial', 'Balloon', 'viorng', 'vioinput', 'viogpudo') {
        $dir = "$($virtio.DriveLetter):\$driver\w11\ARM64"
        if (Test-Path $dir) { pnputil /add-driver "$dir\*.inf" /install }
    }
}
# The helper scripts next to this one (run-interactive.ps1).
Copy-Item (Join-Path $PSScriptRoot '*.ps1') C:\pytty-vm\ -Force

for ($i = 0; $i -lt 60 -and -not (Test-Connection 1.1.1.1 -Count 1 -Quiet); $i++) { Start-Sleep 2 }
Set-NetConnectionProfile -NetworkCategory Private -ErrorAction SilentlyContinue

# OpenSSH Server: the Windows feature, else Microsoft's Win32-OpenSSH release.
Add-WindowsCapability -Online -Name OpenSSH.Server~~~~0.0.1.0
if (-not (Get-Service sshd -ErrorAction SilentlyContinue)) {
    $rel = Invoke-RestMethod https://api.github.com/repos/PowerShell/Win32-OpenSSH/releases/latest -Headers @{ 'User-Agent' = 'pytty-dev (https://github.com/perkelelabs/pytty)' }
    $msi = ($rel.assets | Where-Object name -like '*Win64-arm64*.msi' | Select-Object -First 1).browser_download_url
    if (-not $msi) { $msi = ($rel.assets | Where-Object name -like '*arm64*.msi' | Select-Object -First 1).browser_download_url }
    Invoke-WebRequest $msi -OutFile C:\pytty-vm\openssh.msi -UserAgent 'pytty-dev (https://github.com/perkelelabs/pytty)'
    Start-Process msiexec -Wait -ArgumentList '/i', 'C:\pytty-vm\openssh.msi', '/qn'
}
# PowerShell as the SSH shell (provision.ps1 switches it to pwsh 7).
New-Item -Force HKLM:\SOFTWARE\OpenSSH | Out-Null
New-ItemProperty -Path HKLM:\SOFTWARE\OpenSSH -Name DefaultShell -Value "$env:SystemRoot\System32\WindowsPowerShell\v1.0\powershell.exe" -PropertyType String -Force | Out-Null
Set-Service sshd -StartupType Automatic
Start-Service sshd
if (-not (Get-NetFirewallRule -Name OpenSSH-Server-In-TCP -ErrorAction SilentlyContinue)) {
    New-NetFirewallRule -Name OpenSSH-Server-In-TCP -DisplayName 'OpenSSH Server (sshd)' -Enabled True -Direction Inbound -Protocol TCP -Action Allow -LocalPort 22
}

# Never sleep, blank or lock: the test session must stay on screen.
powercfg /change standby-timeout-ac 0
powercfg /change monitor-timeout-ac 0
powercfg /change hibernate-timeout-ac 0
powercfg /hibernate off
reg add 'HKLM\SOFTWARE\Policies\Microsoft\Windows\Personalization' /v NoLockScreen /t REG_DWORD /d 1 /f
reg add 'HKCU\Control Panel\Desktop' /v ScreenSaveActive /t REG_SZ /d 0 /f
# Updates still install, but never restart the VM while admin is logged in; no setup nags.
reg add 'HKLM\SOFTWARE\Policies\Microsoft\Windows\WindowsUpdate\AU' /v NoAutoRebootWithLoggedOnUsers /t REG_DWORD /d 1 /f
reg add 'HKCU\Software\Microsoft\Windows\CurrentVersion\UserProfileEngagement' /v ScoobeSystemSettingEnabled /t REG_DWORD /d 0 /f
reg add 'HKLM\SOFTWARE\Policies\Microsoft\Windows\CloudContent' /v DisableWindowsConsumerFeatures /t REG_DWORD /d 1 /f

# Defender: real-time scanning of the tree, the toolchains and the build output costs minutes.
foreach ($path in 'C:\pytty', 'C:\pytty-target', 'C:\pytty-vm', 'C:\tools', "$env:USERPROFILE\.cargo", "$env:USERPROFILE\.rustup", "$env:LOCALAPPDATA\zig") {
    Add-MpPreference -ExclusionPath $path
}
foreach ($process in 'cargo.exe', 'rustc.exe', 'link.exe', 'cl.exe', 'zig.exe') { Add-MpPreference -ExclusionProcess $process }

New-Item -ItemType File -Force C:\pytty-vm\ready | Out-Null
Stop-Transcript
