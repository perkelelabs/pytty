#!/usr/bin/env bash
# Puts the QEMU frameworks of a pinned UTM release into build/qemu/<iphoneos|iphonesimulator>.
#   qemu-aarch64-softmmu  compiles the code of the guest (UTM.ipa); needs JIT
#   qemu-aarch64-tcti     interprets it (UTM-SE.ipa); runs everywhere
set -euo pipefail
version=v5.0.9
sums="fd7c704dfc1b748b3d5ef05657eea06a34a775f83bd645594a8952ed6f71a7b5  UTM.ipa
25365246e22a6875423a3aeca5ccf708f91a30f21b33037d4f70533704b2d4a0  UTM-SE.ipa"
ios=$(cd "$(dirname "$0")/.." && pwd)
out=$ios/build/qemu
[[ $(cat "$out/version" 2>/dev/null) == "$version" ]] && exit 0
downloads=${PYTTY_UTM_DOWNLOADS:-$ios/build/utm}
mkdir -p "$downloads"
cd "$downloads"
for file in UTM.ipa UTM-SE.ipa; do
  [[ -f $file ]] || curl -fL -A 'pytty-dev (https://github.com/perkelelabs/pytty)' -o "$file" \
    "https://github.com/utmapp/UTM/releases/download/$version/$file"
done
shasum -a 256 -c <<<"$sums"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
unzip -q UTM.ipa 'Payload/*.app/Frameworks/*' -d "$work/jit"
unzip -q UTM-SE.ipa 'Payload/*.app/Frameworks/qemu-aarch64-softmmu.framework/*' -d "$work/se"
jit=$(echo "$work"/jit/Payload/*.app/Frameworks)
se=$(echo "$work"/se/Payload/*.app/Frameworks)

rm -rf "$out"
mkdir -p "$out/iphoneos"
# QEMU and every framework that it needs.
copy() {
  local name=$1 needed
  [[ -d $out/iphoneos/$name.framework ]] && return
  cp -R "$jit/$name.framework" "$out/iphoneos/"
  rm -rf "$out/iphoneos/$name.framework/_CodeSignature"
  for needed in $(otool -L "$jit/$name.framework/$name" | sed -n 's|.*@rpath/\(.*\)\.framework/.*|\1|p'); do
    copy "$needed"
  done
}
copy qemu-aarch64-softmmu
tcti=$out/iphoneos/qemu-aarch64-tcti.framework
mkdir "$tcti"
cp "$se/qemu-aarch64-softmmu.framework/qemu-aarch64-softmmu" "$tcti/qemu-aarch64-tcti"
cp "$se/qemu-aarch64-softmmu.framework/Info.plist" "$tcti/"
install_name_tool -id @rpath/qemu-aarch64-tcti.framework/qemu-aarch64-tcti "$tcti/qemu-aarch64-tcti" 2>/dev/null
plutil -replace CFBundleExecutable -string qemu-aarch64-tcti "$tcti/Info.plist"
plutil -replace CFBundleIdentifier -string com.perkelelabs.qemu-aarch64-tcti "$tcti/Info.plist"

# The simulator runs the same code when the platform in the header says so.
cp -R "$out/iphoneos" "$out/iphonesimulator"
for framework in "$out"/iphonesimulator/*.framework; do
  binary=$framework/$(basename "$framework" .framework)
  vtool -set-build-version iossim 26.0 26.0 -replace -output "$binary" "$binary" 2>/dev/null
done
echo "$version" >"$out/version"
