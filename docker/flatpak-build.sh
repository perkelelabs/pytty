#!/usr/bin/env bash
# Runs inside kukka-linux:dev, privileged (bubblewrap): builds the Flatpak from
# apps/linux/flatpak/dev.kukka.Kukka.yml with runtimes from Flathub, exports
# build/linux/packages/kukka.flatpak and lints the manifest and repo with flatpak-builder-lint.
# Runtimes, build state and the repo live in /flatpak (a named volume), never in the repo.
set -euo pipefail

manifest=apps/linux/flatpak/dev.kukka.Kukka.yml
state=/flatpak
out=/src/build/linux/packages
mkdir -p "$out" "$state"

flatpak remote-add --if-not-exists flathub https://dl.flathub.org/repo/flathub.flatpakrepo
flatpak install -y --noninteractive flathub org.flatpak.Builder >/dev/null
flatpak-builder --force-clean --install-deps-from=flathub --state-dir="$state/state" \
    --repo="$state/repo" --default-branch=stable "$state/build" "$manifest"
flatpak build-bundle "$state/repo" "$out/kukka.flatpak" dev.kukka.Kukka stable

echo "== flatpak-builder-lint manifest"
flatpak run --command=flatpak-builder-lint org.flatpak.Builder --exceptions manifest "$manifest" || true
echo "== flatpak-builder-lint repo"
flatpak run --command=flatpak-builder-lint org.flatpak.Builder --exceptions repo "$state/repo" || true
ls -la "$out/kukka.flatpak"
