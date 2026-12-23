#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
ref=$(realpath "${1:-../NOCA-reference}")
mkdir -p target/inventory
rust-anything analyze "$ref" --lang go --whole-app --json > target/inventory/host.json
for component in agent controllers; do
    rust-anything analyze "$ref/$component" --lang python --whole-app --json > "target/inventory/$component.json"
done
