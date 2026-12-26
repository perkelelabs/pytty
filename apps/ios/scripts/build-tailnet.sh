#!/usr/bin/env bash
# Builds tailnet/ (Tailscale as a library) with a pinned Go of its own.
#   build-tailnet.sh iphoneos|iphonesimulator -> build/tailnet/<sdk>/{libtailnet.a,tailnet.h}
#   build-tailnet.sh test                     runs its tests on the Mac
set -euo pipefail
go=1.27.5
sum=fc3e42ad253316ca380b8c79650e5949a2070035240bcba14020400eef19d2b0
sdk=$1
ios=$(cd "$(dirname "$0")/.." && pwd)
build=$ios/build/tailnet
if [[ ! -x $build/go-$go/bin/go ]]; then
  mkdir -p "$build"
  archive=$build/go$go.darwin-arm64.tar.gz
  curl -fL -A 'pytty-dev (https://github.com/perkelelabs/pytty)' -o "$archive" \
    "https://go.dev/dl/$(basename "$archive")"
  shasum -a 256 -c <<<"$sum  $archive"
  rm -rf "$build/go" "$build/go-$go"
  tar -xzf "$archive" -C "$build"
  mv "$build/go" "$build/go-$go"
  rm "$archive"
fi
export GOROOT=$build/go-$go GOPATH=$build/gopath GOCACHE=$build/cache GOENV=off GOFLAGS=-mod=readonly \
  GOTOOLCHAIN=local GOTELEMETRY=off
if [[ $sdk == test ]]; then
  cd "$ios/tailnet"
  test -z "$("$GOROOT/bin/gofmt" -l . | tee /dev/stderr)"
  "$GOROOT/bin/go" vet .
  exec "$GOROOT/bin/go" test -race -count=5 .
fi
case $sdk in
  iphoneos) minimum=-mios-version-min=26.0 ;;
  iphonesimulator) minimum=-mios-simulator-version-min=26.0 ;;
esac
export GOOS=ios GOARCH=arm64 CGO_ENABLED=1
CC="$(xcrun --sdk "$sdk" --find clang) -arch arm64 -isysroot $(xcrun --sdk "$sdk" --show-sdk-path) $minimum"
export CC CGO_CFLAGS="-O2 -g0"
# What an app does not need: feature/featuretags of Tailscale lists all of them.
omit=(ace acme advertiseexitnode advertiseroutes appconnectors aws bird capture captiveportal clientmetrics
  clientupdate cloud colorable conn25 connreject debug debugeventbus debugportmapper desktop_sessions
  dnsresolvecache doctor drive exitnodehealth favorites hujsonconf identityfederation kube logtail netlog oauthkey
  outboundproxy osrouter portlist posture qrcodes relayserver remoteconfig routecheck runtimemetrics serve
  serviceclientprefs ssh syslog syspolicy taildrop tap tpm unixsocketidentity useexitnode usermetrics
  useroutes wakeonlan webbrowser webclient)
tags=$(printf 'ts_omit_%s,' "${omit[@]}")
mkdir -p "$build/$sdk"
cd "$ios/tailnet"
"$GOROOT/bin/go" build -trimpath -tags "${PYTTY_TAILNET_TAGS-${tags%,}}" -ldflags '-s -w' -buildmode=c-archive \
  -o "$build/$sdk/libtailnet.a" .
cp tailnet.h "$build/$sdk/"
