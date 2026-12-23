#!/bin/bash
# Builds Conefin and its installer into dist/. MAKENSIS and NSISDIR can point to a local copy of NSIS 3.
set -euo pipefail
cd "$(dirname "$0")/.."
# No local paths in the published binary.
cargo build --release --config "target.x86_64-pc-windows-msvc.rustflags=['--remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=cargo', '--remap-path-prefix=$PWD=conefin']"
mkdir -p dist
# Copy then rename: a running version is left untouched.
cp target/x86_64-pc-windows-msvc/release/conefin.exe dist/.new.exe
mv dist/.new.exe dist/Conefin.exe
installer/vlc.sh
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
"${MAKENSIS:-makensis}" -V2 -DVERSION="$version" -DOUT="${OUT:-../dist/Conefin-Setup.exe}" "$@" installer/conefin.nsi
