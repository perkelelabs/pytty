# GNOME session checks (`COMPOSITOR=mutter` and `gnome`, see session.sh): the Linux image with
# headless Mutter (window placement, size limits and the automatic maximize as on GNOME,
# gdctl for monitor scales) and GNOME Shell (the top bar). A separate image: Mutter brings
# gnome-settings-daemon and its schemas, which change the GNOME shortcut checks of the
# `hotkey` preset, and the tag kukka-linux:dev must stay without them.
FROM kukka-linux:dev
RUN dnf -y install --setopt=install_weak_deps=False mutter gnome-shell && dnf clean all
