#!/usr/bin/env bash
# Runs inside pytty-linux:dev, privileged (bubblewrap): builds the Flatpak from
# apps/linux/flatpak/com.perkelelabs.PyTTY.yml with runtimes from Flathub, exports
# build/linux/packages/pytty.flatpak and lints the manifest and repo with flatpak-builder-lint.
# The lint shows only new findings: apps/linux/flatpak/lint-exceptions.json excepts the known
# ones (docs/linux.md#before-publishing). Findings do not stop the build, because Flathub can
# add a check at any time. PYTTY_NO_FLATPAK_LINT=1 skips the lint (`just install-fast`).
# Runtimes, build state and the repo live in /flatpak (a named volume), never in the repo.
set -euo pipefail

manifest=apps/linux/flatpak/com.perkelelabs.PyTTY.yml
exceptions=apps/linux/flatpak/lint-exceptions.json
state=/flatpak
out=/src/build/linux/packages
mkdir -p "$out" "$state"

flatpak remote-add --if-not-exists flathub https://dl.flathub.org/repo/flathub.flatpakrepo
flatpak install -y --noninteractive flathub org.flatpak.Builder >/dev/null
flatpak-builder --force-clean --install-deps-from=flathub --state-dir="$state/state" \
    --repo="$state/repo" --default-branch=stable "$state/build" "$manifest"
flatpak build-bundle "$state/repo" "$out/pytty.flatpak" com.perkelelabs.PyTTY stable

# The linter downloads Flathub data with Python requests, which does not trust the
# container's CA bundle (for example the CA of a TLS-inspecting proxy). Without it, the
# linter silently uses its old bundled data.
lint() {
    flatpak run --filesystem=host-etc \
        --env=REQUESTS_CA_BUNDLE=/run/host/etc/pki/ca-trust/extracted/pem/tls-ca-bundle.pem \
        --command=flatpak-builder-lint org.flatpak.Builder \
        --exceptions --user-exceptions "$exceptions" "$@" || true
}
if [[ -z "${PYTTY_NO_FLATPAK_LINT:-}" ]]; then
    echo "== flatpak-builder-lint manifest"
    lint manifest "$manifest"
    echo "== flatpak-builder-lint repo"
    lint repo "$state/repo"
fi
ls -la "$out/pytty.flatpak"
