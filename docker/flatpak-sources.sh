#!/usr/bin/env bash
# Runs inside pytty-linux:dev: regenerates the Flatpak's offline sources.
# - cargo-sources.json from Cargo.lock (flatpak-builder-tools' flatpak-cargo-generator, pinned)
# - tyttyy-cargo-sources.json from tyttyy's Cargo.lock at the commit scripts/tyttyy.sh pins
# - zig-packages.json from Ghostty's own list at the commit libghostty-vt-sys pins, moved
#   under the `ghostty/` checkout (GHOSTTY_ZIG_SYSTEM_DIR in the manifest)
set -euo pipefail

out=apps/linux/flatpak
tools_rev=41c20aa10819cdb2a4f3ca171758a96d1955c018
ghostty=$(sed -n 's/^const GHOSTTY_COMMIT: &str = "\(.*\)";/\1/p' third_party/libghostty-vt-sys/build.rs)
tyttyy=$(scripts/tyttyy.sh commit)
manifest_tyttyy=$(awk '/perkelelabs\/tyttyy\.git/{found=1; next} found && /commit:/{print $2; exit}' "$out/com.perkelelabs.PyTTY.yml")
if [[ "$manifest_tyttyy" != "$tyttyy" ]]; then
    echo "error: $out/com.perkelelabs.PyTTY.yml pins tyttyy $manifest_tyttyy, scripts/tyttyy.sh pins $tyttyy" >&2
    exit 1
fi
work=$(mktemp -d)

curl -fsSL --retry 5 -A "$PYTTY_UA" "https://raw.githubusercontent.com/flatpak/flatpak-builder-tools/$tools_rev/cargo/flatpak-cargo-generator.py" \
    -o "$work/flatpak-cargo-generator.py"
python3 -I "$work/flatpak-cargo-generator.py" Cargo.lock -o "$out/cargo-sources.json"

curl -fsSL --retry 5 -A "$PYTTY_UA" "https://raw.githubusercontent.com/perkelelabs/tyttyy/$tyttyy/Cargo.lock" \
    -o "$work/tyttyy.Cargo.lock"
python3 -I "$work/flatpak-cargo-generator.py" "$work/tyttyy.Cargo.lock" -o "$out/tyttyy-cargo-sources.json"

curl -fsSL --retry 5 -A "$PYTTY_UA" "https://raw.githubusercontent.com/ghostty-org/ghostty/$ghostty/flatpak/zig-packages.json" -o "$work/zig.json"
python3 -I - "$work/zig.json" "$out/zig-packages.json" <<'PY'
import json, sys
sources = json.load(open(sys.argv[1]))
for source in sources:
    source["dest"] = "ghostty/" + source["dest"]
json.dump(sources, open(sys.argv[2], "w"), indent=2)
PY
echo "cargo-sources.json: $(python3 -c "import json; print(len(json.load(open('$out/cargo-sources.json'))))" ) sources"
echo "tyttyy-cargo-sources.json: $(python3 -c "import json; print(len(json.load(open('$out/tyttyy-cargo-sources.json'))))" ) sources (tyttyy $tyttyy)"
echo "zig-packages.json: $(python3 -c "import json; print(len(json.load(open('$out/zig-packages.json'))))" ) sources (Ghostty $ghostty)"
