#!/usr/bin/env bash
# Linux CI steps (docs/ci.md#linux), on top of scripts/linux.sh: the same Fedora 44 image,
# volumes and commands as a local run, so `scripts/ci/linux.sh <step>` repeats a CI step.
#   scripts/ci/linux.sh disk                 (CI) frees disk space on the runner (Flatpak SDK, tests)
#   scripts/ci/linux.sh image [fedora|deb]   the build image (deb: Ubuntu, for .deb packages)
#   scripts/ci/linux.sh test                 workspace tests (not the render goldens) + desktop file
#   scripts/ci/linux.sh clippy               clippy for pytty-linux (the lint workflow does the rest)
#   scripts/ci/linux.sh goldens              render goldens (crates/pytty-render/tests/golden/linux)
#   scripts/ci/linux.sh screenshots [i/n]    every preset in apps/linux/screenshots -> build/linux
#                                            (i/n: only shard i of n, for example 1/2)
#   scripts/ci/linux.sh package rpm|deb|flatpak   install-tested package -> dist/
#   scripts/ci/linux.sh finish               (CI) hands the cached directories back to the runner
# On GitHub Actions `image` pulls the image from GHCR, tagged with its Dockerfile's hash (built
# and pushed when that tag is missing), and binds scripts/linux.sh's volumes to directories
# the workflow caches. Locally it builds the image, as scripts/linux.sh would (with
# SSL_CERT_FILE too).
set -euo pipefail
# shellcheck source=scripts/ci/lib.sh
source "$(dirname "$0")/lib.sh"
linux=$ROOT/scripts/linux.sh

step_image() {
  local name file
  case ${1:-fedora} in
    fedora) name=pytty-linux file=linux.Dockerfile ;;
    deb) name=pytty-linux-deb file=linux-deb.Dockerfile ;;
    *) usage ;;
  esac
  if ! on_ci; then
    docker_build "$file" "$name:dev"
    return
  fi
  # The tag covers the Dockerfile only: the images COPY nothing (add any file they ever do).
  local owner ref
  owner=$(echo "$GITHUB_REPOSITORY_OWNER" | tr '[:upper:]' '[:lower:]')
  ref=ghcr.io/$owner/$name:$(sha256sum "$ROOT/docker/$file" | cut -c1-16)-$(uname -m)
  echo "$GITHUB_TOKEN" | docker login ghcr.io -u "$GITHUB_ACTOR" --password-stdin >/dev/null
  if docker pull -q "$ref"; then
    echo "image: pulled $ref"
  else
    group "image: building $ref"
    docker build --label "org.opencontainers.image.source=$GITHUB_SERVER_URL/$GITHUB_REPOSITORY" \
      -f "$ROOT/docker/$file" -t "$ref" "$ROOT/docker"
    endgroup
    docker push -q "$ref" || echo "::warning::could not push $ref; the next run builds it again"
  fi
  docker tag "$ref" "$name:dev"
  export_env PYTTY_LINUX_PREBUILT 1
  export_env PYTTY_LINUX_IMAGE_TAG "${ref##*:}" # part of the build cache's key
  volumes
  dmabuf
}

