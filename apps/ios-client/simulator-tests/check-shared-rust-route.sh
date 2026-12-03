#!/bin/bash
set -euo pipefail

test_dir="$(cd "$(dirname "$0")" && pwd)"
scratch="$(mktemp -d)"
trap 'rm -f "$scratch/check-shared-rust-route"; rmdir "$scratch"' EXIT
xcrun --sdk macosx clang -fobjc-arc -Wall -Werror -framework Foundation -I "$test_dir/.." \
    "$test_dir/SharedRustRoute.m" -o "$scratch/check-shared-rust-route"
"$scratch/check-shared-rust-route"
