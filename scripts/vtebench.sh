#!/usr/bin/env bash
# vtebench (https://github.com/alacritty/vtebench) for phase V of the bench scripts
# (docs/performance.md). Its source and binary stay in the build directory, not in the repo.
#   scripts/vtebench.sh build DIR   gets the pinned commit with git and builds it with cargo:
#                                   DIR/vtebench and its default workloads in DIR/benchmarks.
#                                   Does nothing when DIR has the pinned build already.
#   scripts/vtebench.sh table DAT   the table of a `vtebench --dat DAT` run: for each workload
#                                   the mean time of one sample in ms (lower is better), the
#                                   90th percentile, the standard deviation and the samples
set -euo pipefail

# master of 2025-01-09 (v0.3.1-19-gead8003): the 12 default workloads.
VTEBENCH_COMMIT=ead80032e57dee2e75f0b51f2ea67528647d9944

build() {
  local dir=$1
  [[ -x $dir/vtebench && $(cat "$dir/commit" 2>/dev/null) == "$VTEBENCH_COMMIT" ]] && return
  rm -rf "$dir"
  mkdir -p "$dir"
  git -c http.userAgent='pytty-dev (https://github.com/perkelelabs/pytty)' \
    clone --quiet https://github.com/alacritty/vtebench "$dir/src"
  git -C "$dir/src" -c advice.detachedHead=false checkout --quiet "$VTEBENCH_COMMIT"
  # DIR can be in the target/ of this repo: keep cargo from taking the clone into its workspace.
  echo '[workspace]' >>"$dir/src/Cargo.toml"
  cargo build --release --locked --manifest-path "$dir/src/Cargo.toml" --target-dir "$dir/target"
  cp "$dir/target/release/vtebench" "$dir/vtebench"
  cp -R "$dir/src/benchmarks" "$dir/benchmarks"
  # macOS ps pads the tty name with a space, and /bin/sh does not split a redirect word.
  [[ $(uname) != Darwin ]] || grep -rl 'ps -o tty=' "$dir/benchmarks" |
    xargs perl -pi -e 's/(ps -o tty= -p \$\$)/$1 | tr -d " "/'
  echo "$VTEBENCH_COMMIT" >"$dir/commit"
}

# The .dat file has the workload names on its first line, then one line per sample with a
# column per workload (ms, `_` when that workload has no more samples). The 90th percentile
# is the nearest rank, as vtebench prints it.
table() {
  local dat=$1 column=0 name
  [[ -f $dat ]] || { echo "  (no result: $dat is missing)"; return; }
  for name in $(head -1 "$dat"); do
    column=$((column + 1))
    awk -v c=$column 'NR > 1 && $c != "_" { print $c }' "$dat" | sort -n | awk -v name="$name" '
      { v[NR] = $1; sum += $1 }
      END {
        mean = sum / NR
        for (i = 1; i <= NR; i++) squares += (v[i] - mean) ^ 2
        stddev = NR > 1 ? sqrt(squares / (NR - 1)) : 0
        printf "%s %.2f %d %.2f %d\n", name, mean, v[int((NR * 90 + 99) / 100)], stddev, NR
      }'
  done | awk '
    { printf "  %-30s %7.2f ms (p90 %d ms, +-%.2f ms, %d samples)\n", $1, $2, $3, $4, $5; sum += $2 }
    END { printf "  %-30s %7.2f ms\n", "sum of the means", sum }'
}

[[ $# == 2 && ($1 == build || $1 == table) ]] || { sed -n '2,9p' "$0" >&2; exit 2; }
"$@"
