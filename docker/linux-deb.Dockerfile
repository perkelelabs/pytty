# Debian/Ubuntu package builds for pytty (`scripts/linux.sh package`): built on Ubuntu 26.04
# so the binary links against its GTK 4.22 / libadwaita 1.9 and dpkg-shlibdeps resolves the
# runtime dependencies there. Same volumes as linux.Dockerfile, separate target dir.
# PYTTY_EXTRA_CA_CERTS: docker_build (scripts/ci/lib.sh) sets BASE to a copy that trusts them.
ARG BASE=docker.io/library/ubuntu:26.04
FROM ${BASE}

ENV DEBIAN_FRONTEND=noninteractive
RUN apt-get update && apt-get install -y --no-install-recommends \
        build-essential pkg-config curl ca-certificates xz-utils git dpkg-dev file \
        libgtk-4-dev libadwaita-1-dev libgtk4-layer-shell-dev libfontconfig-dev libfreetype-dev libwebkitgtk-6.0-dev \
        libvulkan-dev librsvg2-bin appstream desktop-file-utils \
    && rm -rf /var/lib/apt/lists/*

ENV PYTTY_UA="pytty-dev (https://github.com/perkelelabs/pytty)"
ARG ZIG_VERSION=0.16.0
RUN arch="$(uname -m)" \
    && curl -fsSL -A "$PYTTY_UA" "https://ziglang.org/download/${ZIG_VERSION}/zig-${arch}-linux-${ZIG_VERSION}.tar.xz" \
       | tar -xJ -C /opt \
    && ln -s "/opt/zig-${arch}-linux-${ZIG_VERSION}/zig" /usr/local/bin/zig

ENV RUSTUP_HOME=/usr/local/rustup \
    CARGO_HOME=/usr/local/cargo \
    CARGO_TARGET_DIR=/target \
    PATH=/usr/local/cargo/bin:$PATH
RUN curl -fsSL -A "$PYTTY_UA" https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain stable \
    && cargo install --locked cargo-deb@3.8.0 \
    && rm -rf /usr/local/cargo/registry

WORKDIR /src
