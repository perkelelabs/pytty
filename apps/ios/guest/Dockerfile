# The Linux of the iPhone app: Debian arm64, Claude Code and `tyttyy`.
# build.sh turns it into the kernel, the initramfs and the two disks of the app.
FROM debian:trixie-slim AS tyttyy
RUN apt-get update && apt-get install -y --no-install-recommends \
        ca-certificates curl xz-utils git gcc g++ libc6-dev pkg-config clang libclang-dev
ARG ZIG_VERSION=0.16.0
RUN curl -fsSL "https://ziglang.org/download/${ZIG_VERSION}/zig-aarch64-linux-${ZIG_VERSION}.tar.xz" \
        | tar -xJ -C /opt \
    && ln -s "/opt/zig-aarch64-linux-${ZIG_VERSION}/zig" /usr/local/bin/zig
RUN curl -fsSL https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain stable
COPY tyttyy /src
WORKDIR /src
RUN . /root/.cargo/env && cargo build --release --locked && install -m 0755 target/release/tyttyy /tyttyy

FROM debian:trixie-slim AS system
ENV DEBIAN_FRONTEND=noninteractive
# Without this file the kernel package builds an initramfs of its own, which nothing uses.
RUN apt-get update && apt-get install -y --no-install-recommends \
        linux-image-cloud-arm64 busybox-static kmod cpio zstd \
        bash ca-certificates curl git less locales man-db nano openssh-client procps psmisc \
        iproute2 iputils-ping jq python3 ripgrep fd-find rsync sudo tmux tree unzip vim-tiny xz-utils \
        util-linux util-linux-extra build-essential \
    && apt-get clean && rm -rf /var/lib/apt/lists/*
# Its own network in the guest: iOS allows one VPN, which StikDebug needs.
RUN curl -fsSL https://pkgs.tailscale.com/stable/debian/trixie.noarmor.gpg \
        -o /usr/share/keyrings/tailscale-archive-keyring.gpg \
    && curl -fsSL https://pkgs.tailscale.com/stable/debian/trixie.tailscale-keyring.list \
        -o /etc/apt/sources.list.d/tailscale.list \
    && apt-get update && apt-get install -y --no-install-recommends tailscale iptables \
    && apt-get clean && rm -rf /var/lib/apt/lists/*
RUN sed -i 's/^# *\(en_US.UTF-8\)/\1/' /etc/locale.gen && locale-gen
RUN useradd --create-home --shell /bin/bash --groups sudo dev \
    && echo 'dev ALL=(ALL) NOPASSWD:ALL' > /etc/sudoers.d/dev && chmod 0440 /etc/sudoers.d/dev
COPY --from=tyttyy /tyttyy /usr/local/bin/tyttyy
COPY init /usr/local/sbin/pytty-init
COPY ts /usr/local/bin/ts
COPY ports /usr/local/lib/pytty/ports
COPY initramfs-init initramfs.sh /usr/local/lib/pytty/
COPY profile.sh /etc/profile.d/pytty.sh
RUN chmod 0755 /usr/local/sbin/pytty-init /usr/local/bin/ts /usr/local/lib/pytty/* && /usr/local/lib/pytty/initramfs.sh
# In the home directory, so that Claude Code can update itself.
USER dev
RUN curl -fsSL https://claude.ai/install.sh | bash && ~/.local/bin/claude --version
RUN git config --global init.defaultBranch main && mkdir -p ~/dev
USER root

FROM debian:trixie-slim AS image
RUN apt-get update && apt-get install -y --no-install-recommends e2fsprogs qemu-utils
COPY --from=system / /system
COPY disks.sh /disks.sh
RUN sh /disks.sh

FROM scratch
COPY --from=image /out /
