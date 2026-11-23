# GNOME session checks (`COMPOSITOR=gnome`, see session.sh): the Linux image with a headless
# GNOME Shell (Mutter without layer-shell, as on GNOME desktops). A separate image, so that
# the GNOME schemas it brings do not change the other checks.
FROM kukka-linux:dev
RUN dnf -y install --setopt=install_weak_deps=False mutter gnome-shell && dnf clean all
