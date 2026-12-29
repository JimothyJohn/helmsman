#!/usr/bin/env bash
# CI's Rust: the version, components and targets rust-toolchain.toml pins,
# plus the targets given as arguments (a release build's). One place holds
# the version, so a new Rust release reaches CI by a pull request that
# changes that file (.github/dependabot.yml), never under an open one:
# on 2026-12-25 Rust 1.101's new lints turned every PR red.
# Needs rustup, which every GitHub-hosted runner we use has.
set -euo pipefail
cd "$(dirname "$0")/.."
export RUSTUP_MAX_RETRIES=10
# With no name, rustup installs what rust-toolchain.toml asks for.
rustup toolchain install --profile minimal --no-self-update
if [ "$#" -gt 0 ]; then rustup target add "$@"; fi
rustc --version
