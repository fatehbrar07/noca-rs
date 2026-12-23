# NOCA-RS

Experimental Linux Rust 2024 port of [NVIDIA/NOCA at 0807956d](https://github.com/NVIDIA/NOCA/tree/0807956d52a0da2664259973ceb5d1e9122dd00f). Independent project. Apache-2.0.

## Build and use

```sh
cargo build --workspace --release --locked
target/release/noca-rs version
target/release/noca actions
target/release/noca agent-skill install --agent codex --dry-run
```

Both binaries share native version reporting, action documentation, generated upstream help and local agent-skill install/uninstall. Check dry-run output before changing skills. Installation replaces existing target directories and removal deletes their contents. A failed replacement can leave a missing directory. The separate noca-config library handles host path helpers and a flat YAML subset. It is not wired into a service. It cannot round-trip arbitrary YAML, validate every parent directory or safely migrate credential stores.

Help describes the full upstream command set. Most operations still require the Go runtime. Without it unported operations fail. Some combinations of global flags, shorthand and malformed arguments differ from Cobra. Use the original executable directly for exact upstream behavior.

## Optional x86-64 compatibility runtime

Use a clean checkout of the pinned source and a Go toolchain compatible with its go.mod. The build script runs both x86-64 binaries, so cross-build hosts need binfmt support.

```sh
rustup target add x86_64-unknown-linux-musl
scripts/compat.sh ../NOCA-reference
dir="$PWD/target/x86_64-unknown-linux-musl/release"
NOCA_RS_UPSTREAM="$dir/noca-go" "$dir/noca-rs" completion bash
```

Only set NOCA_RS_UPSTREAM to a trusted absolute executable path. Unported commands replace the Rust process with that executable, inheriting arguments, environment and privileges. The Go binary still needs upstream service infrastructure. Do not use compatibility mode for self-upgrade. No service, desktop control or model access is enabled by the build.

## Verification

See [TEST.md](TEST.md) for reproducible checks and exclusions. The optional upstream runtime is built locally and outside the tracked Rust source. Retain applicable upstream third-party notices when distributing it.
