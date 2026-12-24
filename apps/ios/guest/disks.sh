#!/bin/sh
# Makes the files of the app from the system in /system: kernel, initramfs and two disks.
set -eu
mkdir -p /out /empty
cp /system/boot/vmlinuz-* /out/vmlinuz
mv /system/boot/pytty-initramfs /out/initramfs
rm -rf /system/boot/* /system/.dockerenv
# Docker mounts these over the image, so the copy has them empty.
echo iphone > /system/etc/hostname
printf '127.0.0.1 localhost iphone\n::1 localhost\n' > /system/etc/hosts
printf 'nameserver 10.0.2.3\nnameserver 1.1.1.1\noptions timeout:2 attempts:2\n' > /system/etc/resolv.conf
mv /system/home /home-disk
mkdir -p /system/home /system/dev /system/proc /system/sys /system/run /system/tmp
disk() { # name source
    truncate -s 64G "/$1.raw"
    mke2fs -q -t ext4 -m 0 -E lazy_itable_init=1,lazy_journal_init=1 -L "$1" -d "$2" "/$1.raw"
    qemu-img convert -c -O qcow2 "/$1.raw" "/out/$1.qcow2"
    rm "/$1.raw"
}
disk system /system
disk home /home-disk
ls -la /out
