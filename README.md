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

NeoRust is a Rust SDK and command-line client for Neo N3. Query nodes, build
and sign transactions, work with tokens and contracts, and follow on-chain events.

## Project status

**7.1.1** | Rust 1.100.0+ | Edition 2024 | Neo Rust node crates 0.25.0

Start with the [quick start](#quick-start) or [upgrade from 6.x](#upgrading-from-6x).
See the [changelog](CHANGELOG.md) for individual API changes and fixes.

## Features

### New in 7.1.1

- [x] **Internal modularization, deduplication & CLI cleanup** - Split oversized SDK and CLI modules into focused submodules, removed dead code, unified shared HTTP/contract/CLI helpers, optimized hot paths in script/signer/wallet operations, and fixed minor CLI error/help inconsistencies with full API compatibility.

### New in 7.1.0

- [x] **Neo node crates 0.25.0 & native stable Rust** - Upgraded canonical `neo-*` crates to `0.25.0` (Neo N3 v3.11.3 parity), added typed `ContractParameterValue::Null` script support, and removed the `RUSTC_BOOTSTRAP=neo_vm` workaround so stable Rust 1.100.0+ builds out of the box.

### New in 7.0.1

- [x] **P-256 wallet tests** - Use [`MockYubiWallet`](https://github.com/r3e-network/neo-rust-sdk/blob/v7.0.1/docs/guides/build-configuration.md#yubihsm-configuration) with `mock-hsm` to sign in memory. The `yubi` feature keeps the hardware interface.

### New in 7.0.0

- [x] **HTTP batches** - [Send up to 100 calls](#batch-reads-over-http) in one POST, restore request order and inspect errors per call. Export blocks with `blockchain export --batch-size`.
- [x] **Block verification** - [Decode raw blocks and headers](#block-bytes-and-transaction-ids), check lookup IDs and verify transaction Merkle roots. Exports check parent hashes across batches.
- [x] **RPC reliability** - Preserve error codes and retry hints across split clients. Check cached contract, peer and version data. Avoid replaying known submissions, wallet changes and iterator operations.
- [x] **Transaction tracking** - [Distinguish inclusion from execution](#confirming-n3-transactions), recover the local transaction ID after an uncertain broadcast and check transfer results.
- [x] **Signing** - [Pin the network](#checking-the-network-before-signing), check validity windows and witnesses, [collect multisig signatures offline](#collect-multisig-signatures-offline) and exchange Neo JSON signing contexts.
- [x] **Token amounts** - [Keep exact NEP-17 balances](#exact-balances-and-payment-requests), transfer divisible NEP-11 shares and [read NFT properties](#read-nep-11-properties) using binary token IDs.
- [x] **Contract identity** - [Compute deployment hashes offline](#verify-a-contract-identity), verify native hashes and query by name, hash or signed ID. The CLI now accepts `contract get --id`.
- [x] **Contract data** - [Parse typed arguments](#parse-contract-arguments-without-rounding-integers), preserve VM integer precision, [bound iterator reads](#read-contract-iterators) and [page through storage](#read-contract-storage-in-pages).
- [x] **Native contracts** - [Read governance and policy data](#read-neo-governance-and-native-contract-data), oracle prices, role designations and notary deposits. Preview notary and verification calls.
- [x] **NeoNS** - [Resolve records](#look-up-neo-name-service-records), check availability and pricing, read registrations, build unsigned changes and simulate them with `contract nns preview`.
- [x] **Events** - [Subscribe to native NeoGo feeds](#websocket-events), inspect application traces and block notifications, and [resume paginated event queries](#read-event-pages-in-one-pass).
- [x] **Neo X** - [Check receipts and cap native bridge fees](#neo-x-transfers-and-bridging) with the v3 bridge. Verify destination settlement separately.
- [x] **CLI** - [Select a saved network or wallet](neo-cli/README.md), preview contract and NFT actions, and get JSON from blockchain and contract queries.

### Also supported

- [x] HTTP RPC, optional WebSocket and IPC transports, mock providers, pooling, caching, rate limiting and circuit breakers.
- [x] NEP-6 wallets, encrypted exports, [BIP-39/44 HD wallets](#hd-wallet-with-bip-39), P-256 signing and verification.
- [x] Smart contract deployment, updates, invocation, [transaction simulation](#transaction-simulation) and fee estimation.
- [x] MainNet, TestNet and custom networks, Neo X EVM clients and optional third-party protected RPC routing.
- [x] NeoFS gateway object transfers, including multipart uploads on compatible gateways.
- [x] Ledger and YubiHSM feature integrations. Verify signing on your target device before production use.
- [x] Interactive CLI wizard, project templates, offline tests and [local NeoGo integration tests](docs/guides/websocket.md).

### Future work

Unchecked items are outside the 7.1.1 release. No delivery dates are assigned.

- [ ] Support JSON-RPC batches on WebSocket and IPC transports. The current batch API uses HTTP.
- [ ] Automatically replay missed events after a WebSocket reconnect. Today, use the reported gap and replay the affected block range.
- [ ] Detect chain reorganizations in event cursors and rewind to a common block.
- [ ] Discover the NeoNS resolver from the selected network. Today, configure the resolver explicitly.
- [ ] Track bridge transfers through destination-chain settlement as a single operation.
- [ ] Add native NeoFS bearer-token signing and session negotiation.
- [ ] Enable signed NeoFS container creation and deletion, object deletion and ACL operations in the CLI.

## Quick Start

For the latest published SDK, run `cargo add neo3` and use the documentation for the version Cargo resolves. To build the 7.1.1 source tree, check out this repository next to your application and add these dependencies to your application's `Cargo.toml`.

```toml
[dependencies]
neo3 = { path = "../neo-rust-sdk" }
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
```

Use Rust 1.100.0 or newer (stable toolchain supported directly with Neo Rust node crates 0.25.0).

## Basic Usage

### Simplified API

```rust,no_run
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
    let _mainnet = Neo::builder()
        .network(Network::MainNet)
        .timeout(Duration::from_secs(30))
        .retries(3)
        .cache(true)
        .build()
        .await?;
    
    Ok(())
}
```

Built-in MainNet and TestNet clients use the public COZ RPC endpoints.
`Network::rpc_url()` exposes the selected URL. Use `Neo::connect(url)`
or `Neo::builder().endpoint(url)` to choose your own endpoint.

### Checking the network before signing

Built-in networks check the node's reported magic at connection time.
For a custom endpoint, set the expected magic explicitly to catch a network
mix-up. The [N3 network presets](src/neo_config/config.rs) use `860833102`
for MainNet and `894710606` for TestNet.

```rust,no_run
use neo3::{neo_config::NeoNetwork, sdk::Neo};
use std::time::Duration;

async fn connect_testnet(url: &str) -> Result<Neo, neo3::neo_error::unified::NeoError> {
    Neo::builder()
        .endpoint(url)
        .expected_network_magic(NeoNetwork::TestNet.to_magic())
        .polling_interval(Duration::from_millis(500))
        .timeout(Duration::from_secs(10))
        .build()
        .await
}
```

An unpinned custom connection starts with `getblockcount`. The first signing
request normally loads the node version. A manually configured global
network magic remains available for unpinned clients. Clients share a
version snapshot with their clones. Changing the URL via `url_mut()`
detaches that client's snapshot. Reconnect to pick up changed node policy.
The request timeout applies per HTTP attempt. The confirmation timeout
includes polling delays and all attempts.

Use `wallet.with_network(magic)` to restrict a wallet to one network. The
SDK stores the decimal magic in NEP-6 `extra.network`. Wallet signing,
transfers, deployment and write calls check this setting against the client
and node. Invalid network metadata stops signing. An extracted `Account`
does not carry wallet metadata. Pin the client when working with bare
accounts or forwarding raw transactions.

### Exact balances and payment requests

`Neo::get_balance_report` returns the usual balance and a list of metadata
issues. If a token's decimals cannot be read, `DecimalsUnavailable` carries
its contract hash and unscaled amount. If only its symbol is missing,
`SymbolUnavailable` identifies the token shown under its contract hash.
A partial balance is never cached. Metadata queries run for up to four
tokens at a time and preserve the node's order.

```rust,no_run
use neo3::sdk::{Neo, TokenBalanceIssue};

async fn inspect(neo: &Neo, address: &str) -> Result<(), Box<dyn std::error::Error>> {
    let report = neo.get_balance_report(address).await?;
    for token in report.balance.tokens {
        println!("{:#x} {} {}", token.contract, token.amount, token.symbol);
    }
    for issue in report.issues {
        match issue {
            TokenBalanceIssue::DecimalsUnavailable { contract, raw_amount, reason } => {
                eprintln!("{contract:#x} has {raw_amount} base units ({reason})");
            }
            other => eprintln!("{other:?}"),
        }
    }
    Ok(())
}
```

For raw balances larger than `u64`, use `Account::get_nep17_balances_exact`.
The fungible token interface also offers `get_balance_of_exact` and
`get_total_balance_exact` for individual addresses and wallets.

`NeoURI` accepts N3 addresses and the asset and amount fields of
[NEP-9](https://github.com/neo-project/proposals/blob/master/nep-9.mediawiki).
Use `amount_str()` to display the normalized decimal amount. The legacy
`amount()` getter returns a value only for whole amounts that fit in `u64`.

```rust
use neo3::{neo_clients::HttpProvider, neo_contract::NeoURI, sdk::Token};

let payment = NeoURI::<HttpProvider>::from_uri(
    "neo:NM7Aky765FG8NhhwtxjXRx7jEL1cnw7PBP?asset=gas&amount=0.00000001"
)?;
assert_eq!(payment.amount_str(), Some("0.00000001"));
assert_eq!(*payment.token(), Some(Token::GAS.contract_hash()));
# Ok::<(), neo3::neo_contract::ContractError>(())
```

`payment.build_transfer_from(&sender).await?` prepares an unsigned transaction.
Native token precision is available offline. For custom tokens, first call
`payment.with_provider(&client)` to query `decimals()`. The builder ignores
additional URI attributes. Rebuilding the URI writes only recipient, asset
and amount. Custom assets use hexadecimal script hashes. The parser also
accepts the older Base58 representation.

For transfers that exceed a fixed-width integer, parse the display value
with `DecimalAmount::parse` and convert it with `raw_vm_integer()`. The
[NEP-17 and NEP-11 examples](docs/contracts/token-standards.md) show how
to pass the resulting base units to `transfer_from_account_exact` or
`transfer_divisible_exact` without signing or broadcasting.

### Preview a transfer

`Neo::transfer_exact` accepts integer base units from zero through
`2^255 - 1`. Use `Transfer::new_exact` to include a memo, choose a sponsor,
or preview the call with a watch-only wallet.

```rust,no_run
use neo3::{neo_wallets::wallet::Wallet, sdk::{DecimalAmount, Neo, Token, Transfer}};

async fn preview_gas(neo: &Neo, wallet: Wallet, to: &str, amount: &str)
    -> Result<Transfer, Box<dyn std::error::Error>>
{
    let units = DecimalAmount::parse(amount, 8)?
        .raw_vm_integer()
        .ok_or("Amount exceeds the N3 integer range")?;
    let payment = Transfer::new_exact(wallet, to, units, Token::GAS)?
        .with_memo("invoice-42");
    let result = payment.simulate(neo.client()).await?;
    result.require_transfer_success()?;
    Ok(payment)
}
```

The node receives the script and memo during simulation. No signature or
network fee quote is needed. To submit with the configured retry budget,
fee policy and balance cache, use `payment.execute_with(neo).await?` with
a signing wallet. A sponsored transfer uses the default fee policy and
checks the sponsor's cap before signing. The standalone `execute` method
uses one attempt and default fees.

### Confirming N3 transactions

To check inclusion without the ApplicationLogs plugin, use
`neo.wait_for_inclusion(hash, timeout).await?`. It checks the ID in the
reported block and returns the block index. A transaction in a block can
still fail during execution.

Keep the hash from submission. For a single NEP-11 or NEP-17 transfer,
`neo.wait_for_transfer(hash, timeout).await?` checks that the persisted call
returned Boolean `true`. `wait_for_nep17_transfer` remains available.
For general scripts, `wait_for_tx` checks VM execution. To inspect all
executions even on a fault, use `Neo::wait_for_application_log` or
`RpcClient::wait_for_transaction_log`. A timeout leaves the outcome
unknown. Check the same hash before submitting another transaction.

The [transaction tutorial](docs/src/tutorials/transactions.md) covers base
units, fees, signing and interpreting the result.

### Neo X transfers and bridging

`EcosystemClient` accepts and returns decimal GAS. Neo X transfers require
a matching successful receipt. A timeout after broadcast leaves the
transaction outcome unknown. Check the hash on `NeoError::Transaction`
before retrying.

`bridge_with_max_fee` caps the bridge fee within the supplied total.
Network fees are separate. The [v3 bridge guide](docs/neo-x/bridge.md)
covers network selection, address formats, fee units and offline construction.

### Choose Your Transport

HTTP works with the default features. For another transport, add the feature to the `neo3` dependency and choose the corresponding constructor.

| Transport | Dependency feature | Constructor |
| --- | --- | --- |
| HTTP | None | `neo3::neo_clients::HttpProvider::new(url)?` |
| WebSocket | `ws` | `neo3::neo_clients::Ws::connect(url).await?` |
| Local IPC | `ipc` | `neo3::neo_clients::Ipc::connect(path).await?` |

Pass the provider to `neo3::neo_clients::RpcClient::new(provider)`. For offline tests, enable `mock` and use `MockClient`.

### Feature Flags

- `ws`: enable the modern WebSocket transport
- `ipc`: enable IPC (Unix domain sockets / Windows named pipes)
- `legacy-ws`: legacy WebSocket compatibility layer (fallback)
- `mock`: enable `MockClient` and in-memory mocking helpers
- `ledger`, `yubi`: opt into hardware wallet support; feature gates compile, but real devices must be tested before production use
- `mock-hsm`: adds the in-memory `MockYubiWallet` for P-256 tests

### WebSocket events

Enable `ws` and set `NEO_WS_URL` to a NeoGo WebSocket endpoint. A node
that serves HTTP RPC may have WebSocket upgrades disabled.

```rust,no_run
use neo3::sdk::websocket::{NeoGoFeed, NeoGoStream};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut stream = NeoGoStream::connect(&std::env::var("NEO_WS_URL")?, [NeoGoFeed::Blocks]).await?;
    println!("{:?}", stream.next_event().await?);
    stream.close().await?;
    Ok(())
}
```

`NeoGoStream` waits for server confirmation. A lost connection or a node
report of missed events returns an error. Reconcile the affected blocks before
resuming. `NeoGoFeed::Executions` includes the VM state, stack and notifications.
For a historical block, call `neo.client().get_block_notifications(height).await?`
to read notifications from halted executions before, during and after transaction
processing. To include faults and recorded contract calls, use
`neo.client().get_block_executions(height).await?`. For one transaction, use
`get_application_trace(tx_hash)`. `WebSocketClient` retains the custom gateway protocol with automatic
reconnection. See the [WebSocket guide](docs/guides/websocket.md).

### HD Wallet with BIP-39

```rust
use neo3::sdk::hd_wallet::HDWallet;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut wallet = HDWallet::generate(24, None)?;
    // Derive the first two external addresses under account 0.
    let addresses = wallet.derive_addresses(0, 0, 2)?;
    let second = wallet.derive_account("m/44'/888'/0'/0/1")?;
    assert_eq!(addresses[1].get_address(), second.get_address());
    Ok(())
}
```

`derive_addresses(account, first_index, count)` advances the address index.
`derive_accounts(first_account, count)` advances the hardened account and
uses address 0 in each account. Both methods validate the range before
deriving any keys. Use `derive_path` to reuse a parsed `DerivationPath`.

Path components run from `0` through `2147483647`. Write `0'` for the first
hardened child. Importing an older wallet still recognizes raw child numbers
such as `2147483648` and normalizes them to the apostrophe spelling.

### Block bytes and transaction IDs

`RpcClient` accepts a zero-based `u32` index or an `H256` display hash for
each of these single-request reads. To parse text, use
`input.parse::<neo3::neo_clients::BlockId>()?`.

| Result | Full block | Header with its witness |
| --- | --- | --- |
| Wire bytes | `get_block_bytes` | `get_block_header_bytes` |
| Decoded payload | `get_decoded_block` | `get_decoded_block_header` |

```rust,no_run
use neo3::neo_clients::{APITrait, HttpProvider, RpcClient};

async fn read_tip(client: &RpcClient<HttpProvider>) -> Result<(), Box<dyn std::error::Error>> {
    let hash = client.get_best_block_hash().await?;
    let block = client.get_decoded_block(hash).await?;
    println!("Block {} has {} transactions", block.index(), block.transactions.len());
    Ok(())
}
```

The original `get_raw_block` and `get_raw_block_header` methods and their
`_by_index` variants return Base64. All these binary reads require a complete
canonical payload and a matching identifier. Full block reads recompute
transaction IDs from the unsigned bytes and check their Merkle root.

For a list of IDs, `get_block_transaction_hashes(index)` reads a verbose block
and checks the unique, ordered IDs against its `merkleroot`. A verbose query
uses the IDs supplied by the node. These consistency checks do not verify
signatures, consensus or chain membership.

When updating a custom provider or a test fixture, supply `tx: []` and a
`merkleroot` of 64 zeroes for an empty block. For one transaction, use its ID
as the root. Block and transaction IDs in RPC responses must be 64 hexadecimal
digits with an optional `0x` or `0X` prefix. Short IDs, whitespace and byte
arrays are rejected.

### Transaction bytes and fee estimates

Use `APITrait::invoke_script_bytes` when you already have script bytes. The RPC
client also accepts serialized transactions through `calculate_network_fee_bytes`
and `send_raw_transaction_bytes`. The corresponding string methods take hexadecimal
input. The client handles Base64 encoding for the node.

Use `get_transaction_bytes(hash)` for the complete wire payload and
`get_decoded_transaction(hash)` for an offline `Transaction`. Both methods
and `APITrait::get_raw_transaction` check the canonical encoding and compare
the unsigned transaction ID with the requested hash. The ID excludes
witnesses. These checks do not establish signature validity or block inclusion.

`Transaction::from_bytes` reads one complete transaction. It rejects trailing
bytes. Use `NeoSerializable::decode` for a stream. Transaction JSON writes a
Base64 script, decimal fee strings and public signer fields. It also accepts
legacy byte arrays, integer fees and older signer layouts. Keep your local
signing accounts separately and reattach the RPC client after importing JSON.

This offline example imports a transaction with one empty witness and checks
that a JSON round trip preserves the wire bytes. The example is for parsing
only and has no valid signature.

```rust
use neo3::{neo_builder::Transaction, neo_clients::HttpProvider};

let bytes = hex::decode(concat!(
    "00000000000000000000000000000000000000000032000000",
    "01010000000000000000000000000000000000000000000140010000",
))?;
let tx = Transaction::<HttpProvider>::from_bytes(&bytes)?;
assert_eq!(tx.valid_until_block, 50);
assert_eq!(tx.script, [0x40]);
let json = serde_json::to_string(&tx)?;
let restored: Transaction<'_, HttpProvider> = serde_json::from_str(&json)?;
assert_eq!(restored.try_to_array()?, bytes);
assert_eq!(restored.tx_id()?, tx.tx_id()?);
# Ok::<(), Box<dyn std::error::Error>>(())
```

`RpcClient::send_transaction` and `Transaction::send_tx` check signer order,
script hashes and standard signatures using the destination client's signing
network. They compare the node's reply with the local ID. If the IDs differ,
check the local ID on the network before considering another send.
`send_raw_transaction` and `send_raw_transaction_bytes` honor the client's
explicit network pin and leave payload and signature validation to the node.
They return the node's reply without comparing transaction IDs.

Typed submission reads `getblockcount` before broadcasting. It checks
`NotValidBefore` and expiry against the current height and applies the
node's maximum validity increment when its version is known. Automatic
expiry loads `getversion` on first use. High-priority transactions also
require the current committee account as a signer.

Use `tx.wire_size()` to measure a transaction after editing it. The `size`
field records a snapshot when decoding or completing the signatures. It
can be zero while witnesses are still being collected.

To estimate a batch, pass each script with its own signers. The default limit is
16 concurrent requests. Choose a smaller limit for a rate-limited endpoint.

```rust,no_run
use neo3::neo_builder::{GasEstimator, Signer, TransactionError};
use neo3::neo_clients::{HttpProvider, RpcClient};

async fn estimate(
    client: &RpcClient<HttpProvider>,
    scripts: Vec<(&[u8], Vec<Signer>)>,
) -> Result<Vec<i64>, TransactionError> {
    GasEstimator::batch_estimate_gas_with_concurrency(client, scripts, 4).await
}
```

Results follow input order and use GAS base units. The low-level
`estimate_gas_with_margin` truncates fractional units. The high-level
`FeePriority` policy rounds the additional system fee up. A fixed policy adds
the configured amounts to the node's base fees.

### Verify an offline signature

A signer can return a public key and a signature without exporting a private
key. This example uses a temporary key to demonstrate both steps locally.

```rust
use neo3::{
    builder::{AccountSigner, Transaction, VerificationScript, WitnessVerification},
    crypto::{KeyPair, KeyPairExt},
    neo_clients::HttpProvider,
};

let key = KeyPair::generate()?;
let public = key.public_key_ref();
let signer = VerificationScript::from_public_key(&public).hash();
let mut tx = Transaction::<HttpProvider>::new();
tx.script = vec![0x40];
tx.valid_until_block = 100;
tx.signers.push(AccountSigner::called_by_entry_hash160(signer)?.into());

let magic = 42;
let signature = KeyPairExt::sign(&key, &tx.get_hash_data_for_network(magic)?)?;
tx.add_single_sig_witness(magic, &public, &signature)?;
let restored = Transaction::<HttpProvider>::from_bytes(&tx.try_to_array()?)?;
assert_eq!(restored.verify_witnesses(magic)?, [WitnessVerification::SingleSignature]);
assert!(restored.verify_witnesses(magic + 1).is_err());
# Ok::<(), Box<dyn std::error::Error>>(())
```

`verify_witnesses` requires a complete transaction and returns one result per
signer. Use `signatures_verified()` to distinguish locally verified signatures
from `DeployedContract` and `CustomScript`, which require node execution. On
the wire, an empty verification script identifies a request for contract
verification. The SDK cannot establish whether that contract exists offline.
Check expiry, fees and the application result separately.

### Collect multisig signatures offline

Build the unsigned transaction once with `get_unsigned_tx()`. Keep its
nonce, expiry, fees and other unsigned fields fixed. Each participant signs
the same 36 bytes returned by `get_hash_data_for_network(network_magic)`.
Use the intended network's magic value. No RPC client is needed to produce
the signing payload or assemble the witness.

This example uses two temporary participants and a sample transaction.
It runs locally and does not submit anything.

```rust
use neo3::{
    builder::{AccountSigner, Transaction, VerificationScript},
    crypto::{KeyPair, KeyPairExt},
    neo_clients::HttpProvider,
};

let a = KeyPair::generate()?;
let b = KeyPair::generate()?;
let mut keys = [a.public_key_ref(), b.public_key_ref()];
let script = VerificationScript::try_from_multi_sig(&mut keys, 2)?;
let mut tx = Transaction::<HttpProvider>::new();
tx.script = vec![0x40];
tx.valid_until_block = 100;
tx.signers.push(AccountSigner::none_hash160(script.hash())?.into());

let magic = 42;
let data = tx.get_hash_data_for_network(magic)?;
let signatures = [
    (b.public_key_ref(), KeyPairExt::sign(&b, &data)?),
    (a.public_key_ref(), KeyPairExt::sign(&a, &data)?),
];
tx.add_multi_sig_witness(magic, &script, &signatures)?;
assert!(tx.verify_witnesses(magic)?[0].signatures_verified());
# Ok::<(), Box<dyn std::error::Error>>(())
```

Append witnesses in signer order. The SDK checks the verification script
against the next signer, verifies the signatures, and orders them according
to the original script. If the threshold is unmet, existing witnesses stay
unchanged. For scripts stored with a length prefix, use
`VerificationScript::try_from_serialized_script`. Use `VerificationScript::from`
for raw script bytes.

### Exchange partial signatures as Neo JSON

Use `TransactionSigningContext` to share a prepared transaction with another
signer. The network magic must come from your own configuration. Check the
transaction ID against the transaction you approved, or inspect the script,
fees, expiry and signer scopes before signing. Deserializing a
`ContractParametersContext` alone does not verify the contents.

```rust
use neo3::{
    builder::{AccountSigner, ContractParametersContext, Transaction,
              TransactionSigningContext, VerificationScript},
    crypto::{KeyPair, KeyPairExt},
    neo_clients::HttpProvider,
};

let a = KeyPair::generate()?;
let b = KeyPair::generate()?;
let mut keys = [a.public_key_ref(), b.public_key_ref()];
let script = VerificationScript::try_from_multi_sig(&mut keys, 2)?;
let mut tx = Transaction::<HttpProvider>::new();
tx.script = vec![0x40];
tx.valid_until_block = 100;
tx.signers.push(AccountSigner::none_hash160(script.hash())?.into());
let approved_id = tx.tx_id()?;
let magic = 42; // Sample network for this offline example.
let mut request = TransactionSigningContext::new(&tx, magic)?;
request.register_script(&script)?;
let json = serde_json::to_string(&request.to_context())?;

// Each participant can work independently from the same request.
for participant in [&a, &b] {
    let input: ContractParametersContext = serde_json::from_str(&json)?;
    let mut copy = TransactionSigningContext::from_context(&input, magic)?;
    let reviewed = copy.unsigned_transaction::<HttpProvider>()?;
    assert_eq!(reviewed.tx_id()?, approved_id);
    let signature = KeyPairExt::sign(participant, &copy.signing_data())?;
    copy.add_signature(&script, &participant.public_key_ref(), &signature)?;
    request.merge(&copy)?;
}

let signed = request.finish::<HttpProvider>()?;
assert_eq!(signed.tx_id()?, approved_id);
assert_eq!(signed.witnesses.len(), 1);
# Ok::<(), Box<dyn std::error::Error>>(())
```

`finish` assembles standard single-signature and multisignature witnesses in
transaction signer order. The result has no RPC client. No fees are
recalculated and nothing is broadcast. For the raw `data` bytes, use
`Transaction::try_to_unsigned_array` and `Transaction::from_unsigned_bytes`.
A complete wire transaction also includes the witness count and witnesses.

### Include a deployed contract signer

`TransactionSigningContext::new` retains the verification arguments of each
`ContractSigner` in the prepared transaction. A deployed contract has an
empty verification script, represented by `null` in Neo context JSON.
Its invocation arguments are **outside the transaction ID**. On import,
supply your own approved contract signers to `from_context_with_contracts`.
The SDK checks each hash, scope, restriction and argument. Only the node can
determine whether the deployed contract accepts the invocation.

```rust
use neo3::{
    builder::{ContractSigner, Transaction, TransactionSigningContext},
    neo_clients::HttpProvider,
    neo_types::ContractParameter,
};
use neo3::prelude::H160;

// For verify(2, "neo"), the VM pushes "neo" first and 2 last.
let approved = ContractSigner::called_by_entry(
    H160::from_low_u64_be(7),
    &[ContractParameter::string("neo".into()), ContractParameter::integer(2.into())],
);
let mut tx = Transaction::<HttpProvider>::new();
tx.script = vec![0x40];
tx.valid_until_block = 100;
tx.signers.push(approved.clone().into());
let request = TransactionSigningContext::new(&tx, 42)?;
let json = serde_json::to_string(&request.to_context())?;

let received = serde_json::from_str(&json)?;
let checked = TransactionSigningContext::from_context_with_contracts(
    &received, 42, &[approved],
)?;
let assembled = checked.finish::<HttpProvider>()?;
assert_eq!(assembled.witnesses[0].invocation_script(), b"\x0c\x03neo\x12");
# Ok::<(), Box<dyn std::error::Error>>(())
```

This example only assembles a witness. For a transaction with account and
contract signers, add the account signatures as in the previous example.
Supply verification parameters in VM push order to `ContractSigner`. The SDK
converts them to method order for the JSON exchange. Empty argument lists
are supported. A top-level null value denotes an unfilled parameter.

### Parse contract arguments without rounding integers

Pass the original JSON text to `parse_contract_arguments`. It preserves signed
256-bit integers, including values above `u64::MAX`. An intermediate
`serde_json::Value` can round them before the SDK sees the input.

```rust
use neo3::neo_types::{parse_contract_arguments, parse_contract_data, ContractParameterExt};

let args = parse_contract_arguments(
    r#"[18446744073709551617, "0x00ff", {"type":"String","value":"0x00ff"}]"#,
)?;
assert_eq!(args[0].to_json()["value"], "18446744073709551617");
assert_eq!(args[1].as_bytes()?, [0, 255]);
assert_eq!(args[2].as_string()?, "0x00ff");

let metadata = parse_contract_data(r#"{"name":"0x00ff","edition":2}"#)?;
assert_eq!(metadata.to_map()?[0].1.as_string()?, "0x00ff");
# Ok::<(), Box<dyn std::error::Error>>(())
```

Arguments accept N3 typed objects, `0x` hex bytes and `@` followed by an N3
address or a Hash160. For plain JSON metadata, `parse_contract_data` turns
objects into ordered VM maps and keeps strings literal. Both parsers reject
fractional numbers and exponents. Quote these to pass text. A VM map key
must be a boolean, an integer or a byte string up to 64 bytes, measured
after UTF-8 encoding for text. Keys must be distinct after VM encoding.
For example, `"A"` and `"0x41"` both push the byte `0x41`.

### Read stack values and GAS without rounding

The RPC client checks integers in invocation results, notifications, logs
and iterators. For a standalone stack item, use `parse_rpc_stack_item`.
Send large integers as decimal strings in RPC responses. Floating-point
JSON numbers cannot preserve the original digits.

```rust
use neo3::{InvocationResult, neo_types::parse_rpc_stack_item};

let item = parse_rpc_stack_item(r#"{"type":"Integer","value":"18446744073709551617"}"#)?;
assert_eq!(item.to_bigint().unwrap().to_string(), "18446744073709551617");

let report: InvocationResult = serde_json::from_str(r#"{"state":"HALT"}"#)?;
assert_eq!(report.gas_consumed_units()?, None);
let priced = report.with_gas_consumed("0.00000001");
assert_eq!(priced.gas_consumed_units()?, Some(1));
# Ok::<(), Box<dyn std::error::Error>>(())
```

An integer `gasconsumed` amount is already in base units. Quoted decimal
text such as `"1.0"` means one GAS (100,000,000 base units). The SDK
rejects unquoted floating-point amounts. A reported zero yields `Some(0)`.
If a read-only function omits the amount, `None` means the cost is unknown.

### Look up Neo Name Service records

`NeoNameService::get_record` reads a stored value. `resolve` follows aliases
and `resolve_address` checks the N3 address in a TXT record. Use
`RpcClient::with_nns_resolver` to choose the deployed contract for each network.
Use `get_registration_quote` for public availability and annual price,
`get_registration` for the owner and expiration, and `get_all_records_up_to`
for a bounded list including subdomains.
See the [NeoNS tutorial](docs/src/tutorials/nns.md) and
[read-only example](examples/neo_nns/README.md).

### Read NEP-11 properties

Use the token ID bytes returned by `get_nep11_balances` directly. For a text
ID, pass its UTF-8 bytes. The RPC client handles the hex encoding.

```rust,no_run
use neo3::{neo_clients::{HttpProvider, RpcClient}, prelude::*};

async fn read_domain(client: &RpcClient<HttpProvider>, contract: H160) -> Result<(), ProviderError> {
    let properties = client.get_nep11_properties_bytes(contract, b"neow3j.neo").await?;
    if let Some(name) = properties.name() {
        println!("{name}");
    }
    Ok(())
}
```

`properties.fields` distinguishes an absent key from an explicit `null`.
Use `decode_base64` only for fields the contract encodes as binary.
The older `get_nep11_properties` method takes hex and omits null values.

### Read NEO governance and native contract data

The [system contract guide](docs/contracts/system-contracts.md) covers
`get_account_state_exact`, bounded candidate queries, validator and
committee keys, policy fees, Notary deposits and the Oracle request price. It also shows
how to build unsigned votes and resolve a name before reading balances.

### Read contract iterators

`NeoIterator` consumes values included with the invocation before requesting
more from the node. A short batch may be the local prefix. For manual
traversal, stop on an empty batch or an error, then call `terminate_session`.
For automatic cleanup, use `collect_up_to` or `collect_all`.

```rust,no_run
use neo3::{
    neo_clients::{HttpProvider, RpcClient},
    neo_contract::{ContractError, PolicyContract},
};

async fn read_blocked(client: &RpcClient<HttpProvider>) -> Result<(), ContractError> {
    let contract = PolicyContract::new(Some(client));
    let iter = contract.get_blocked_accounts().await?;
    match iter.collect_up_to(50, 10).await {
        Ok(items) => println!("Read {} blocked accounts", items.len()),
        Err(ContractError::IteratorTruncated) => {
            eprintln!("The node omitted results. Use a session-enabled node.");
        }
        Err(error) => return Err(error),
    }
    Ok(())
}
```

For inline-only results, `is_truncated()` indicates that the node has more
items than it returned. A limit that fits the available values succeeds.
Larger limits and `collect_all` return `IteratorTruncated` in this case.
An empty response to a positive count ends traversal. After a failed or
cancelled traversal the node may have advanced. The SDK prevents a second
read from silently skipping a batch. Close the session and restart the query.

For raw invocations, `InvocationResult::iterator_expansion(index)` gives
access to the preloaded values and truncation flag at a stack position.
Use `client.close_invocation_session(&mut result).await?` after the last
read. Closing releases all iterators attached to that response.

### Verify a contract identity

`RpcClient` checks the returned script hash, signed 32-bit ID or native
name against the lookup. Native contracts have negative IDs. The client
recomputes their hashes using the case-sensitive names in their manifests.
It rejects duplicate IDs, hashes and names in a native contract list.
`ProductionRpcClient` checks contract identity before caching a result.

```rust
use neo3::neo_contract::{calculate_contract_hash, native_contract_hash};
use primitive_types::H160;

let neo = native_contract_hash("NeoToken")?;
assert_eq!(neo, calculate_contract_hash(H160::zero(), 0, "NeoToken")?);
# Ok::<(), neo3::neo_contract::ContractError>(())
```

For a user contract use the sender, NEF checksum and manifest name from
the original deployment. An update can change the NEF while the contract
retains its deployed script hash.

`calculate_contract_hash` follows the [Neo C# script builder](https://github.com/neo-project/neo-vm/blob/master/src/Neo.VM/ScriptBuilder.cs).
When the NEF checksum equals 16, its `PUSH16` encoding differs from the
`PUSHINT8 16` emitted by [NeoGo v0.123.0](https://github.com/nspcc-dev/neo-go/blob/v0.123.0/pkg/vm/emit/emit.go).
Use `calculate_neogo_contract_hash` to reproduce that node's deployment hash.
For every other checksum the helpers return the same result.

### List deployed contracts

`ContractManagement::get_contract_hashes_iterator` reads non-native contracts
in the node's order. It decodes the four-byte big-endian ID separately from
the hash's VM byte order. For a bounded read, `get_contract_hashes_up_to(limit,
batch_size)` closes the session and handles empty iterators whose values
array was omitted. It uses one bounded VM script if the node supplied
neither values nor a session handle. Use `get_contract_hashes_expanded(limit)`
to request the VM script directly.

```rust,no_run
use neo3::{
    neo_clients::{HttpProvider, RpcClient},
    neo_contract::{ContractError, ContractManagement},
};

async fn list_contracts(client: &RpcClient<HttpProvider>) -> Result<(), ContractError> {
    let management = ContractManagement::new(Some(client));
    for row in management.get_contract_hashes_up_to(50, 10).await? {
        println!("{} {:#x}", row.id, row.hash);
    }
    Ok(())
}
```

If the caller enforces a timeout, borrow the iterator with
`collect_up_to_ref` so it remains available for cleanup. Dropping the
future alone cannot close the session.

```rust,no_run
use neo3::{
    neo_clients::{HttpProvider, RpcClient},
    neo_contract::ContractManagement,
};
use std::time::Duration;

async fn bounded_read(client: &RpcClient<HttpProvider>) -> Result<(), Box<dyn std::error::Error>> {
    let management = ContractManagement::new(Some(client));
    let mut iter = management.get_contract_hashes_iterator().await?;
    let read = tokio::time::timeout(Duration::from_secs(5), iter.collect_up_to_ref(50, 10)).await;
    if read.is_err() {
        iter.terminate_session().await?;
    }
    let rows = read??;
    println!("Read {} contracts", rows.len());
    Ok(())
}
```

### Read event pages in one pass

Both `AccountEventQuery` and `ContractEventQuery` support a cursor. A cursor
reads each block and log once on a successful scan. Repeated `execute` calls
with increasing offsets rescan earlier blocks.

```rust,no_run
use neo3::neo_clients::{HttpProvider, RpcClient};
use neo3::neo_contract::{ContractError, ContractEventQuery};
use neo3::sdk::Token;

async fn transfers(client: &RpcClient<HttpProvider>) -> Result<(), ContractError> {
    let mut cursor = ContractEventQuery::new(Token::GAS.contract_hash())
        .successful_only()
        .event_name("Transfer")
        .block_range(100, 109)
        .page_size(25)
        .limit(100)
        .cursor(client)?;
    loop {
        let events = cursor.next_records().await?;
        if events.is_empty() {
            break;
        }
        for record in events {
            let (tx, execution, notification) = record.position();
            println!("{} {tx:#x} {execution} {notification}", record.event.block_index);
        }
    }
    Ok(())
}
```

Notification indexes restart at zero in each execution. Use `EventRecord::position`
to distinguish identical notifications in a stable block range on one network.
Both queries offer `execute_records` for a single page and `records_from_log`
for an existing transaction log. `next_records` and `next_page` share one cursor.
The latter keeps the original result type without the execution index.

By default both queries include notifications from faulted transactions.
Use `successful_only()` to discard logs with faults or exceptions before
counting matches. An empty execution list leaves the cursor on the same
transaction so you can retry after the node finishes indexing.

The cursor applies `offset` once and `limit` across all pages. Its default
page size is 100. After a failed request, retrying on the same cursor preserves
the partial page. Use a stable block range because cursors do not detect chain
reorganizations. A single `execute` call retains its existing unbounded default.

### Read contract storage in pages

`RpcClient::storage_cursor` scans live storage without collecting all pages.
Use `storage_cursor_by_id` for a numeric contract ID. Both accept a hex prefix
and a starting index. Creating a cursor performs no network requests.

```rust,no_run
use neo3::neo_clients::{HttpProvider, ProviderError, RpcClient};
use neo3::ScriptHash;

async fn scan(client: &RpcClient<HttpProvider>, contract: ScriptHash) -> Result<(), ProviderError> {
    let mut cursor = client.storage_cursor(contract, "0x01", 0)?;
    while let Some(page) = cursor.next_page().await? {
        for item in page.results {
            println!("{} {}", item.key, item.value);
        }
        // Save the continuation after processing the whole page.
        println!("Next index {:?}", cursor.next_index());
    }
    Ok(())
}
```

The entry fields contain Base64 text. Use `key_bytes()` and `value_bytes()`
for decoded data. If a request fails, `next_index()` still points to the same
page. Live storage can change during a scan. To read a specific state root,
use `find_states` or `get_state_bytes`. Pass the result of `get_proof_bytes`
directly to `verify_proof_bytes` to ask the RPC node to verify a proof.

### Transaction Simulation

The following example simulates a script against a local node and prints the fees in base units. It does not broadcast a transaction.

```rust,no_run
use std::sync::Arc;
use neo3::neo_builder::{AccountSigner, ScriptBuilder, ScriptBuilderExt, Signer};
use neo3::neo_clients::{HttpProvider, RpcClient};
use neo3::neo_protocol::{Account, AccountTrait};
use neo3::sdk::transaction_simulator::TransactionSimulator;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let client = Arc::new(RpcClient::new(HttpProvider::new("http://localhost:10332")?));
    let mut simulator = TransactionSimulator::new(client);
    let account = Account::create().map_err(|_| "account creation failed")?;
    let signer: Signer = AccountSigner::called_by_entry(&account)
        .map_err(|_| "signer creation failed")?
        .into();
    let script = ScriptBuilder::new().push_data(vec![0x01, 0x02]).to_bytes();
    let result = simulator.simulate_script(&script, vec![signer]).await?;
    println!("VM state: {:?}", result.vm_state);
    if let Some(fee) = result.total_fee {
        println!("Total fee in GAS base units: {fee}");
    }
    for warning in result.warnings {
        println!("{}", warning.message);
    }
    Ok(())
}
```

A successful simulation means the VM halted without an exception. Check
the method's return value and the first signer's fee coverage warning before
sending. The default cache lasts 60 seconds. The [simulation guide](docs/guides/transaction-simulation.md)
shows how to request a fresh quote on every call.

### Neo X & EVM Integration

Query the balance of a temporary Neo X wallet through the configured third-party RPC endpoint.

```rust,no_run
use neo3::neo_x::NeoXWallet;
use neo3::sdk::unified::EcosystemClient;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let wallet = NeoXWallet::create_random();
    let client = EcosystemClient::new_neox_anti_mev(wallet);
    let balance = client.get_balance().await?;
    println!("EVM balance in wei: {balance}");
    Ok(())
}
```

### Traditional API (still supported)

```rust,no_run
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

### Batch reads over HTTP

On a node that accepts JSON-RPC batches, read multiple hashes in one POST.
Results follow the requested order even if the node sends them out of order.

```rust,no_run
use neo3::neo_clients::{HttpProvider, ProviderError, RpcClient};

async fn print_hashes(client: &RpcClient<HttpProvider>) -> Result<(), ProviderError> {
    let indices = [8, 3, 5];
    let results = client.get_block_hashes_batch(&indices).await?;
    for (index, result) in indices.into_iter().zip(results) {
        match result {
            Ok(hash) => println!("{index} {hash:#x}"),
            Err(error) => eprintln!("Block {index} failed with {error}"),
        }
    }
    Ok(())
}
```

Use `get_blocks_batch(&ids, true)` for full blocks or `false` for headers.
Each `BlockId` can contain an index or hash. For other independent methods,
`request_batch` takes a slice of method and parameter pairs. Use
`serde_json::Value` for mixed result types. The SDK accepts up to 100 calls
per batch. The node may enforce a smaller limit, and the response size limit
covers the whole batch. A missing, repeated or unknown response ID fails
the entire request. Execution order is unspecified and a failed batch can
already have taken effect. Even `RetryClient` sends each batch only once.

For single calls, `RetryClient` and `ProductionRpcClient` also avoid replaying
known transaction and block submissions, wallet changes and iterator operations.
When a submission loses its response, check the original transaction hash
before deciding whether to submit again. Custom RPC methods remain subject
to the configured retry policy.

## Upgrading from 6.x

| Area | What to change in 7.0 |
| --- | --- |
| Block height | `Neo::get_block_height()` now returns the zero-based index. Use `get_block_count()` for the count including genesis. |
| Name service | Store `neo_contract::NameState::expiration` as `u64`. Current NeoNS deployments report Unix milliseconds. Older values retain their original unit. |
| Metrics | Read `HistogramStats` from `MetricsSnapshot::histograms`. Use count, sum, min, max and cumulative buckets in place of raw sample arrays. |
| Raw submissions | `ProductionRpcClient::send_raw_transaction` takes hex. For bytes use `send_raw_transaction_bytes`. For pre-encoded Base64 use `call("sendrawtransaction", ...)`. |
| TestNet | Check saved profiles against network magic `894710606`. Built-in networks verify the node before use. |
| Contract scripts | Rebuild and sign scripts that depend on the old VM map ordering or empty-map encoding. Existing signed bytes remain unchanged. |

If upgrading directly from 5.x, also review the builder and hash changes below.

## v6.0.0 Breaking Changes

### TransactionBuilder ownership

In v5, setters changed a mutable builder in place. In v6, each setter takes
ownership of the builder and returns the updated builder. Chain calls or
bind the return value. The transaction returned by `build()`, `sign()` or
`get_unsigned_tx()` can outlive the builder and still borrows the RPC client.

```rust,no_run
use neo3::neo_builder::{Signer, Transaction, TransactionBuilder};
use neo3::neo_clients::{HttpProvider, RpcClient};

async fn sign<'a>(
    client: &'a RpcClient<HttpProvider>,
    script: Vec<u8>,
    signers: Vec<Signer>,
    expiry: u32,
) -> Result<Transaction<'a, HttpProvider>, Box<dyn std::error::Error>> {
    let builder = TransactionBuilder::with_client(client)
        .set_script(Some(script))
        .set_signers(signers)?
        .valid_until_block(expiry)?;
    Ok(builder.sign().await?)
}
```

`builder.validate_for_signing()?` checks local signing readiness without
contacting the node. `Wallet::sign_transaction` takes the builder by value
and signs for the first signer. Use `Wallet::add_transaction_witness` for
the next account on the same transaction. See the
[example with two wallets](docs/src/tutorials/transactions.md#collecting-witnesses-from-separate-accounts).

### Other breaking changes

| v5.0.0 | v6.0.0 |
|---|---|
| `NameState::expiration: u32` | `u64`, preserving the contract timestamp |
| `InvocationResult` struct literals | Add `iterator_expansions: Default::default()` or use `InvocationResult::new` |
| `sdk::TxHash = String` | `sdk::TxHash = H256` (matches `neo_types::TxHash`) |
| `Neo3Error` (not deprecated) | `Neo3Error` deprecated since 6.0.0; use `NeoError` |

## v5.0.0 Breaking Changes

The SDK shares protocol types with the Neo node crates. Extension traits
provide SDK methods for canonical keys and transaction types. Private keys
and signatures retain byte-array wrappers.


### Type replacements

| v4.x (SDK-owned) | Current SDK type |
|---|---|
| `neo3::neo_types::VMState` | `neo3::prelude::VmState` (re-export of `neo3_vm::VmState`) |
| `neo3::crypto::KeyPair` (struct) | `neo3::crypto::KeyPair` (re-export of `neo3_wallets::KeyPair`) + `KeyPairExt` trait |
| `neo3::crypto::Secp256r1PublicKey` (struct) | `neo3::crypto::Secp256r1PublicKey` (re-export of `neo3_cryptography::ECPoint`) + `Secp256r1PublicKeyExt` |
| `neo3::crypto::Secp256r1PrivateKey` (struct) | `Secp256r1PrivateKey` wraps `[u8; 32]` |
| `neo3::crypto::Secp256r1Signature` (struct) | `Secp256r1Signature` wraps `[u8; 64]` |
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
| `KeyPair::new_random()` | `KeyPair::generate()?` |
| `KeyPair::from_secret_key(&[u8])` | `KeyPair::from_private_key(&[u8])` |
| `key_pair.public_key()` | `KeyPairExt::public_key_ref(&key_pair)` |
| `key_pair.sign(msg)` | `KeyPairExt::sign(&key_pair, msg)` |
| `key_pair.export_as_wif()` | `KeyPairExt::export_as_wif(&key_pair)` or `key_pair.to_wif()` |
| `VMState::into_canonical()` / `From<neo3_vm::VmState>` | Not needed — `VMState` is gone; use `VmState` directly |
| `neo_types::var_size(n)` | Delegates to `neo3_codec::var_int::encoded_len` (same result) |

### Migration

Replace the v4 `VMState` import with `VmState` from the prelude. Replace
`KeyPair::new_random()` with `KeyPair::generate()` and handle the result.

```rust
use neo3::{crypto::KeyPair, prelude::VmState};

let key_pair = KeyPair::generate()?;
let state = VmState::Halt;
# Ok::<(), Box<dyn std::error::Error>>(())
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

## Measuring performance

Run the signing, script assembly and batch signing benchmarks from the repository root.

```bash
cargo bench --locked -p neo3 --bench production_benchmarks
```

Criterion writes results under `target/criterion/`. Compare revisions on the same
machine with the same Rust toolchain and build settings. Measure RPC and WebSocket
latency against your own node, since these local benchmarks exclude network time.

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
