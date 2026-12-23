#!/usr/bin/env bash
# Build the optional pinned Go runtime next to the Rust tools.
set -euo pipefail
cd "$(dirname "$0")/.."
ref=$(realpath "${1:-../NOCA-reference}")
pin=0807956d52a0da2664259973ceb5d1e9122dd00f
[[ $(git -C "$ref" rev-parse HEAD) == "$pin" && -z $(git -C "$ref" status --porcelain) ]] || {
    echo 'Expected a clean pinned NOCA checkout' >&2
    exit 1
}
target=x86_64-unknown-linux-musl
cargo build --locked --release --workspace --target "$target"
out="$PWD/target/$target/release"
(cd "$ref" && GOOS=linux GOARCH=amd64 CGO_ENABLED=0 go build -o "$out/noca-go" .)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
export HOME="$tmp"
"$out/noca-go" completion bash > "$tmp/expected"
test -s "$tmp/expected"
for name in noca noca-rs; do
    NOCA_RS_UPSTREAM="$out/noca-go" "$out/$name" completion bash > "$tmp/actual"
    cmp "$tmp/expected" "$tmp/actual"
done
