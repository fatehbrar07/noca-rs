# NOCA-RS

Experimental Linux Rust 2024 port of [NVIDIA/NOCA at 0807956d](https://github.com/NVIDIA/NOCA/tree/0807956d52a0da2664259973ceb5d1e9122dd00f). Independent project. Apache-2.0.

## Build and use

```sh
cargo build --workspace --release --locked
target/release/noca-rs version
target/release/noca actions
target/release/noca vm list -o json
target/release/noca mcp list
target/release/noca router route list
target/release/noca router provider list
target/release/noca transfer list demo
target/release/noca agent-skill install --agent codex --dry-run
```

Both binaries share native version reporting, action documentation, generated upstream help and local agent-skill install/uninstall. Check dry-run output before changing skills. Installation replaces existing target directories and removal deletes their contents. A failed replacement can leave a missing directory. The separate noca-config library handles host path helpers and a flat YAML subset. The CLI uses its path resolution for native registry reads. It cannot round-trip arbitrary YAML, validate every parent directory or safely migrate credential stores.

Help describes the full upstream command set. Most operations still require the Go runtime. Without it unported operations fail. Some combinations of global flags, shorthand and malformed arguments differ from Cobra. Use the original executable directly for exact upstream behavior.

## Native registry inspection

VM listing reads the local registry and linked sandbox IDs under a two-second VM lock. It does not start machines or check live reachability. A missing registry yields an empty list. VM files accessible to other users are rejected instead of changing permissions. Registry reads enforce user ownership, reject symlink components, and limit individual VM, sandbox and router files to 1 MiB. Malformed YAML errors omit input values. Timestamps are displayed as stored.

Router listing checks the configured loopback endpoint. Provider status supports local providers and environment variables. Configurations containing credential references require the optional Go runtime for provider listing. This implementation does not start the router, resolve stored secrets or run guardrail checks. Multi-row route and provider tables use deterministic name order.

MCP listing reads server names, transport types and summaries without starting commands or contacting servers. It supports --registry and the default credential root. It rejects symlinked files, non-regular files and registries larger than 1 MiB. YAML error messages omit input values. Other MCP operations still require Go.

Transfer list and status inspect the local transfer journal. Inspecting publication can create a lock file. These commands do not move files. Malformed records and OS error messages can differ from Go.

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

## Sandbox-side task inspection

The workspace also builds a separate read-only agent executable. Run it inside the appropriate sandbox against its own trusted state directory. This reads local task data and can print private task content. It never selects a host sandbox or starts a model.

```sh
target/release/noca-agent-rs --state-dir "$state" list
target/release/noca-agent-rs --state-dir "$state" status --task-id example
target/release/noca-agent-rs --state-dir "$state" result --task-id example
target/release/noca-agent-rs --state-dir "$state" events --task-id example --after 0 --limit 100
```

Only the four commands above and schema version 1 are supported. Use an explicit state directory. Agent configuration loading, model execution, task mutations and the host task command continue to require upstream components. The Rust reader does not validate every Python model or reproduce all argparse errors. JSON formatting can differ.

The transport library validates the controller manifest and TLS file settings. Controller processes remain upstream. The audit library is an offline compatibility component for synthetic local ledger fixtures. It does not validate a live managed gateway or support a credential-backed ledger key. The public MCP audit command still requires the trusted upstream executable.

Bundled SQLite requires a C toolchain. For the x86-64 musl target use x86_64-linux-musl-gcc, native x86-64 musl-gcc, or Zig 0.14.1 on PATH. The Cargo target configuration uses scripts/musl-cc unless CC_x86_64_unknown_linux_musl is supplied.
