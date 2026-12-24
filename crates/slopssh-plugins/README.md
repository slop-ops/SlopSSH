# Experimental Wasm guests

The hello and k8s-context crates are independent Rust examples. Settings can discover files and manage metadata. There is no verified end-to-end path from enabling a guest to invoking its exports in the desktop app. Do not install untrusted modules or depend on a stable ABI.

## Compile an example

From the repository root with rustup-managed Rust run

```sh
rustup target add wasm32-unknown-unknown
cargo build --manifest-path crates/slopssh-plugins/hello/Cargo.toml --release --target wasm32-unknown-unknown
```

With default Cargo paths inspect `hello/target/wasm32-unknown-unknown/release/` under this directory. Substitute `k8s-context` for the other example. Building a module does not install it. Avoid `scripts/build-plugins.sh` until corrected. Its successful Wasm branch skips copying and its fallback attempts to rename native code.

## Integration work

Compare [hello exports](hello/src/lib.rs) with [discovery](../slopssh-core/src/plugin/host.rs), [loader](../slopssh-core/src/plugin/loader.rs) and [commands](../slopssh-tauri/src/commands/plugin_cmds.rs). The example exports a manifest pointer, while the host synthesizes metadata. A future host needs a versioned memory contract, checked lengths, explicit ownership, permission checks per call and bounded execution. Start with one harmless event and a notification. See [the plugin sprint](../../PLAN.md#s10--plugin-preview).
