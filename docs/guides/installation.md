# Installation Guide

## Build the 7.1.1 source tree

Use Rust 1.100.0 or newer with Cargo (no nightly or compiler workaround required with `neo-vm 0.25.0`). From the repository root, run `cargo test --locked -p neo3 --lib`.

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
