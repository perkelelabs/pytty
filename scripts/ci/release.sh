#!/usr/bin/env bash
# Release steps (docs/ci.md#release):
#   scripts/ci/release.sh version      the version and release tag: a v* tag must be v<workspace
#                                      version> (every package inherits [workspace.package]
#                                      version); any other ref is a dry run, tagged
#                                      v<version>-dry-run.<run number>
#   scripts/ci/release.sh draft <dir>  checks that the packages in <dir> carry the third-party
#                                      notices, writes <dir>/SHA256SUMS and creates (or refills)
#                                      the DRAFT GitHub release with every file in <dir>. It never
#                                      publishes: that is the owner's call.
# draft reads RELEASE_TAG, RELEASE_VERSION and RELEASE_DRY_RUN (the version step's outputs) and
# needs gh with a token that may write releases (GH_TOKEN).
set -euo pipefail
# shellcheck source=scripts/ci/lib.sh
source "$(dirname "$0")/lib.sh"

step_version() {
  local version tag dry_run=false
  version=$(workspace_version)
  [[ -n $version ]] || die "no version in Cargo.toml's [workspace.package]"
  if [[ ${GITHUB_REF_TYPE:-} == tag ]]; then
    tag=$GITHUB_REF_NAME
    [[ $tag == "v$version" ]] || die "tag $tag does not match the workspace version $version" \
      "(Cargo.toml, [workspace.package] version): set the version there, commit, and tag that" \
      "commit v<version>; or delete the tag"
  else
    tag=v$version-dry-run.${GITHUB_RUN_NUMBER:-0}
    dry_run=true
  fi
  printf 'version=%s\ntag=%s\ndry-run=%s\n' "$version" "$tag" "$dry_run" | tee -a "${GITHUB_OUTPUT:-/dev/null}"
}

# docs/licenses.md (Symbols Nerd Font and crate notices) in every package that can be listed
# here; the disk image is checked where it is built (scripts/ci/macos.sh dmg), the Flatpak
# installs it by its manifest.
notices() {
  local file listing
  for file in "$1"/*; do
    case $file in
      *.zip) listing=$(unzip -Z1 "$file") ;;
      *.deb) listing=$(dpkg-deb -c "$file") ;;
      *.rpm)
        command -v rpm >/dev/null || { echo "notices: $(basename "$file") not checked (no rpm here)"; continue; }
        listing=$(rpm -qlp "$file")
        ;;
      *) continue ;;
    esac
    grep -q 'licenses\.md' <<<"$listing" || die "$(basename "$file") has no licenses.md"
    echo "notices: $(basename "$file") ok"
  done
}

step_draft() {
  local dir=${1:-}
  [[ -d $dir ]] || usage
  local tag=${RELEASE_TAG:?} version=${RELEASE_VERSION:?} dry_run=${RELEASE_DRY_RUN:-false}
  notices "$dir"
  (cd "$dir" && rm -f SHA256SUMS && shasum -a 256 -- * >SHA256SUMS && cat SHA256SUMS)
  local files=("$dir"/*)
  # A draft for this tag (a re-run) gets the new files; a published release is never touched.
  local draft
  if draft=$(gh release view "$tag" --json isDraft --jq .isDraft 2>/dev/null); then
    [[ $draft == true ]] || die "release $tag is already published; not changing it"
    gh release upload "$tag" "${files[@]}" --clobber
  else
    local linux_notes="Linux packages: the .deb needs Ubuntu 26.04 or newer with GTK 4.22, the .rpm needs Fedora 44 or newer, and the .flatpak runs on Ubuntu 24.04 and other distributions."
    local notes=(--notes "$linux_notes" --generate-notes) title="pytty $version"
    if [[ $dry_run == true ]]; then
      title="pytty $version (dry run ${GITHUB_RUN_NUMBER:-})"
      notes=(--prerelease --notes "Dry run of .github/workflows/release.yml: every package, nothing published. Delete this draft.")
    fi
    gh release create "$tag" --draft --target "${GITHUB_SHA:-$(git -C "$ROOT" rev-parse HEAD)}" \
      --title "$title" "${notes[@]}" "${files[@]}"
  fi
  gh release view "$tag" --json url,isDraft,assets --jq '"\(.url) draft=\(.isDraft) assets=\(.assets | length)"'
}

case ${1:-} in
  version | draft) step=$1; shift; "step_$step" "$@" ;;
  *) usage ;;
esac
