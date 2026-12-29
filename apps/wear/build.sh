#!/usr/bin/env bash
# Builds the watch app into a folder: apps/wear/build.sh <folder>. scripts/wear.sh runs it in its
# container.
set -euo pipefail
mkdir -p "$1"
out=$(cd "$1" && pwd)
cd "$(dirname "$0")/../.."
target=${CARGO_TARGET_DIR:-$PWD/target}
app=apps/wear/app/src/main
bin=$ANDROID_NDK_HOME/toolchains/llvm/prebuilt/linux-x86_64/bin

rm -rf "$app/jniLibs"
for abi in ${PYTTY_WEAR_ABIS:-arm64-v8a armeabi-v7a x86_64}; do
  # Many watches with a 64-bit processor run a system of 32 bits.
  case "$abi" in
    arm64-v8a) triple=aarch64-linux-android clang=aarch64-linux-android33-clang ;;
    armeabi-v7a) triple=armv7-linux-androideabi clang=armv7a-linux-androideabi33-clang ;;
    x86_64) triple=x86_64-linux-android clang=x86_64-linux-android33-clang ;;
    *) echo "unknown processor: $abi" >&2; exit 2 ;;
  esac
  name=${triple//-/_}
  export "CARGO_TARGET_${name^^}_LINKER=$bin/$clang" "CC_$name=$bin/$clang" "AR_$name=$bin/llvm-ar"
  cargo build --profile wear --target "$triple" -p pytty-wear-client
  mkdir -p "$app/jniLibs/$abi"
  cp "$target/$triple/wear/libpytty_wear_client.so" "$app/jniLibs/$abi/"
done

# The same fonts as in apps/web/build.sh.
name=adwaita-fonts-51.0
if [ ! -f "$target/$name/mono/AdwaitaMono-Regular.ttf" ]; then
  curl -fsSL --retry 5 -o "$target/$name.tar.xz" "https://download.gnome.org/sources/adwaita-fonts/51/$name.tar.xz"
  echo "fa104ae2c1b96580d322f563ffe8b2dfca5296b0eca4971efd2d8011405123d2  $target/$name.tar.xz" | sha256sum -c - >/dev/null
  tar -xJf "$target/$name.tar.xz" -C "$target"
fi
mkdir -p "$app/assets/fonts"
cp "$target/$name"/mono/AdwaitaMono-{Regular,Bold,Italic,BoldItalic}.ttf "$app/assets/fonts/"

cd apps/wear
gradle --no-daemon -q assembleDebug
cp app/build/outputs/apk/debug/app-debug.apk "$out/pytty-wear.apk"
ls -l "$out/pytty-wear.apk"
