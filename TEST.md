# Compatibility evidence

Reference 0807956d52a0da2664259973ceb5d1e9122dd00f. Run from the project root.

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo test --workspace --locked --target x86_64-unknown-linux-musl
scripts/compat.sh ../NOCA-reference
dir=target/x86_64-unknown-linux-musl/release
python3 scripts/compare.py "$dir/noca-go" "$dir"
```

Local runs on ARM64 Linux passed the workspace suite on the host and under x86-64 QEMU. The differential run used the host Go build as the oracle and QEMU for the Rust executables. Each binary matched 266 CLI cases including two invocation forms for 124 generated help pages, version, actions, error and dry-run cases. Isolated install, reinstall and removal compared streams and file content/modes. A separate Bash completion comparison exercised the optional x86-64 Go handoff. These results only measure that surface. Help checks use data derived from upstream and do not demonstrate implementation of those commands.

Regenerate the catalog with python3 scripts/catalog.py /absolute/path/to/noca-go. Review generated differences before accepting. Run scripts/inventory.sh to regenerate rust-anything analysis under target/inventory. The initial reports counted 264 Go source files, 43 agent Python files and 173 controller Python files. Tool scope can omit assets or mixed-language packages.

Open gates include complete flag and PTY behavior, configuration interchange with Go, credential handling, policy enforcement, OpenShell, VM lifecycle and transfer, MCP, routing, tasks, TUI, upgrades, Python agent and controller replacement, native x86-64 Arch/Hyprland integration, packaging and release audit. No live service or credential tests were run.

## Registry checks

After building the compatibility runtime, run the additional isolated checks.

```sh
dir=target/x86_64-unknown-linux-musl/release
python3 scripts/registries.py "$dir/noca-go" "$dir"
```

The suite passes no upstream fallback variable to Rust. It compares exact status, stdout and stderr for empty and populated VM registries, sandbox links, global output flags, route defaults, fixed router endpoints, provider key availability and transfer filtering/status. Negative checks exercise lock contention, permissions, a symlinked VM registry and secret canaries. All records and environment variables are synthetic. These checks cover local inspection only. Full VM, MCP and router service operation still requires separate verification.

Run the transfer journal differential test explicitly with a trusted binary. CI builds the reference and runs this gate separately from offline tests.

```sh
NOCA_REFERENCE_BIN="$PWD/$dir/noca-go" cargo test --locked -p noca-transfer --test differential -- --ignored
```

The registry suite also covers MCP listing with missing and populated registries, custom paths, sorted HTTP and stdio rows, global output flags, malformed arguments and malformed YAML. Credential canaries must be absent from both output streams. The native implementation projects only command and summary fields, so validation of unused server fields can differ from upstream.

## Agent and controller checks

With the pinned reference in the sibling NOCA-reference folder and uv installed, run these commands from the Rust workspace.

```sh
export NOCA_CONTROLLERS="$PWD/../NOCA-reference/controllers"
cargo test --locked -p noca-transport --test transport_contract -- --ignored
export UV_PROJECT_ENVIRONMENT="$PWD/target/python-agent"
uv sync --project ../NOCA-reference/agent --frozen --no-install-project --no-dev
cargo build --locked -p noca-agent-rs
PYTHONDONTWRITEBYTECODE=1 PYTHONPATH=../NOCA-reference/agent/src "$UV_PROJECT_ENVIRONMENT/bin/python" scripts/agent_compare.py target/debug/noca-agent-rs
```

The Python oracle initializes a disposable store using upstream code. Thirteen comparisons check decoded JSON, stderr and exit status, including absent tasks, multiple revisions, pending requests, missing artifacts, cursor pagination and unsupported schema. Use the release binary under target/x86_64-unknown-linux-musl/release for the emulated run. The controller test compares six TLS environment cases and the service manifest. Separate audit tests exercise synthetic Python-compatible Fernet records, ledger filtering and integrity errors. They do not establish end-to-end MCP authorization.
