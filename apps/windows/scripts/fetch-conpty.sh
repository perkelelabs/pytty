#!/usr/bin/env bash
# Puts conpty.dll and OpenConsole.exe from Microsoft's Microsoft.Windows.Console.ConPTY NuGet
# package next to pytty.exe. pytty-pty prefers this sideloaded ConPTY (current Windows Terminal
# behaviour, grapheme-correct widths) over the older one built into kernel32.
#
# Usage: apps/windows/scripts/fetch-conpty.sh [target-triple] [profile]
#   defaults: x86_64-pc-windows-msvc debug   (aarch64-pc-windows-msvc for Windows on ARM)
# Output:  target/windows/<triple>/<profile>/{conpty.dll,OpenConsole.exe}
#
# The package is pinned by version and SHA-256 and cached under target/windows/conpty/.
# Bump both together; versions: https://www.nuget.org/packages/Microsoft.Windows.Console.ConPTY
set -euo pipefail

VERSION="1.25.260930003"
SHA256="02b07b349af66d801159bdf9e440d4a1ce78bb951f37fc8609731665afdae7ee"
UA='pytty-dev (https://github.com/perkelelabs/pytty)'

triple="${1:-x86_64-pc-windows-msvc}"
profile="${2:-debug}"
case "$triple" in
  x86_64-*) arch="x64" ;;
  aarch64-*) arch="arm64" ;;
  i686-*) arch="x86" ;;
  *) echo "unsupported target: $triple" >&2; exit 1 ;;
esac

root="$(cd "$(dirname "$0")/../../.." && pwd)"
target_dir="${CARGO_TARGET_DIR:-$root/target/windows}"
cache="$target_dir/conpty/$VERSION"
pkg="$cache/conpty.nupkg"
out="$target_dir/$triple/$profile"

# Hash via stdin: Git Bash's sha256sum prefixes the line with '\' when the path has backslashes.
sha256() {
  if command -v sha256sum >/dev/null; then sha256sum < "$1" | cut -d' ' -f1; else shasum -a 256 < "$1" | cut -d' ' -f1; fi
}

mkdir -p "$cache" "$out"
if [[ ! -f "$pkg" ]] || [[ "$(sha256 "$pkg")" != "$SHA256" ]]; then
  url="https://api.nuget.org/v3-flatcontainer/microsoft.windows.console.conpty/$VERSION/microsoft.windows.console.conpty.$VERSION.nupkg"
  curl -fsSL --retry 3 -A "$UA" -o "$pkg.part" "$url"
  actual="$(sha256 "$pkg.part")"
  if [[ "$actual" != "$SHA256" ]]; then
    echo "checksum mismatch for $url: $actual" >&2
    rm -f "$pkg.part"
    exit 1
  fi
  mv "$pkg.part" "$pkg"
fi

# A .nupkg is a zip (Git Bash on Windows may lack unzip; Python is on every runner).
extract() {
  if command -v unzip >/dev/null; then
    unzip -p "$pkg" "$1" > "$2"
  else
    "$(command -v python3 || command -v python)" -I -c \
      'import sys, zipfile; sys.stdout.buffer.write(zipfile.ZipFile(sys.argv[1]).read(sys.argv[2]))' "$pkg" "$1" > "$2"
  fi
}
# conpty.dll looks for OpenConsole.exe next to itself first.
extract "runtimes/win-$arch/native/conpty.dll" "$out/conpty.dll"
extract "build/native/runtimes/$arch/OpenConsole.exe" "$out/OpenConsole.exe"
echo "ConPTY $VERSION ($arch) -> $out"
