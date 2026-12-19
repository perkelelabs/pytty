#!/bin/bash
# Provisions pytty-linux-vm: GNOME on Wayland as on Fedora Workstation (gdm auto-login of admin),
# the build dependencies of docker/linux.Dockerfile, Zig 0.16.0 and rustup.
set -euxo pipefail
# GNOME as on Fedora Workstation (gnome-shell, gdm, portals), without the Workstation's
# office and media apps.
dnf="sudo dnf -y --setopt=max_parallel_downloads=10"
$dnf install @gnome-desktop xdg-desktop-portal-gnome xdg-desktop-portal-gtk --exclude='libreoffice*'
$dnf install --setopt=install_weak_deps=False \
    gcc gcc-c++ clang clang-devel llvm-devel make cmake pkgconf-pkg-config git curl xz tar rsync \
    gtk4-devel libadwaita-devel fontconfig-devel freetype-devel \
    vulkan-loader-devel vulkan-tools mesa-vulkan-drivers mesa-libEGL mesa-libGL mesa-dri-drivers \
    adwaita-sans-fonts adwaita-mono-fonts google-noto-emoji-fonts adwaita-icon-theme \
    google-noto-sans-cjk-vf-fonts google-noto-sans-mono-cjk-vf-fonts google-noto-color-emoji-fonts \
    desktop-file-utils appstream gtk4-layer-shell-devel at-spi2-core python3-pyatspi dbus-tools \
    zsh fish nushell tmux util-linux-script
sudo systemctl set-default graphical.target
sudo mkdir -p /etc/gdm
sudo tee /etc/gdm/custom.conf >/dev/null <<'GDM'
[daemon]
AutomaticLoginEnable=True
AutomaticLogin=admin
WaylandEnable=true
GDM
# No first-run wizard, no screen lock or blanking, no update nags in the test session.
sudo mkdir -p /etc/dconf/db/local.d
sudo tee /etc/dconf/db/local.d/00-pytty-vm >/dev/null <<'DCONF'
[org/gnome/desktop/session]
idle-delay=uint32 0
[org/gnome/desktop/screensaver]
lock-enabled=false
idle-activation-enabled=false
[org/gnome/settings-daemon/plugins/power]
sleep-inactive-ac-type='nothing'
[org/gnome/software]
download-updates=false
allow-updates=false
DCONF
sudo dconf update
mkdir -p ~/.config && echo yes > ~/.config/gnome-initial-setup-done
sudo dnf -y remove gnome-tour gnome-initial-setup || true
UA="pytty-dev (https://github.com/perkelelabs/pytty)"
arch=$(uname -m)
curl -fsSL -A "$UA" "https://ziglang.org/download/0.16.0/zig-${arch}-linux-0.16.0.tar.xz" | sudo tar -xJ -C /opt
sudo ln -sf "/opt/zig-${arch}-linux-0.16.0/zig" /usr/local/bin/zig
zig version
curl -fsSL -A "$UA" https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain stable --component clippy,rustfmt
~/.cargo/bin/rustc --version
sudo dnf clean all
echo PROVISION-DONE
