# The part of the Linux of the iPhone app that comes with the app: the kernel, the first process,
# and what the system of the user (a koppi, ADR 0042) needs to run in this virtual machine.
FROM debian:trixie-slim AS host
ENV DEBIAN_FRONTEND=noninteractive
# Without a file named initrd the kernel package builds an initramfs of its own, which nothing uses.
RUN apt-get update && apt-get install -y --no-install-recommends \
        linux-image-cloud-arm64 busybox-static kmod cpio xz-utils squashfs-tools e2fsprogs qemu-utils \
        ca-certificates curl
RUN curl -fsSL https://pkgs.tailscale.com/stable/debian/trixie.noarmor.gpg \
        -o /usr/share/keyrings/tailscale-archive-keyring.gpg \
    && curl -fsSL https://pkgs.tailscale.com/stable/debian/trixie.tailscale-keyring.list \
        -o /etc/apt/sources.list.d/tailscale.list \
    && apt-get update && apt-get install -y --no-install-recommends tailscale
COPY . /guest
RUN sh /guest/host.sh

FROM scratch
COPY --from=host /out /
