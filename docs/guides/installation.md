# Installation Guide

## Prerequisites

- Rust 1.91 or later with Cargo
- Optional: Ledger hardware device (for ledger features)
- Optional: YubiHSM device (for hardware security module features)

## Installation

Add NeoRust to your `Cargo.toml`:

```toml
[dependencies]
neo3 = "2.1.0"
```

The crate is published and imported as `neo3`:

```rust,no_run
use neo3::prelude::*;
```

## Features

NeoRust provides several features to customize functionality:

- `futures`: Enables async/futures support (recommended)
- `ws`: Enables the modern WebSocket transport
- `ipc`: Enables IPC (Unix domain sockets / Windows named pipes) transport
- `ledger`: Enables hardware wallet support via Ledger devices
- `yubi` / `mock-hsm`: YubiHSM support and its mock for testing
- `legacy-ws`: Compatibility WebSocket transport (fallback)

Hardware wallet feature gates are compile-checked, but production releases should include real-device tests.

Example of enabling specific features:

```toml
[dependencies]
neo3 = { version = "3.0.0", features = ["futures", "ws", "ledger"] }
```

### Development vs Production Features

For development and testing, you can enable mock functionality:

```toml
[dependencies]
neo3 = { version = "3.0.0", features = ["futures", "mock-hsm"] }
```

For production builds, avoid mock features:

```toml
[dependencies]
neo3 = { version = "3.0.0", features = ["futures", "ws", "ipc", "ledger"] }
```

You can disable default features with:

```toml
[dependencies]
neo3 = { version = "3.0.0", default-features = false, features = ["futures"] }
```

## Build Configuration

If you encounter build issues, especially related to hardware security modules, see the [Build Configuration Guide](build-configuration.md) for detailed solutions.

## Verifying Installation

To verify that the SDK is installed correctly, create a simple test program:

```rust,no_run
use neo3::prelude::*;

fn main() {
    println!("NeoRust SDK installed successfully!");
}
```

Compile and run the program:

```bash
cargo run
```

If the program compiles and runs without errors, the SDK is installed correctly.

<!-- toc --> 
