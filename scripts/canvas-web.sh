#!/usr/bin/env bash
# Build the canvas for the browser into target/canvas-dist (index.html,
# .js loader, .wasm). Needs trunk (`cargo install trunk --locked`); adds the
# wasm32 target to the toolchain on first run. The box serves the result:
# helmsman-plc --ui target/canvas-dist (scripts/pi-deploy-plc.sh installs it).
# The wasm, js and html get .gz (and .br, with the brotli CLI) siblings the
# box sends to a browser that accepts them (api/ui.rs).
set -euo pipefail
cd "$(dirname "$0")/.."
command -v trunk >/dev/null || { echo "needs trunk: cargo install trunk --locked" >&2; exit 1; }
rustup target add wasm32-unknown-unknown >/dev/null
cd crates/helmsman-canvas
# release-wasm: the workspace Cargo.toml's size-tuned profile for the browser.
trunk build --release --cargo-profile release-wasm --dist ../../target/canvas-dist
../../scripts/patch-wasm-size.sh ../../target/canvas-dist
../../scripts/precompress-dist.sh ../../target/canvas-dist
