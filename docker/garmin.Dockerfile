# The Connect IQ SDK of Garmin with its simulator, and a screen for it (docs/garmin.md). The base
# has the files of the watches, which Garmin gives only to its own SDK manager.
FROM ghcr.io/matco/connectiq-tester:v2.11.0
ENV DEBIAN_FRONTEND=noninteractive
RUN apt-get update -qq && apt-get install -y -qq --no-install-recommends \
        curl imagemagick openbox python3 xdotool tigervnc-standalone-server novnc websockify x11-utils >/dev/null \
    && rm -rf /var/lib/apt/lists/*
ENTRYPOINT []
