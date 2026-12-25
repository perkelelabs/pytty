#!/bin/sh
# Runs in a container (system-image.sh): /in/<tar> -> /out/<name>.qcow2 and /out/<name>.json.
#   system.sh <tar> <name> <recipe>
set -eu
apt-get update -qq
apt-get install -y -qq --no-install-recommends e2fsprogs qemu-utils zstd jq >/dev/null
mkdir /system
case $1 in *.zst) zstd -dc "/in/$1" ;; *) cat "/in/$1" ;; esac | tar -x --numeric-owner --xattrs --xattrs-include='*' -C /system
rm -rf /system/.dockerenv /system/run/.containerenv
user=$(awk -F: '$3 == 1000 { print $1 }' /system/etc/passwd)
[ -n "$user" ] && [ -x /system/sbin/init ] && [ -x /system/usr/local/bin/tyttyy ] || {
    echo "the image needs a user 1000, systemd and /usr/local/bin/tyttyy" >&2
    exit 1
}
truncate -s 64G /system.raw
mke2fs -q -t ext4 -m 0 -E lazy_itable_init=1,lazy_journal_init=1 -L system -d /system /system.raw
qemu-img convert -c -O qcow2 -o compression_type=zstd /system.raw "/out/$2.qcow2"
sum=$(sha256sum "/out/$2.qcow2" | cut -d' ' -f1)
jq -n --arg file "$2.qcow2" --arg sha256 "$sum" --arg version "$3" --arg user "$user" \
    --argjson size "$(stat -c %s "/out/$2.qcow2")" \
    '{format: 1, version: $version, file: $file, size: $size, sha256: $sha256, user: $user}' >"/out/$2.json"
