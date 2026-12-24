#!/bin/sh
# Builds /boot/pytty-initramfs: busybox and the drivers that the root disk needs.
set -eu
version=$(ls /lib/modules)
work=$(mktemp -d)
mkdir -p "$work/bin" "$work/dev" "$work/proc" "$work/sys" "$work/root"
cp /bin/busybox "$work/bin/busybox"
modprobe --set-version "$version" --show-depends --all \
    virtio_pci virtio_blk virtio_net virtio_console virtio_rng ext4 crc32c_generic 2>/dev/null \
    | sed -n 's/^insmod \([^ ]*\).*/\1/p' | awk '!seen[$0]++' > "$work/order"
: > "$work/modules"
while read -r module; do
    name=$(basename "$module" | sed 's/\.\(xz\|zst\)$//')
    case $module in
        *.xz) xz -dc "$module" ;;
        *.zst) zstd -dqc "$module" ;;
        *) cat "$module" ;;
    esac > "$work/$name"
    echo "$name" >> "$work/modules"
done < "$work/order"
rm "$work/order"
test -s "$work/modules"
install -m 0755 /usr/local/lib/pytty/initramfs-init "$work/init"
(cd "$work" && find . | cpio --quiet -o -H newc | gzip -9) > /boot/pytty-initramfs
rm -rf "$work"
