#!/usr/bin/env bash
# In the container of the Connect IQ SDK: builds the app for one watch.
#   build.sh <device> <address of pytty> <folder for the result> [options of monkeyc]
# The device `store` makes a package for all watches, for a beta app in the Connect IQ store.
set -euo pipefail
device=$1 address=$2 out=$3
shift 3
cd "$(dirname "$0")"
# The key signs the app. It stays on this computer: an update of an installed app needs the same.
key=/key/developer_key.der
if [[ ! -s $key ]]; then
    openssl genrsa 4096 2>/dev/null | openssl pkcs8 -topk8 -inform PEM -outform DER -nocrypt -out "$key"
    chmod 600 "$key"
fi
work=$(mktemp -d)
cp -r . "$work/app"
# The address is private, so it is only in the build.
python3 - "$work/app/resources/settings/settings.xml" "$address" <<'PY' 2>/dev/null || perl -0pi -e 'BEGIN { $a = pop } s{(id="server" type="string">)}{$1$a}' "$work/app/resources/settings/settings.xml" "$address"
import sys
from xml.sax.saxutils import escape
text = open(sys.argv[1]).read()
open(sys.argv[1], "w").write(text.replace('id="server" type="string">', 'id="server" type="string">' + escape(sys.argv[2])))
PY
mkdir -p "$out"
if [[ $device == store ]]; then
    # A beta app of the store has its own number, which a released app cannot take over.
    sed -i 's/5d0b7f7e-3c52-4b0e-9a63-2a1f60c7d8e4/c1f6b0a2-7e0d-4d57-8a35-9be4720d6f13/' "$work/app/manifest.xml"
    monkeyc -f "$work/app/monkey.jungle" -e -o "$work/pytty.iq" -y "$key" -w "$@"
    cp "$work/pytty.iq" "$out/pytty.iq"
else
    monkeyc -f "$work/app/monkey.jungle" -d "$device" -o "$work/pytty.prg" -y "$key" -w "$@"
    cp "$work/pytty.prg" "$out/pytty-$device.prg"
fi
rm -rf "$work"
