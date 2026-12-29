# Build and test image of the watch app (scripts/wear.sh): the Android SDK and NDK, Rust, and an
# emulator with Wear OS. The repo is bind-mounted at /src; caches live in named volumes.
ARG BASE=docker.io/library/debian:trixie-slim
FROM ${BASE}

# The libraries after `git` are those of the emulator, also when it has no window.
RUN apt-get update && apt-get install -y --no-install-recommends \
        ca-certificates curl unzip xz-utils openjdk-21-jdk-headless gcc libc6-dev python3 git \
        libx11-6 libx11-xcb1 libxcb1 libxext6 libxi6 libxrender1 libxtst6 libxdamage1 libxcomposite1 \
        libxkbfile1 libxcb-cursor0 libpulse0 libnss3 libnspr4 libdrm2 libgbm1 libgl1 libegl1 \
        libdbus-1-3 libasound2t64 libbsd0 libxrandr2 libxfixes3 libxkbcommon0 libsm6 libice6 \
    && rm -rf /var/lib/apt/lists/*

ENV ANDROID_HOME=/opt/android
ENV ANDROID_NDK_HOME=$ANDROID_HOME/ndk/29.0.14206865 \
    PATH=$ANDROID_HOME/cmdline-tools/latest/bin:$ANDROID_HOME/platform-tools:$ANDROID_HOME/emulator:$PATH
RUN mkdir -p $ANDROID_HOME/cmdline-tools \
    && curl -fsSL -o /tmp/tools.zip https://dl.google.com/android/repository/commandlinetools-linux-17093898_latest.zip \
    && unzip -q /tmp/tools.zip -d $ANDROID_HOME/cmdline-tools \
    && mv $ANDROID_HOME/cmdline-tools/cmdline-tools $ANDROID_HOME/cmdline-tools/latest \
    && rm /tmp/tools.zip \
    && (yes || true) | sdkmanager --licenses >/dev/null \
    && sdkmanager --install "platform-tools" "platforms;android-37.0" "build-tools;36.0.0" \
        "ndk;29.0.14206865" >/dev/null
RUN sdkmanager --install "emulator" "system-images;android-37.2;android-wear-signed;x86_64" >/dev/null

ARG GRADLE_VERSION=9.9.4
RUN curl -fsSL -o /tmp/gradle.zip https://services.gradle.org/distributions/gradle-${GRADLE_VERSION}-bin.zip \
    && unzip -q /tmp/gradle.zip -d /opt && rm /tmp/gradle.zip \
    && ln -s /opt/gradle-${GRADLE_VERSION}/bin/gradle /usr/local/bin/gradle

ENV RUSTUP_HOME=/usr/local/rustup \
    CARGO_HOME=/usr/local/cargo \
    CARGO_TARGET_DIR=/target \
    GRADLE_USER_HOME=/gradle \
    PATH=/usr/local/cargo/bin:$PATH
RUN curl -fsSL https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain stable \
        --component clippy,rustfmt \
        --target aarch64-linux-android,armv7-linux-androideabi,x86_64-linux-android \
    && rustc --version

WORKDIR /src
