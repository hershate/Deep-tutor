#!/usr/bin/env bash
set -euo pipefail
case "${1:-}" in
  fmt) export RUSTUP_TOOLCHAIN=1.99.1-x86_64-pc-windows-msvc ;;
  *) export RUSTUP_TOOLCHAIN=1.99.1-x86_64-pc-windows-gnu ;;
esac
exec cargo "$@"
