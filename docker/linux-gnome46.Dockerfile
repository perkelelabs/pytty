# GNOME Shell 46.0 and Mutter 46.2 of Ubuntu 24.04, the GNOME of Ubuntu 24.04 desktops, for
# scripts/gnome46.sh. kukka itself (GTK 4.22) does not run here: it runs in the GNOME image of
# the harness and shares the Wayland socket and the session bus with this shell.
FROM ubuntu:24.04
ENV DEBIAN_FRONTEND=noninteractive
RUN apt-get update && apt-get install -y --no-install-recommends gnome-shell gjs dbus \
        libglib2.0-bin dconf-gsettings-backend dconf-service mesa-vulkan-drivers \
        libgl1-mesa-dri ca-certificates \
    && rm -rf /var/lib/apt/lists/*
