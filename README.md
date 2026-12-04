# NeoRust

<p align="center">
  <img src="./assets/neo_rust_banner.png" alt="NeoRust SDK Banner" width="100%">
</p>

[![Build & Test](https://github.com/r3e-network/neo-rust-sdk/actions/workflows/build-test.yml/badge.svg)](https://github.com/r3e-network/neo-rust-sdk/actions/workflows/build-test.yml)
[![Release](https://github.com/r3e-network/neo-rust-sdk/actions/workflows/release.yml/badge.svg)](https://github.com/r3e-network/neo-rust-sdk/actions/workflows/release.yml)
[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](https://opensource.org/licenses/MIT)
[![Crates.io](https://img.shields.io/crates/v/neo3.svg)](https://crates.io/crates/neo3)
[![Documentation](https://docs.rs/neo3/badge.svg)](https://docs.rs/neo3)
[![MSRV](https://img.shields.io/badge/MSRV-1.100.0-blue)](https://blog.rust-lang.org/)

A comprehensive Rust SDK for the Neo N3 blockchain platform. NeoRust provides a production-focused toolkit with simplified APIs, real-time features, and developer tools for building blockchain applications.

## 📊 Project Status

- **Version**: 6.0.0 (Neo node v0.23.0 aligned)
- **Rust Version**: 1.100.0+ (edition 2024)
- **Neo Version**: Neo N3 compatible (hardforks through HF_Jackalope, Policy-activated forks supported)
- **Platform Support**: Linux verified locally; Windows and macOS are intended targets and should be validated in your CI before release
- **Security**: Dependency auditing via `cargo deny`; wallet exports use authenticated encryption; property-based fuzz regression tests
- **Coverage**: Unit, integration, and property-based tests, including HD wallet overflow regressions
- **Production Readiness**: Core wallet, cryptography, RPC, WebSocket, and simulation paths are tested; hardware devices and live broadcasts require environment-specific validation
- **Performance**: <100ms WebSocket latency, <10ms HD derivation, 50-70% code reduction

## Features

### Core Features
- 🔐 **Cryptography** - Complete cryptographic functions including key generation, signing, and verification
- 💼 **Wallet Management** - Create, import, and manage Neo wallets with hardware wallet support
- 🔗 **RPC Client** - Full-featured RPC client for Neo N3 node interaction
- 📦 **Smart Contracts** - Deploy, invoke, and interact with Neo N3 smart contracts
- 🪙 **Token Support** - Native NEP-17 token operations and custom token support
- 🌐 **Network Support** - Mainnet, Testnet, and custom network configurations

### Highlights
- 🏗️ **Node-Crash Convergence** - The SDK is now a thin shell over the canonical `neo-rs` node crates (`neo3-primitives`, `neo3-codec`, `neo3-cryptography`, `neo3-vm`, `neo3-protocol`, `neo3-smart-contract`, `neo3-wallets`, `neo3-rpc-client`). All duplicate type systems are deleted; the SDK and the node can never disagree on a wire format.
- 🌉 **Neo X EVM Integration** - Alloy-backed EVM providers and transactions through the unified cross-chain `EcosystemClient`
- 🛡️ **Protected RPC Routing** - Optional Neo X routing through a third-party Anti-MEV endpoint; protection depends on the service and is not guaranteed
- 🌐 **WebSocket Support** - Real-time blockchain events with auto-reconnection
- 🔑 **HD Wallet (BIP-39/44)** - Hierarchical deterministic wallets with mnemonic phrases + comprehensive regression tests preventing overflow bugs
- 🔮 **Transaction Simulation** - Preview effects and estimate gas before submission
- 🎯 **High-Level SDK API** - Simplified interface reducing code by 50-70%
- 🧙 **Interactive CLI Wizard** - Guided blockchain operations with visual feedback
- 📦 **Project Templates** - Quick-start templates for dApps, tokens, and smart contracts
- 🔧 **Unified Error Handling** - Consistent errors with recovery suggestions
- ⚡ **Performance Optimized** - <100ms event processing, efficient caching
- 🛡️ **Fuzz Testing Infrastructure** - Property-based testing across script parsing, crypto primitives, and RPC deserialization
- 🛡️ **Zeroize Memory Handling** - Secure memory sanitization for sensitive cryptographic data
- 📊 **Test Coverage** - Unit, integration, property-based, and HD wallet overflow regression tests

### Applications
- 🖥️ **CLI Tools** - Command-line interface for common blockchain operations

## Quick Start

Add NeoRust to your `Cargo.toml`:

```toml
[dependencies]
neo3 = "6.0.0"
```

## Basic Usage

### Simplified API

```rust
use neo3::sdk::{Neo, Network};
use std::time::Duration;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Quick connection to TestNet
    let neo = Neo::testnet().await?;
    
    // Get balance with automatic error handling
    let balance = neo.get_balance("NbTiM6h8r99kpRtb428XcsUk1TzKed2gTc").await?;
    println!("Balance: {} NEO, {} GAS", balance.neo, balance.gas);
    
    // Custom configuration with all features
    let neo = Neo::builder()
        .network(Network::MainNet)
        .timeout(Duration::from_secs(30))
        .retries(3)
        .cache(true)
        .build()
        .await?;
    
    Ok(())
}
```

### Choose Your Transport (HTTP / WS / IPC / Mock)

```rust
use neo3::neo_clients::{HttpProvider, RpcClient};

// 1) HTTP (default, no extra feature flags)
let http = HttpProvider::new("https://testnet1.neo.org:443")?;
let client = RpcClient::new(http);

// 2) Modern WebSocket client (enable the `ws` feature)
#[cfg(feature = "ws")]
{
    use neo3::neo_clients::rpc::transports::Ws;
    let ws = Ws::connect("wss://testnet1.neo.org:443/ws").await?;
    let client = RpcClient::new(ws);
}

// 3) IPC (enable the `ipc` feature)
#[cfg(feature = "ipc")]
{
    use neo3::neo_clients::rpc::transports::Ipc;
    let ipc = Ipc::connect("/tmp/neo.ipc").await?;
    let client = RpcClient::new(ipc);
}

// 4) Offline-friendly mock (enable the `mock` feature; great for tests/CI)
#[cfg(feature = "mock")]
{
    use neo3::neo_clients::MockClient;
    let mut mock = MockClient::new().await;
    mock.mock_get_block_count(1_000).await;
    mock.mount_mocks().await;
    let client = mock.into_client();
}
```

### Feature Flags

- `ws`: enable the modern WebSocket transport
- `ipc`: enable IPC (Unix domain sockets / Windows named pipes)
- `legacy-ws`: legacy WebSocket compatibility layer (fallback)
- `mock`: enable `MockClient` and in-memory mocking helpers
- `ledger`, `yubi`: opt into hardware wallet support; feature gates compile, but real devices must be tested before production use
- `mock-hsm`: enables the YubiHSM mock backend for tests

### WebSocket Real-time Events

Requires the `ws` feature:

```toml
neo3 = { version = "6.0.0", features = ["ws"] }
```

```rust
use neo3::sdk::websocket::{WebSocketClient, SubscriptionType};

// Connect to WebSocket
let mut ws = WebSocketClient::new("ws://localhost:10332/ws").await?;
ws.connect().await?;

// Subscribe to new blocks
let handle = ws.subscribe(SubscriptionType::NewBlocks).await?;

// Process events
if let Some(mut rx) = ws.take_event_receiver() {
    while let Some((sub_type, event)) = rx.recv().await {
        println!("New event: {:?}", event);
    }
}
```

### HD Wallet with BIP-39

```rust
use neo3::sdk::hd_wallet::HDWallet;

// Generate new HD wallet with 24-word mnemonic
let wallet = HDWallet::generate(24, None)?;
println!("Mnemonic: {}", wallet.mnemonic_phrase());

// Derive multiple accounts
let mut wallet = wallet;
let account1 = wallet.derive_account("m/44'/888'/0'/0/0")?;
let account2 = wallet.derive_account("m/44'/888'/0'/0/1")?;

// Import from existing mnemonic
let wallet = HDWallet::from_phrase(
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
    None,
    Language::English
)?;
```

### Transaction Simulation

```rust
use neo3::sdk::transaction_simulator::TransactionSimulator;

// Create simulator
let mut simulator = TransactionSimulator::new(client);

// Simulate before sending
let result = simulator.simulate_script(&script, signers).await?;

if result.success {
    println!("Estimated gas: {} GAS", result.gas_consumed as f64 / 100_000_000.0);
    println!("State changes: {:?}", result.state_changes);
    
    // Check for warnings
    for warning in result.warnings {
        println!("⚠️ {}", warning.message);
    }
    
    // Get optimization suggestions
    for suggestion in result.suggestions {
        println!("💡 {}", suggestion.description);
    }
} else {
    println!("Transaction would fail: {:?}", result.vm_state);
}
```

### Neo X & EVM Integration

NeoRust natively supports **Neo X** (the EVM-compatible sidechain) and bridges the gap between NeoVM and EVM environments via Alloy.

```rust
use neo3::sdk::unified::EcosystemClient;
use neo3::neo_x::NeoXWallet;

// Create a randomized secure EVM wallet
let wallet = NeoXWallet::create_random();

// Route Neo X requests through the configured third-party protected RPC endpoint
let client = EcosystemClient::new_neox_anti_mev(wallet);

// Query balance using the Alloy-backed provider
let balance = client.get_balance().await?;
println!("EVM Balance: {} Wei", balance);

// Easily bridge funds back to an N3 address
let tx_hash = client.bridge_to_other_chain("NXX...YourN3Address", "1000000000").await?;
println!("Bridge Tx: {}", tx_hash);
```

### Traditional API (still supported)

```rust
use neo3::neo_clients::{APITrait, HttpProvider, RpcClient};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Connect to Neo TestNet
    let provider = HttpProvider::new("https://testnet1.neo.coz.io:443")?;
    let client = RpcClient::new(provider);

    // Query basic chain state (works without a wallet)
    let block_count = client.get_block_count().await?;
    println!("Block height: {}", block_count.saturating_sub(1));

    Ok(())
}
```

## v6.0.0 Breaking Changes

v6.0.0 converts `TransactionBuilder` to the consuming builder pattern (AWS SDK for Rust / Go SDK convention) and unifies `TxHash` to the canonical `H256` type.

### TransactionBuilder: consuming builder pattern

All 17 setters now take `mut self -> Self` (or `mut self -> Result<Self, E>` for fallible setters) with `#[must_use]`, replacing the old `&mut self -> &mut Self` pattern. Terminal methods `build()`, `sign()`, and `get_unsigned_tx()` take `self` by value, returning `Transaction<'a, P>` decoupled from the builder's borrow.

```rust
// v5.0.0 (mutable builder)
let mut tb = TransactionBuilder::with_client(&client);
tb.set_script(Some(script));
tb.set_signers(signers)?.valid_until_block(100)?;
let tx = tb.sign().await?;

// v6.0.0 (consuming builder)
let tb = TransactionBuilder::with_client(&client);
let tb = tb.set_script(Some(script));
let tb = tb.set_signers(signers)?.valid_until_block(100)?;
let tx = tb.sign().await?;
```

`Wallet::sign_transaction` now takes the builder by value.

### Other breaking changes

| v5.0.0 | v6.0.0 |
|---|---|
| `sdk::TxHash = String` | `sdk::TxHash = H256` (matches `neo_types::TxHash`) |
| `Neo3Error` (not deprecated) | `Neo3Error` deprecated since 6.0.0; use `NeoError` |

## v5.0.0 Breaking Changes

v5.0.0 completes the node-convergence campaign: the SDK is now a thin shell over the canonical `neo-rs` node crates. Every wire-format type is owned by the node; the SDK only adds high-level ergonomics (builders, wallets, RPC clients, Neo X).

### Type replacements

| v4.x (SDK-owned) | v5.0.0 (canonical node type) |
|---|---|
| `neo3::neo_types::VMState` | `neo3::prelude::VmState` (re-export of `neo3_vm::VmState`) |
| `neo3::crypto::KeyPair` (struct) | `neo3::crypto::KeyPair` (re-export of `neo3_wallets::KeyPair`) + `KeyPairExt` trait |
| `neo3::crypto::Secp256r1PublicKey` (struct) | `neo3::crypto::Secp256r1PublicKey` (re-export of `neo3_crypto::ECPoint`) + `Secp256r1PublicKeyExt` |
| `neo3::crypto::Secp256r1PrivateKey` (struct) | Raw `[u8; 32]` |
| `neo3::crypto::Secp256r1Signature` (struct) | Raw `[u8; 64]` |
| `neo3::neo_types::bytes::Bytes` (private newtype) | `Vec<u8>` (the public `Bytes` alias was always `Vec<u8>`) |

### Removed modules

- `neo_types::numeric` (`ToBytes`, `ToBytesPadded`, `power_of`, `to_unsigned` — all unused)
- `neo_types::url_session` (`URLSession` — never instantiated)
- `neo_types::plugin_type` (`NodePluginType` — never used)
- `neo_types::path_or_string` (`PathOrString` — never used)
- `neo_types::contract::ContractStorageEntry` (never used)
- `neo_types::contract::Nep17Contract` (never used)
- 9 unused serde helpers (`serialize_u32`/`deserialize_u32`, `serialize_url`/`deserialize_url`, `serialize_pubkey`/`deserialize_pubkey`, `serialize_u256_option`/`deserialize_u256_option`, `serialize_h160_without_0x`)

### Method renames

| v4.x | v5.0.0 |
|---|---|
| `KeyPair::new_random()` | `KeyPair::generate().unwrap()` |
| `KeyPair::from_secret_key(&[u8])` | `KeyPair::from_private_key(&[u8])` |
| `key_pair.public_key()` | `KeyPairExt::public_key_ref(&key_pair)` |
| `key_pair.sign(msg)` | `KeyPairExt::sign(&key_pair, msg)` |
| `key_pair.export_as_wif()` | `KeyPairExt::export_as_wif(&key_pair)` or `key_pair.to_wif()` |
| `VMState::into_canonical()` / `From<neo3_vm::VmState>` | Not needed — `VMState` is gone; use `VmState` directly |
| `neo_types::var_size(n)` | Delegates to `neo3_io::var_int::encoded_len` (same result) |

### Migration

Most code keeps compiling with import updates. The mechanical changes:

```rust
// v4.x
use neo3::neo_types::VMState;
use neo3::crypto::KeyPair;
let kp = KeyPair::new_random();
let state = VMState::Halt;

// v5.0.0
use neo3::prelude::VmState;
use neo3::crypto::{KeyPair, KeyPairExt};
let kp = KeyPair::generate().unwrap();
let state = VmState::Halt;
```

See [CHANGELOG.md](CHANGELOG.md) for the full list.

## Components

### Core SDK (`neo3`)
The main Rust SDK providing all blockchain functionality.

### CLI Tool (`neo-cli`)
Interactive command-line interface with wizard mode:

```bash
# Launch interactive wizard
neo-cli wizard

# Generate a new project from template
neo-cli generate --template nep17-token my-token

# Common commands
neo-cli wallet create --path my-wallet.json
neo-cli network connect --network testnet
neo-cli network status
neo-cli de-fi token NEO
```

## Building

### Core SDK and CLI
```bash
cargo build --workspace
```

## Documentation

- [Installation Guide](docs/guides/installation.md)
- [API Documentation](https://docs.rs/neo3)
- [WebSocket Guide](docs/guides/websocket.md)
- [HD Wallet Guide](docs/guides/hd-wallet.md)
- [Transaction Simulation Guide](docs/guides/transaction-simulation.md)
- [Examples](examples/)
- [CLI Documentation](neo-cli/README.md)
- [Changelog](CHANGELOG.md)

## Examples

Explore our comprehensive examples:

- **Basic Operations**: Wallet creation, token transfers, balance queries
- **Smart Contracts**: Deploy and interact with Neo N3 contracts
- **WebSocket Events**: Real-time blockchain monitoring and event handling
- **HD Wallets**: BIP-39/44 mnemonic wallets with account derivation
- **Transaction Simulation**: Gas estimation and state change preview
- **Advanced Features**: Multi-sig wallets, hardware wallet integration
- **DeFi Integration**: Interact with popular Neo DeFi protocols
- **Neo X**: Cross-chain bridge operations
- **Live RPC (optional)**: Set `NEO_RPC_URL` to point examples at your preferred node; otherwise they run offline-friendly paths.

See the [examples directory](examples/) for full code samples.

## License

Licensed under MIT license ([LICENSE](LICENSE) or http://opensource.org/licenses/MIT)

## Testing

```bash
# Run all tests
cargo test --workspace

# Run specific component tests
cargo test -p neo3
cargo test -p neo-cli

# Run integration tests
cargo test --test integration_tests
```

## CI/CD

The project uses streamlined GitHub Actions workflows:

### GitHub Workflows

- **build-test.yml** - Unified build, test, and quality checks
  - Multi-platform testing (Linux, Windows, macOS)
  - Rust formatting and clippy checks
  - Security audit on every PR
  - Code coverage reporting
  
- **release.yml** - Automated release process
  - Triggered by version tags (v*.*.*)
  - Cross-platform binary builds
  - Automatic crates.io publishing
  - GitHub release creation with artifacts
  - Release notes extraction from CHANGELOG

### Running Tests Locally

```bash
# Format check
cargo fmt --all -- --check

# Clippy lints
cargo clippy --all-targets --all-features -- -D warnings

# Run all tests
cargo test --all-features

# Security audit
cargo audit

# Build documentation
cargo doc --no-deps --all-features
```

## Performance Metrics

| Operation | v4.x | v5.0.0 | Improvement |
|-----------|------|--------|-------------|
| **WebSocket Events** | <100ms | <100ms | — |
| **HD Account Derivation** | <10ms | <10ms | — |
| **Transaction Simulation** | <200ms | <200ms | — |
| **Balance Query** | 200-300ms | 200-300ms | — |
| **Token Transfer** | 5-7 lines | 5-7 lines | — |
| **Code Size** | baseline | -50% (vs v3.x) | 50% reduction |
| **Duplicate Types** | 100+ | 0 | All deleted |

## Contributing

Contributions are welcome! Please:

1. Fork the repository
2. Create a feature branch (`git checkout -b feature/amazing-feature`)
3. Commit your changes (`git commit -m 'Add amazing feature'`)
4. Push to the branch (`git push origin feature/amazing-feature`)
5. Open a Pull Request

Please ensure:
- All tests pass (`cargo test --workspace`)
- Code is formatted (`cargo fmt`)
- No clippy warnings (`cargo clippy -- -D warnings`)
- Documentation is updated
- CI checks pass locally before pushing

## Security

For security issues, please email security@r3e.network instead of using the issue tracker.

## Acknowledgments

- Neo Foundation for the Neo N3 blockchain
- Rust community for excellent tooling
- All contributors who have helped shape this project