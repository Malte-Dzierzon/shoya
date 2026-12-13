#!/bin/sh
# Install versioned hooks for this checkout. Run once per worktree
# (git config is per-checkout, so every new Orca worktree needs it).
# Orca repo setup script (per-repo setting in the Orca UI): sh .githooks/install.sh
set -eu

ROOT=$(cd "$(dirname "$0")/.." && pwd)
git -C "$ROOT" config core.hooksPath .githooks
echo "hooks: core.hooksPath=.githooks ($ROOT)"
