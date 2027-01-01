# shellcheck shell=bash
# Sourced by package.sh and install.sh after scripts/ci/lib.sh: what they need from WSL, from
# Windows and from the toolchain.

# The name of a target triple's architecture in the names of the packages.
package_arch() {
  case $1 in
    x86_64-pc-windows-msvc) echo x64 ;;
    aarch64-pc-windows-msvc) echo arm64 ;;
    *) die "$1 is not a target of the Windows app. Use x86_64-pc-windows-msvc or" \
      "aarch64-pc-windows-msvc" ;;
  esac
}

# cmd <command line>: runs it in cmd.exe. Its output is UTF-16 (/u), because the code page of
# the console does not have each character of a path. Runs in C:\, because cmd.exe cannot have
# a working directory in the Linux file system.
cmd() (
  cd "$(wslpath -u 'C:/')" || exit
  exe=$(command -v cmd.exe || echo "$PWD/Windows/System32/cmd.exe")
  "$exe" /d /u /c "$1" </dev/null | iconv -f UTF-16LE -t UTF-8 | tr -d '\r'
)

# The value of an environment variable of Windows.
windows_env() { cmd "set $1" | sed -n "s/^$1=//Ip"; }

# Stops unless this is WSL and it can start Windows programs.
require_windows() {
  command -v wslpath >/dev/null ||
    die "this works only in WSL. Run it in WSL on the Windows computer that gets pytty"
  [[ $(cmd 'echo pytty' 2>/dev/null) == pytty* ]] ||
    die "WSL cannot start Windows programs. Check [interop] in /etc/wsl.conf, run" \
      "'wsl.exe --shutdown' in Windows and open WSL again"
}

# Stops when a tool for the build of <triple> is missing, and names the command to run. It
# installs nothing: that would change the toolchain of the user.
require_tools() {
  local missing=() target
  command -v cargo-xwin >/dev/null || missing+=(cargo-xwin)
  for target in "$1" wasm32-unknown-unknown; do
    [[ -d $(rustc --print target-libdir --target "$target" 2>/dev/null) ]] ||
      missing+=("the Rust target $target")
  done
  if ((${#missing[@]})); then
    printf 'missing: %s\n' "${missing[@]}" >&2
    echo "to install: just windows setup $1" >&2
  fi
  if [[ $(zig version 2>/dev/null) != 0.16.* ]]; then
    missing+=(zig)
    echo "missing: Zig 0.16 (found: $(zig version 2>/dev/null || echo none))" >&2
    echo "to install: the commands in docs/building.md, \"Linux dev machine\", step 4" >&2
  fi
  ((${#missing[@]} == 0)) ||
    die "the Windows cross toolchain is not complete. Install what is missing, as above," \
      "and run the same command again"
}
