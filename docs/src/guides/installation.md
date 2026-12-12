# Installation Guide

## Build the 7.0.1 source tree

Use Rust 1.100.0 or newer with Cargo. From the repository root, run `cargo test --locked -p neo3 --lib`.

The locked `neo-vm 0.23.0` dependency still has a nightly feature attribute for a type stabilized in Rust 1.100. The repository scopes a temporary compiler exception to `neo_vm`. An application outside this checkout needs a compatible nightly toolchain or the same exception in its own build environment. See [the build notes](https://github.com/r3e-network/neo-rust-sdk/blob/master/KNOWN_ISSUES.md#neo-vm-on-stable-rust).

For an application in a sibling directory, add these dependencies to `Cargo.toml`.

```toml
[dependencies]
neo3 = { path = "../neo-rust-sdk" }
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
```

For a published release, run `cargo add neo3` and use the documentation for the version resolved by Cargo.

## Features

HTTP is available by default. Add features to the existing `neo3` dependency as needed.

```toml
neo3 = { path = "../neo-rust-sdk", features = ["ws", "ipc"] }
```

| Feature | Purpose |
| --- | --- |
| `ws` | WebSocket transport and SDK event subscriptions |
| `legacy-ws` | Older WebSocket transport |
| `ipc` | Unix sockets or Windows named pipes |
| `mock` | In-memory provider for offline RPC tests |
| `ledger`, `yubi` | Optional hardware integrations |
| `mock-hsm` | In-memory P-256 tests with `MockYubiWallet` |
| `futures` | Re-export the `futures` crate |

## Verify installation offline

Save this program in `src/main.rs` and run `cargo run` with your selected toolchain.

```rust
use neo3::sdk::DecimalAmount;

fn main() {
    let gas = DecimalAmount::parse("1.25", 8).unwrap();
    assert_eq!(gas.raw(), "125000000");
}
```
