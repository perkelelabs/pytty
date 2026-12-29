# Linux build + headless test image for pytty (GTK 4.22, libadwaita 1.9).
# Used through scripts/linux.sh; the repo is bind-mounted at /src, cargo registry and
# target dir live in named volumes (never in the macOS bind mount).
# PYTTY_EXTRA_CA_CERTS: docker_build (scripts/ci/lib.sh) sets BASE to a copy that trusts them.
ARG BASE=docker.io/library/fedora:44
FROM ${BASE}

RUN dnf -y install --setopt=install_weak_deps=False \
        gcc gcc-c++ clang clang-devel llvm-devel make cmake pkgconf-pkg-config git curl xz tar \
        gtk4-devel libadwaita-devel fontconfig-devel freetype-devel \
        vulkan-loader-devel vulkan-tools mesa-vulkan-drivers mesa-libEGL mesa-libGL mesa-dri-drivers \
        weston cage grim dbus-daemon xdg-desktop-portal \
        adwaita-sans-fonts adwaita-mono-fonts google-noto-emoji-fonts adwaita-icon-theme \
        desktop-file-utils appstream \
    && dnf clean all

# Fonts for renderer golden tests: CJK (sans + mono) and color emoji (COLRv1). Monospace stays
# Adwaita Mono, the GNOME default (adding DejaVu would take over the `monospace` alias).
# Separate layer keeps the toolchain layer cached.
RUN dnf -y install --setopt=install_weak_deps=False \
        google-noto-sans-cjk-vf-fonts google-noto-sans-mono-cjk-vf-fonts \
        google-noto-color-emoji-fonts \
    && dnf clean all \
    && fc-cache -f

# Zig 0.16.0 for libghostty-vt.
ENV PYTTY_UA="pytty-dev (https://github.com/perkelelabs/pytty)"
ARG ZIG_VERSION=0.16.0
RUN arch="$(uname -m)" \
    && curl -fsSL -A "$PYTTY_UA" "https://ziglang.org/download/${ZIG_VERSION}/zig-${arch}-linux-${ZIG_VERSION}.tar.xz" \
       | tar -xJ -C /opt \
    && ln -s "/opt/zig-${arch}-linux-${ZIG_VERSION}/zig" /usr/local/bin/zig \
    && zig version

ENV RUSTUP_HOME=/usr/local/rustup \
    CARGO_HOME=/usr/local/cargo \
    CARGO_TARGET_DIR=/target \
    PATH=/usr/local/cargo/bin:$PATH
RUN curl -fsSL -A "$PYTTY_UA" https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain stable \
        --component clippy,rustfmt \
    && rustc --version

WORKDIR /src

# Linux frontend checks, last so the toolchain layers above stay cached: layer-shell quick
# terminal (gtk4-layer-shell; sway is a headless wlroots compositor that implements it) and
# accessibility (AT-SPI bus + pyatspi to query the terminal widget); zsh, fish and nushell
# for the core's shell-integration tests; tmux for its tmux -CC end-to-end test.
RUN dnf -y install --setopt=install_weak_deps=False \
        gtk4-layer-shell-devel sway at-spi2-core python3-pyatspi dbus-tools \
        zsh fish nushell tmux \
    && dnf clean all

# Packaging (`scripts/linux.sh package`): RPM via cargo-generate-rpm (find-requires from
# rpm-build for the runtime dependencies), icons rendered with rsvg-convert, Flatpak tooling.
# A layer above can upgrade libzstd without the zstd of the base image, which refuses to run
# with another version of it: flatpak-builder then cannot unpack the Zig packages.
RUN dnf -y upgrade zstd libzstd && zstd --version \
    && dnf -y install --setopt=install_weak_deps=False rpm-build librsvg2-tools flatpak flatpak-builder \
        python3-aiohttp python3-tomlkit \
    && dnf clean all \
    && cargo install --locked cargo-generate-rpm@0.21.1 \
    && rm -rf /usr/local/cargo/registry

# X11 session checks (`COMPOSITOR=x11`): Xvfb with openbox as the window manager, xdotool for
# real X key events, xclip for the X selections, xwd + ImageMagick for root-window captures,
# and ibus with the Hangul engine for a real input method.
RUN dnf -y install --setopt=install_weak_deps=False \
        xorg-x11-server-Xvfb openbox xdotool xclip xwd ImageMagick ibus ibus-gtk4 ibus-hangul \
    && dnf clean all

# Benchmark (`scripts/linux.sh bench`): script(1) runs the PTY floor, a PTY with no terminal.
RUN dnf -y install --setopt=install_weak_deps=False util-linux-script && dnf clean all

# WebKitGTK 6.0 for the native conversation view (apps/linux/src/ui/read_view.rs).
RUN dnf -y install --setopt=install_weak_deps=False webkitgtk6.0-devel && dnf clean all
