#!/bin/sh
# Makes the files of the app in /out: kernel, initramfs, host.img and an empty home disk.
set -eu
version=$(ls /lib/modules)
mkdir -p /out /host/bin /host/lib/modules
cp /boot/vmlinuz-* /out/vmlinuz

# busybox loads only modules that are not compressed; the image compresses them again.
cp -a "/lib/modules/$version" /host/lib/modules/
rm -f "/host/lib/modules/$version/build" "/host/lib/modules/$version/source"
find /host/lib/modules -name '*.ko.xz' -exec xz -d {} +
depmod -b /host "$version"

cp /bin/busybox /host/bin/busybox
ln -s busybox /host/bin/modprobe
cp /usr/bin/tailscale /usr/sbin/tailscaled /host/bin/
install -m 0755 /guest/ports /guest/ts /guest/terminal /guest/home /guest/port /host/bin/
cp -a /guest/units /host/units
mksquashfs /host /out/host.img -quiet -no-progress -all-root -noappend

root=/initramfs
mkdir -p $root/bin $root/dev $root/proc $root/sys $root/root
cp /bin/busybox $root/bin/busybox
modprobe -d /host --set-version "$version" --show-depends --all \
    virtio_pci virtio_blk virtio_net virtio_console virtio_rng ext4 squashfs crc32c_generic \
    | sed -n 's/^insmod \([^ ]*\).*/\1/p' | awk '!seen[$0]++' | while read -r module; do
    cp "$module" $root/
    basename "$module"
done > $root/modules
test -s $root/modules
install -m 0755 /guest/initramfs-init $root/init
(cd $root && find . | cpio --quiet -o -H newc | gzip -9) > /out/initramfs

truncate -s 64G /home.raw
mke2fs -q -t ext4 -m 0 -E lazy_itable_init=1,lazy_journal_init=1 -L home /home.raw
qemu-img convert -c -O qcow2 /home.raw /out/home.qcow2
ls -la /out
