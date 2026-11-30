# Recipes for the Linux app (`just linux <recipe>`). The builds run in Docker
# (scripts/linux.sh), so most of them also run on macOS.

# The same settings as in the justfile: a module does not inherit them.
set shell := ["bash", "-euo", "pipefail", "-c"]
set positional-arguments

# Build kukka-linux in Docker
build:
    scripts/linux.sh build

# Run the workspace tests in Docker
test:
    scripts/ci/linux.sh test

# Compare the renderer against the Linux golden images
goldens:
    scripts/ci/linux.sh goldens

# Headless Linux screenshot of a preset in apps/linux/screenshots -> build/linux/
screenshot name="tour":
    scripts/linux.sh screenshot "$1"

# Headless Linux screenshot of a preset against GNOME Shell 46 of Ubuntu 24.04 -> build/linux/
screenshot-gnome46 name:
    scripts/gnome46.sh "$1"

# Build the .deb (Ubuntu 26.04, GTK 4.22) and install-test it -> dist/
deb:
    scripts/ci/linux.sh package deb

# Build the .rpm (Fedora 44) and install-test it -> dist/
rpm:
    scripts/ci/linux.sh package rpm

# Build the Flatpak bundle (GNOME 51 runtime) and install-test it -> dist/
flatpak:
    scripts/ci/linux.sh package flatpak

# Build all Linux packages -> dist/
packages: deb rpm flatpak

# Install for daily use (the Flatpak from dist/, per user)
[linux]
install: flatpak install-flatpak

# Install dist/'s Flatpak bundle for this user, runtime from Flathub
[linux]
install-flatpak:
    flatpak remote-add --user --if-not-exists flathub https://dl.flathub.org/repo/flathub.flatpakrepo
    flatpak install --user -y --reinstall --bundle "$(ls -t dist/kukka-*.flatpak | head -1)"

# Install dist/'s .deb with apt; needs GTK 4.22 (Ubuntu 26.04 or later)
[linux]
install-deb:
    sudo apt-get install -y "./$(ls -t dist/kukka_*.deb | head -1)"

# Show the version of the running kukka (the Flatpak)
[linux]
flatpak-status:
    flatpak run dev.kukka.Kukka status

# Show the version, the Flatpak commit and the date of the installed Flatpak
[linux]
flatpak-info:
    flatpak info --user dev.kukka.Kukka

# Remove kukka from this machine (the Flatpak and the .deb, whichever is installed)
[linux]
uninstall:
    -flatpak uninstall --user -y dev.kukka.Kukka
    -if dpkg -s kukka >/dev/null 2>&1; then sudo apt-get remove -y kukka; fi
