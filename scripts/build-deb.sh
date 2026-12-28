#!/usr/bin/env bash
# Build the .deb package inside an Ubuntu 22.04 container, so it runs on
# Ubuntu 22.04 and newer (and Debian 12 and newer) whatever distribution you
# build on. Needs podman or docker. The package is written to ./packages/.
set -euo pipefail
cd "$(dirname "$0")/.."
runner=$(command -v podman || command -v docker)
mkdir -p packages
"$runner" run --rm -v "$PWD:/src:ro,Z" -v "$PWD/packages:/out:Z" docker.io/library/ubuntu:22.04 bash -euc '
  export DEBIAN_FRONTEND=noninteractive
  apt-get update -qq
  apt-get install -y -qq libwebkit2gtk-4.1-dev build-essential curl wget file libxdo-dev libssl-dev \
    libayatana-appindicator3-dev librsvg2-dev pkg-config ca-certificates xz-utils >/dev/null
  curl -fsSL https://nodejs.org/dist/v22.14.0/node-v22.14.0-linux-x64.tar.xz | tar -xJ -C /opt
  export PATH=/opt/node-v22.14.0-linux-x64/bin:/root/.cargo/bin:$PATH
  curl -fsSL https://sh.rustup.rs | sh -s -- -y --profile minimal >/dev/null
  mkdir /build && cd /src
  tar --exclude=./node_modules --exclude=./dist --exclude=./src-tauri/target --exclude=./packages --exclude=./.git -cf - . | tar -xf - -C /build
  cd /build
  npm ci --no-audit --no-fund
  npm run tauri build -- --bundles deb
  cp src-tauri/target/release/bundle/deb/*.deb /out/
'
ls -la packages/*.deb
