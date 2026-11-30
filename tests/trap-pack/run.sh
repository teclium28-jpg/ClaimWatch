#!/bin/sh
# Runs the Trap Pack runner (tests/trap_pack.rs) against the extracted pack.
#
#   tests/trap-pack/run.sh <inputs-dir> <YYYY-MM-DD> <zip-sha256>
#
# The run is MOCKED: no model is called. It removes any Gemini settings from the
# environment, and runs inside a network namespace (`unshare -rn`) when the
# machine allows it, so a hostile input cannot make anything leave the machine.
# The pack's EXPECTED.md and manifest.json are not needed and are never read.
set -eu

if [ "$#" -ne 3 ]; then
    echo "usage: $0 <inputs-dir> <YYYY-MM-DD> <zip-sha256>" >&2
    exit 2
fi

TRAP_PACK_DIR="$1"
TRAP_PACK_DATE="$2"
TRAP_PACK_ZIP_SHA256="$3"
export TRAP_PACK_DIR TRAP_PACK_DATE TRAP_PACK_ZIP_SHA256
unset GEMINI_API_KEY GEMINI_MODEL CLAIMWATCH_API_URL

cd "$(dirname "$0")/../.."

if command -v unshare >/dev/null 2>&1 && unshare -rn true 2>/dev/null; then
    exec unshare -rn cargo test --locked --offline --test trap_pack -- --nocapture
fi
echo "Network isolation is not available here, so this run is NOT isolated." >&2
exec cargo test --locked --offline --test trap_pack -- --nocapture
