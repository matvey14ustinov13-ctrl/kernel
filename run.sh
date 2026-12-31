#!/bin/bash
# ===================================================================
#  run.sh - run kernel in QEMU
#  Run:  bash run.sh
# ===================================================================

set -e

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
cd "$SCRIPT_DIR"

if [ ! -f os.img ]; then
    echo "Error: os.img not found. Run build.sh first."
    exit 1
fi

echo "==> Starting QEMU..."
qemu-system-x86_64 -drive format=raw,file=os.img