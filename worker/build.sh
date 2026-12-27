#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")"

export PATH="$HOME/.cargo/bin:$PATH"

# Ensure a rustup toolchain with wasm32-unknown-unknown is ahead of Homebrew rustc.
if command -v rustup >/dev/null 2>&1; then
  if rustup run 1.89.0 rustc --version >/dev/null 2>&1; then
    export RUSTUP_TOOLCHAIN=1.89.0
  fi
  export PATH="$(dirname "$(rustup which rustc)"):$PATH"
fi

if ! command -v worker-build >/dev/null 2>&1; then
  echo "worker-build is required: cargo install worker-build" >&2
  exit 1
fi

exec worker-build --release "$@"
