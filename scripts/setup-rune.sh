#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
rev=86c9e3dfa3f930455ac4ecea2ae1ee7f7da1fe90
if [ ! -d .rune-sdk/.git ]; then git clone https://github.com/anomalyco/rune.git .rune-sdk; fi
git -C .rune-sdk fetch origin "$rev"
git -C .rune-sdk checkout --detach "$rev"
cargo install --path .rune-sdk/crates/rune-cli --root .tools --locked
.tools/bin/rune check --pins-only