# scripts/linux.sh's named volumes as binds of runner directories: the cargo registry and git
# checkouts where rust-cache looks (~/.cargo), the target dirs under target/, the Zig cache
# (Ghostty's packages) in ~/.cache/zig, the built libghostty-vt in ~/.cache/pytty.
volumes() {
  local volume dir
  for volume in pytty-cargo-registry="$HOME/.cargo/registry" pytty-cargo-git="$HOME/.cargo/git" \
    pytty-target="$ROOT/target/linux" pytty-target-deb="$ROOT/target/linux-deb" \
    pytty-zig-cache="$HOME/.cache/zig" pytty-ghostty-cache="$HOME/.cache/pytty"; do
    dir=${volume#*=}
    mkdir -p "$dir"
    docker volume create --driver local --opt type=none --opt o=bind --opt "device=$dir" "${volume%%=*}" >/dev/null
  done
}

# lavapipe exports dmabufs through /dev/udmabuf and the system dma-heap; without them the
# tests and screenshots use the offscreen path (PYTTY_NO_DMABUF).
dmabuf() {
  [[ -e /dev/udmabuf ]] || sudo modprobe udmabuf 2>/dev/null || true
  if [[ -e /dev/udmabuf && -e /dev/dma_heap/system ]]; then
    echo "dmabuf: /dev/udmabuf and /dev/dma_heap/system present"
  else
    echo "dmabuf: devices missing, offscreen rendering (PYTTY_NO_DMABUF=1)"
    export_env PYTTY_NO_DMABUF 1
  fi
}

step_test() { "$linux" test -- --skip golden_images; }

step_clippy() { "$linux" cargo clippy -p pytty-linux --all-targets -- -D warnings; }

# Failures leave <case>.actual.png and .diff.png in target/linux/tmp/golden/linux.
step_goldens() { "$linux" cargo test -p pytty-render --test golden; }

# Every preset, each in the environment its header comment names; all run even when one fails.
# With `i/n` every nth preset, from the ith.
step_screenshots() {
  local steps name style failed=() shard=${1:-1/1} index=0
  [[ $shard =~ ^([1-9][0-9]*)/([1-9][0-9]*)$ ]] || usage
  local part=${BASH_REMATCH[1]} parts=${BASH_REMATCH[2]}
  ((part <= parts)) || usage
  # The preset `web` shows the page. The container makes its folders as root: make the one that
  # the presets write to first.
  mkdir -p "$ROOT/build/linux"
  "$linux" web
  for steps in "$ROOT"/apps/linux/screenshots/*.steps; do
    ((index++ % parts == part - 1)) || continue
    name=$(basename "$steps" .steps)
    # again: the variables of a second run, for a preset that checks two desktops.
    local vars=(COMPOSITOR=weston) again=()
    style=dark
    case $name in
      quick | quick-screens | download | new-tab-profile | hotkey-size-sway) vars=(COMPOSITOR=sway) ;;
      scale) vars=(COMPOSITOR=sway PYTTY_SCALE=1.25) ;;
      x11 | lists | bad-command | command-args | profile-command | ended-quick | quick-x11 | timestamps-quick | find-quick | find-keys | editor | shortcuts | palette | hotkey-size-x11 | hotkey-profile-times | config-skip | config-fix | top-row-mouse | pane-menu | open-links | open-links-program | processes-close | activity | insert-path | insert-path-reason | web | run-file | tab-to-split) vars=(COMPOSITOR=x11) ;;
      agents-settings | agents-sidebar | key-sequences | navigation-mode | shortcuts-overlay | sidebar-divider | sidebar-look | sidebar-sort | sidebar-width | spaces-order | spaces-restore | spaces-sidebar) vars=(COMPOSITOR=x11) ;;
      # They need a tyttyy binary in the target volume, which CI does not have.
      machines | machines-move) continue ;;
      window-size | window-state | ended-state | timestamps-restore | file-manager) vars=(COMPOSITOR=mutter) ;;
      quick-gnome | notifications | insert-path-gnome | ext-install) vars=(COMPOSITOR=gnome) ;;
      quick-scale) vars=(COMPOSITOR=gnome PYTTY_MONITORS=1600x1000) ;;
      monitor-switch) vars=(COMPOSITOR=gnome "PYTTY_MONITORS=1600x1000 1280x800 1600x1200") ;;
      gnome-harness) vars=(COMPOSITOR=gnome "PYTTY_MONITORS=3200x2000 1500x900 800x1280") ;;
      hotkey) vars=(COMPOSITOR=x11 PYTTY_DESKTOP=GNOME) ;;
      # docker/input.sh has real keys and clicks on these two.
      menu-bar)
        vars=(COMPOSITOR=gnome)
        again=(COMPOSITOR=x11) ;;
      extension-gnome | extension-animation | extension-screen | hotkey-size-gnome | hotkey-size-screens) vars=(COMPOSITOR=gnome PYTTY_GNOME_EXTENSION=on) ;;
      # It needs the files of an older extension (its header says how to run it).
      extension-two) continue ;;
      # Only for GNOME Shell 46 (just linux screenshot-gnome46), which CI does not have.
      menu-bar-gnome46) continue ;;
      extension-later) vars=(COMPOSITOR=gnome PYTTY_GNOME_EXTENSION=off) ;;
      extension-install) vars=(COMPOSITOR=gnome PYTTY_MONITORS=1600x1500) ;;
      extension-rows) vars=(COMPOSITOR=gnome PYTTY_GNOME_EXTENSION=on PYTTY_MONITORS=1600x1500) ;;
      extension-scale)
        vars=(COMPOSITOR=gnome PYTTY_GNOME_EXTENSION=on PYTTY_MONITORS=1600x1000)
        again=(COMPOSITOR=gnome PYTTY_GNOME_EXTENSION=on PYTTY_MONITORS=3200x2000 PYTTY_SCALE=2) ;;
      hotkey-size-scale)
        vars=(COMPOSITOR=gnome PYTTY_GNOME_EXTENSION=on PYTTY_MONITORS=3200x2000 PYTTY_SCALE=2)
        again=(COMPOSITOR=gnome PYTTY_GNOME_EXTENSION=on PYTTY_MONITORS=3200x2000 PYTTY_SCALE=2 PYTTY_LAYOUT=physical) ;;
      extension-absent)
        vars=(COMPOSITOR=sway PYTTY_DESKTOP=KDE)
        again=(COMPOSITOR=x11 PYTTY_DESKTOP=GNOME) ;;
      window-place-absent)
        vars=(COMPOSITOR=sway PYTTY_DESKTOP=KDE PYTTY_LOG=info)
        again=(COMPOSITOR=x11 PYTTY_DESKTOP=GNOME PYTTY_LOG=info) ;;
      window-place-desk | window-place-quit) vars=(COMPOSITOR=gnome PYTTY_GNOME_EXTENSION=on PYTTY_MONITORS=1600x1000) ;;
      # A release build: the version of the workspace at a clean tag.
      update-notice) vars=(COMPOSITOR=weston "PYTTY_GIT_DESCRIBE=v$(workspace_version)-0-g0123456789") ;;
      restart-places) vars=(COMPOSITOR=gnome PYTTY_GNOME_EXTENSION=on PYTTY_LOG=info) ;;
      restart-unmap-first) vars=(COMPOSITOR=gnome PYTTY_GNOME_EXTENSION=on PYTTY_MONITORS=1600x1000 PYTTY_LOG=info) ;;
      restart-extension) vars=(COMPOSITOR=gnome PYTTY_GNOME_EXTENSION=on PYTTY_GNOME_EXTENSION_VERSION=4 PYTTY_LOG=info) ;;
      restart-extension-absent) vars=(COMPOSITOR=gnome PYTTY_LOG=info) ;;
      restart-extension-off) vars=(COMPOSITOR=gnome PYTTY_GNOME_EXTENSION=off PYTTY_GNOME_EXTENSION_VERSION=4 PYTTY_LOG=info) ;;
      # Weston, the default: Wayland without the extension.
      window-place-minimized) ;;
      window-place-many) vars=(COMPOSITOR=gnome PYTTY_GNOME_EXTENSION=on PYTTY_LOG=info "PYTTY_MONITORS=3200x2000 1500x900 800x1280") ;;
      window-place-*) vars=(COMPOSITOR=gnome PYTTY_GNOME_EXTENSION=on "PYTTY_MONITORS=3200x2000 1500x900 800x1280") ;;
      # Again with no GNOME Shell: Mutter has the schemas and gjs of GNOME.
      ext-uninstall)
        vars=(COMPOSITOR=gnome PYTTY_GNOME_EXTENSION=on)
        again=(COMPOSITOR=mutter) ;;
      a11y) vars+=(GTK_A11Y=atspi) ;;
      prefs) style=light ;;
    esac
    group "screenshot $name (${vars[*]}, $style)"
    env "${vars[@]}" "$linux" screenshot "$name" "" "$style" || failed+=("$name")
    endgroup
    if ((${#again[@]})); then
      group "screenshot $name (${again[*]}, $style)"
      env "${again[@]}" "$linux" screenshot "$name" "" "$style" || failed+=("$name (${again[*]})")
      endgroup
    fi
  done
  ((${#failed[@]} == 0)) || die "screenshot presets failed: ${failed[*]}"
}

# The package, install-tested by scripts/linux.sh, copied to dist/ under its release name.
step_package() {
  local kind=${1:-}
  case $kind in
    rpm | deb | flatpak) ;;
    *) usage ;;
  esac
  "$linux" package "$kind"
  local out=$ROOT/build/linux/packages
  local version arch files=()
  version=$(workspace_version)
  arch=$(uname -m)
  mkdir -p "$ROOT/dist"
  case $kind in
    rpm)
      files=("$out"/pytty-*.rpm)
      cp "${files[0]}" "$ROOT/dist/pytty-${version}-fedora44-${arch}.rpm"
      ;;
    deb)
      files=("$out"/pytty_*.deb)
      cp "${files[0]}" "$ROOT/dist/pytty-${version}-ubuntu26.04-${arch}.deb"
      ;;
    flatpak) cp "$out/pytty.flatpak" "$ROOT/dist/pytty-${version}-${arch}.flatpak" ;;
  esac
  ls -l "$ROOT/dist"
}

# The x64 runner image has about 1 GB free after the build image; the GNOME SDK of the
# Flatpak build needs 2.3 GB. Removes preinstalled SDKs the Linux jobs do not use.
step_disk() {
  on_ci || return 0
  df -h / | tail -1
  sudo rm -rf /usr/share/dotnet /usr/local/lib/android /opt/ghc /usr/local/.ghcup \
    /opt/hostedtoolcache/CodeQL /usr/share/swift
  df -h / | tail -1
}

# Files the containers wrote are root's; the cache steps after the job run as the runner user.
step_finish() {
  on_ci || return 0
  sudo chown -R "$(id -u):$(id -g)" "$HOME/.cargo" "$HOME/.cache/zig" "$HOME/.cache/pytty" "$ROOT/target" "$ROOT/build" 2>/dev/null || true
  df -h / | tail -1
}

case ${1:-} in
  disk | image | test | clippy | goldens | screenshots | package | finish) step=$1; shift; "step_$step" "$@" ;;
  *) usage ;;
esac
