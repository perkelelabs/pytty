#!/usr/bin/env bash
# Whether this run should count as touching the given paths (git pathspecs): for jobs that a
# pull request only needs when it changes them, such as packaging. Prints `<name>=true|false`
# and adds it to the step's outputs. Anything but a pull request counts as a change; a pull
# request is its merge commit against the base (checkout with fetch-depth: 2).
#   scripts/ci/changes.sh <name> <pathspec>...
set -euo pipefail
# shellcheck source=scripts/ci/lib.sh
source "$(dirname "$0")/lib.sh"
(($# >= 2)) || usage
name=$1
shift

changed=true
# A diff that fails (history too shallow) counts as a change too.
if [[ ${GITHUB_EVENT_NAME:-} == pull_request ]] && git -C "$ROOT" diff --quiet HEAD^1 HEAD -- "$@"; then
  changed=false
fi
echo "$name=$changed"
if [[ -n ${GITHUB_OUTPUT:-} ]]; then echo "$name=$changed" >>"$GITHUB_OUTPUT"; fi
