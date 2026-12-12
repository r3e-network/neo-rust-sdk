# Basic Examples

These examples cover fundamental Neo N3 operations. Start here if you're new to Neo N3 or NeoRust.

## 📚 Examples

Balance queries, the local transfer preview and the event scan use TestNet.
Set `NEO_RPC_URL` to use another TestNet node. The examples verify the network
before reading account data or preparing the transfer.

### 01. Network Connection (`01_connect_to_network.rs`)
Learn how to connect to Neo N3 nodes and check network status.

**What you'll learn:**
- Connecting to TestNet and MainNet
- Checking node health and block height
- Handling network errors gracefully
- Verifying a custom node's network magic before querying it

**Run:**
```bash
cargo run --locked -p basic-examples --example 01_connect_to_network
cargo run --locked -p basic-examples --example 01_connect_to_network -- mainnet
```

TestNet is the default. Set `NEO_RPC_URL` to check a custom endpoint
against the chosen network. A mismatched network stops the example before
the block query. All calls are read-only.

### 02. Wallet Creation (`02_create_wallet.rs`)
Create and manage Neo N3 wallets securely.

**What you'll learn:**
- Creating new wallets with secure random keys
- Generating addresses from public keys
- Verifying a WIF round trip without printing the exported key
- Best practices for key storage

**Run:**
```bash
cargo run --locked -p basic-examples --example 02_create_wallet
```

### 03. Balance Queries (`03_check_balance.rs`)
Query native token balances for the sample account. To check your own public N3 addresses, append `-- ADDRESS [ADDRESS ...]` to the command.

**What you'll learn:**
- Checking NEO and GAS balances
- Querying NEP-17 token balances
- Understanding asset decimals and formatting
- Handling non-existent accounts

**Run:**
```bash
cargo run --locked -p basic-examples --example 03_check_balance
```

### 04. Simple Transfers (`04_send_transaction.rs`)
Preview a 1 NEO TestNet transfer between fresh accounts. The example signs locally and never broadcasts. An unfunded account cannot complete a transfer.

**What you'll learn:**
- Building basic transfer transactions
- Calculating network fees
- Signing transactions securely
- Inspecting the estimated system and network fees

**Run:**
```bash
cargo run --locked -p basic-examples --example 04_send_transaction
```

### 05. Transaction inclusion (`05_track_transaction.rs`)

Look up an existing transaction ID on TestNet or set `NEO_RPC_URL` to a node
on the network where the transaction was submitted. The example checks the
reported block for the ID and waits up to 60 seconds. It makes read-only calls
and requires no wallet. A timeout leaves the outcome unknown.

```bash
cargo run --locked -p basic-examples --example 05_track_transaction -- "$TX_HASH"
```

### 06. Account events (`nep91_basic.rs`)

Read up to 30 `Transfer` notifications from the latest ten TestNet blocks.
The cursor returns up to ten matches per page. It fetches each block and
transaction log once. A quiet account may have no matches.

```bash
cargo run --locked -p basic-examples --example nep91_basic
```

To filter by account and emitting contract, pass a public N3 address followed
by an optional contract hash. This example selects GAS transfers.

```bash
cargo run --locked -p basic-examples --example nep91_basic -- NM7Aky765FG8NhhwtxjXRx7jEL1cnw7PBP d2a4cff31913016155e38e474a2c06d08be276cf
```

## 🎯 Learning Path

1. **Start with 01_connect_to_network** - Understand network basics
2. **Move to 02_create_wallet** - Learn wallet fundamentals
3. **Try 03_check_balance** - Query blockchain data
4. **Try 04_send_transaction** - Preview a signed transaction
5. **Try nep91_basic** - Read recent account events in pages

## 🔧 Prerequisites

- Rust 1.100 or later
- Internet access for live RPC examples

## Network settings

The network example queries both MainNet and TestNet. Wallet creation runs offline. Balance queries, the transfer preview and the event scan use TestNet. None of these examples broadcasts a transaction.

Run the offline regression tests from the workspace root.

```bash
cargo test --locked -p basic-examples --examples
```

## 💡 Tips

- Always test on TestNet first
- Never commit private keys to code
- Use proper error handling
- Validate all inputs

## 🚀 Next Steps

After completing basic examples, move to:
- [Intermediate Examples](../intermediate/) - Contract interaction and advanced operations
- [Advanced Examples](../advanced/) - Production patterns and DeFi integration
