#!/usr/bin/env bash
# Reproduce the pinned output with the historical Rust modules and Cargo.lock.
set -euo pipefail
repo=$(git rev-parse --show-toplevel)
prior=7840ace7a3833da97c4f57f9d7eb4eacc266759d
tests=$repo/src/rust/applications/forge-game-scout/tests
temp=$(mktemp -d)
trap 'rm -rf -- "$temp"' EXIT
git -C "$repo" archive "$prior" src/rust | tar -x -C "$temp"
for mapping in 'src/python/pixel-art/examples/room-one-scout.json art/room-one-scout.json' \
               'src/python/game-assets/examples/levels/room-one.json levels/room-one.json'; do
    read -r old current <<<"$mapping"
    git -C "$repo" show "$prior:$old" | cmp - "$tests/../assets/$current"
done
# The unrelated IDE UI package has a missing RowAction import on this revision.
# Compile the original playtest/mod.rs directly as the library, retaining every
# game source byte, dependency version, feature and checksum from the old lock.
manifest=$temp/src/rust/forge-ide-web/Cargo.toml
python3 - "$manifest" "$temp/src/rust/Cargo.lock" <<'PYTHON'
import sys
from pathlib import Path
manifest, lock = map(Path, sys.argv[1:])
text = manifest.read_text()
old = 'forge-ide-ui = { path = "../forge-ide-ui" }'
assert text.count(old) == 1
manifest.write_text(text.replace(old + "\n", "").replace("[lib]\n", '[lib]\npath = "src/playtest/mod.rs"\n'))
blocks = lock.read_text().split("[[package]]")
for i, block in enumerate(blocks):
    if block.startswith('\nname = "forge-ide-web"\n'):
        assert block.count(' "forge-ide-ui",\n') == 1
        blocks[i] = block.replace(' "forge-ide-ui",\n', "")
        break
else:
    raise ValueError("historical package missing")
lock.write_text("[[package]]".join(blocks))
PYTHON
export CARGO_TARGET_DIR="$temp/target"
cargo build --manifest-path "$manifest" --lib --locked --offline --release \
    --target wasm32-unknown-unknown --no-default-features
node "$tests/wire-parity.mjs" --capture "$CARGO_TARGET_DIR/wasm32-unknown-unknown/release/forge_ide_web.wasm" > "$temp/old.json"
cmp "$temp/old.json" "$tests/fixtures/pre-split-wire.json"
