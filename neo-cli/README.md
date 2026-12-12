# Neo CLI

A command-line interface for interacting with the Neo N3 blockchain, built on the NeoRust SDK (`neo3`).

[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](https://opensource.org/licenses/MIT)

## Overview

Neo CLI wraps common SDK workflows into a single tool: network connectivity checks, wallet management, contract operations, token helpers, NFT operations, NeoFS gateway access, and project generation templates.

## Installation

### From Source

```bash
# Clone the repository
git clone https://github.com/r3e-network/neo-rust-sdk.git
cd neo-rust-sdk

# Build the CLI tool
cargo build --release -p neo-cli

# Run the CLI
./target/release/neo-cli --help
```

### Using Cargo

```bash
# If/when published to crates.io:
cargo install neo-cli
```

## Quick Start

```bash
# Show top-level help
neo-cli --help

# Initialize the optional profile in $HOME/.neo-cli/config.json
neo-cli init

# Create a wallet file (prompts for password unless provided)
neo-cli wallet create --path my-wallet.json

# Check a network for this invocation
neo-cli network connect --network testnet

# Inspect network state
neo-cli network status
neo-cli network block

# Token/DeFi helpers
neo-cli de-fi token NEO
neo-cli de-fi balance GAS NM7Aky765FG8NhhwtxjXRx7jEL1cnw7PBP

# Check NeoFS connection status
neo-cli fs status

# Generate a new project from templates
neo-cli generate --list
neo-cli generate --template nep17-token my-token
```

## Command Reference

Run `neo-cli --help` (and `neo-cli <command> --help`) for the full set of flags and subcommands.

### Interactive wizard

Run `neo-cli wizard` for guided wallet operations, balance queries, transfer
simulation, read-only contract calls and project generation. Use `--config`
and `--network` before `wizard` to start with a specific profile or endpoint.
Connecting to another network updates the current session after verification.
The saved default stays unchanged. Each wallet operation asks for its file
and keeps no password for the next menu action.

The transfer menu only simulates. Use `wallet send` or `de-fi transfer` for a
signed transfer. Local wallet operations and project generation also work
when the RPC configuration needs repair.

### Project templates

`neo-cli generate --list` prints the template IDs used by `--template`.
The wizard offers the same five choices. Neither project generation nor
template discovery needs a network profile.

```bash
neo-cli generate --template nep17-token --dir ./examples token-reader
cd ./examples/token-reader
cargo run -- info
cargo run -- balance NM7Aky765FG8NhhwtxjXRx7jEL1cnw7PBP
```

The NEP-17 client reads GAS on TestNet by default. Set `NEO_RPC_URL` and
`NEP17_CONTRACT_HASH` to select a different node and token. The `basic-dapp`
client reads its endpoint and public address from `config.toml`. An optional
`wallet_path` selects the default address of an existing NEP-6 wallet.
The NFT, DeFi and oracle starters check connectivity and leave application
logic to the generated project. Set `NEP11_CONTRACT_HASH` for the NFT starter.

### Network

`network connect` checks a node for one invocation. Use `network set-default`
to choose a saved network for future commands. `network list` marks the current
selection, including a one-time `--network` override.

```bash
neo-cli --config ./lab.json init --network local
neo-cli --config ./lab.json network add --name lab --url http://127.0.0.1:50012 --offline
neo-cli --config ./lab.json network set-default --name lab
neo-cli --config ./lab.json network list
neo-cli --config ./lab.json --network testnet network list
neo-cli --config ./lab.json network set-default --name local
neo-cli --config ./lab.json network remove --name lab --yes
```

By default `network add` requests `getversion` and stores the reported network
magic in `chain_id`. Supply `--network-type testnet` or `--chain-id NUMBER` to
require a particular chain. `--offline` skips the initial request. The
`connect`, `ping` and `status` commands check the reported magic against
the configured value when known. Use `network peers` and `network block` for
peer and block details. Before removing a saved default, choose another one.

### Blockchain status and export

```bash
neo-cli blockchain status
neo-cli --format json blockchain status
neo-cli blockchain export --path ./blocks --start 30 --end 35
neo-cli --format json blockchain export --path ./blocks --start 36 --end 60 --batch-size 5
```

Status checks the configured network magic when known. Optional mempool and
connection counts show `Unavailable` if the node cannot provide them.
JSON output uses `null` for unavailable counters and keeps zero counts as
numbers. The `application` object reports the node's `save_invocations`,
`keep_only_latest_state` and `remove_untraceable_blocks` flags when available.
A missing setting or object appears as `null`. An explicit `false` means
the node reports the setting is off.

Export checks the saved network magic before creating the destination.
The range includes both endpoints. The default sends one request per block.
On nodes supporting JSON-RPC batches, `--batch-size 5` fetches up to five
blocks per POST. Choose 1 through 100 and reduce the size if a response
exceeds the node or client limit. The CLI never retries a rejected batch.

With `--format json`, a successful export writes one summary object with
`path`, `start`, `end`, `exported` and `batch_size`. The end is the last
included index, even when the command selected it from the current tip.
On failure, stderr reports the error and stdout stays empty.

Each `block_N.json` replaces an existing file only after the new document
has been written completely. From
the second block onward, the parent hash must match the preceding block in
this run. On failure, already exported blocks remain on disk. After a chain
reorganization, check the last common block before restarting the export.

For scripts, `--format json` also returns a single JSON object from
`blockchain show-block`, `show-header`, `show-tx` and `show-contract`.
`raw-block` prints a JSON string in this mode and bare Base64 or hex
in text mode.

### Raw blocks and headers

```bash
neo-cli --network mainnet blockchain raw-block --identifier 0
neo-cli --network mainnet blockchain raw-block --identifier "$BLOCK_HASH" --header-only --hex
```

Use a decimal index or a 64-digit hexadecimal hash with an optional `0x`
prefix. The default output is one line of Base64. `--header-only` requests
the serialized header and witness without the transaction list. `--hex` prints
lowercase hexadecimal. Invalid or mismatched replies produce a nonzero exit
status and no payload on standard output.

### Historical events

```bash
neo-cli --network mainnet blockchain events --from 15655900 --contract 0xd2a4cff31913016155e38e474a2c06d08be276cf --event Transfer --successful-only
neo-cli --network testnet blockchain events --from 100 --to 109 --account "$N3_ADDRESS" --limit 25
```

Supply a contract hash, an account (address or display hash), or both. The
account filter searches notification state for the account's bytes. Event names
are case-sensitive. `--to` is inclusive and defaults to `--from`. The command
reads one block at a time and requests the application log of each transaction.
Keep ranges small. Use `--offset` to skip matches, then `--limit` to stop early.

Output is a JSON array. `execution_index` and `notification_index` refer to
the unfiltered log. `log_successful` is true when every execution halted without
an exception. By default the array also includes events from faulted transactions.
A failed scan exits with an error before writing any records.

### Replay executions and inspect calls

```bash
neo-cli --network mainnet blockchain executions --identifier 15655900
neo-cli --network mainnet blockchain executions --identifier "$BLOCK_HASH" --state fault
neo-cli --network mainnet blockchain executions --identifier "$BLOCK_HASH" --container "$TX_HASH"
neo-cli --network mainnet blockchain app-log --hash "$TX_HASH"
```

`executions` reads one block and its application logs. It returns a JSON
array ordered by `OnPersist`, transaction executions and `PostPersist`.
Each row has `container`, `execution_index` within that container's log and
`execution`. Use `--state halt|fault` and `--container` together or separately.
Filtering keeps the original indexes. A missing log fails the command before
any records are printed. This query reads all transaction logs even with a
filter. Use `app-log` for a single known transaction.

When the node saves contract calls, `app-log`, `executions` and the live
execution feed include `invocations`. A missing list means the data is
unavailable. Each call includes `hash`, `method`, `argumentscount` and
`truncated`. The `arguments` field is a typed VM array when available.
Check `vmstate` before interpreting a recorded call.

### Whole-block notifications

```bash
neo-cli --network mainnet blockchain block-notifications --identifier 15655900
neo-cli --network mainnet blockchain block-notifications --identifier "$BLOCK_HASH" --event Transfer --from-logs
neo-cli --network mainnet blockchain app-log --block --hash "$BLOCK_HASH"
```

`block-notifications` prints a JSON object with `onpersist`, `application`
and `postpersist` arrays for HALT executions. Empty groups are omitted, so
`{}` means no matches. Each entry has a `container` (block hash for persistence
hooks or transaction ID for application events), `contract`, `eventname` and
`state`. Use `--contract` and `--event` together or separately.

The command tries `getblocknotifications` first. If the method is missing
(JSON-RPC `-32601`), it reads the block and its application logs. Pass
`--from-logs` to take that path directly. It requires block and transaction
logs and makes two requests plus one per transaction. A missing log fails
the command. Use `app-log --block` for the full persistence executions.

### Live NeoGo events

```bash
neo-cli blockchain subscribe --url "$NEO_WS_URL" --events block,transaction --count 5 --duration 60
neo-cli blockchain subscribe --url "$NEO_WS_URL" --state fault --duration 60
neo-cli blockchain subscribe --url "$NEO_WS_URL" --container "$TX_HASH" --count 1 --duration 60
neo-cli blockchain subscribe --url "$NEO_WS_URL" --contract 0xd2a4cff31913016155e38e474a2c06d08be276cf --event Transfer --duration 30
```

Set `NEO_WS_URL` to the WebSocket URL of a NeoGo node. Without `--url` the
command changes the selected HTTP(S) endpoint to WS(S) and uses `/ws` for a
root path. The feeds are `block`, `transaction`, `execution` and `notification`.
`--state halt|fault` and `--container` select the execution feed, including
block persistence hooks. `--contract` and `--event` select the notification
feed. Each filter applies only to its own feed. With no arguments the
command watches blocks.

Each event is one JSON line. `--duration` counts seconds after subscription
confirmation. The stream stops at the first count or duration limit or on
Ctrl+C. A missed-event report or lost connection returns a nonzero exit code.
Use `blockchain executions` to recover VM outcomes and recorded calls,
`blockchain block-notifications` to recover HALT notifications, or
`blockchain events` to scan a range for transaction notifications.
The live `container` can identify either a transaction or a block. `wallet subscribe` is for gateways with custom subscription methods.

### Transaction inclusion

```bash
neo-cli --network testnet blockchain tx-height --hash "$TX_HASH"
neo-cli --network testnet blockchain tx-height --hash "$TX_HASH" --wait 60
neo-cli --network testnet blockchain app-log --hash "$TX_HASH"
```

Use the same network as the original submission. The first command asks for
the height once. `--wait` takes a positive number of seconds, polls for the
transaction and checks that the reported block includes its ID. The ordered
list of IDs must also match the block's Merkle root. Both commands print only
the block index on success. A timeout leaves the outcome unknown. Recheck
the ID before sending another transaction. The application log shows whether
execution succeeded and requires a node with ApplicationLogs.

### Wallet

Each invocation starts a new process. `wallet open` verifies that a file can be
opened. Put `--file` before the subcommand to use that wallet for one operation.

```bash
neo-cli wallet create --path my-wallet.json --name Lab
neo-cli wallet --file my-wallet.json list
neo-cli wallet --file my-wallet.json create-address --label Savings
neo-cli wallet --file my-wallet.json balance --token GAS
neo-cli wallet --file my-wallet.json send --asset GAS --to "$N3_ADDRESS" --amount 1 --dry-run
neo-cli wallet balance --address "$N3_ADDRESS" --detailed
```

Listing addresses, viewing metadata and checking balances work with watch-only
wallets. These operations read public account data without a password. For edits,
the CLI prompts for the wallet password. A successful edit replaces the wallet
file after serialization and write completion.

### Contracts

```bash
neo-cli --format json contract neo-account --account "$ADDRESS"
neo-cli contract candidates --limit 50 --batch-size 10
neo-cli --format json contract candidates --limit 20 --expand
neo-cli --format json contract designated --role notary
neo-cli --format json contract policy
neo-cli contract blocked-accounts --limit 50 --batch-size 10
neo-cli --format json contract whitelist-fees --limit 20 --expand
neo-cli --format json contract oracle-price
neo-cli contract native --name NeoToken
neo-cli --format json contract list-native-contracts
neo-cli --format json contract get --id -5
neo-cli contract list --limit 50 --batch-size 10
neo-cli --format json contract list --limit 20 --expand
neo-cli contract get --script-hash "$HASH"
neo-cli contract call --script-hash "$HASH" --method symbol
neo-cli contract find-storage --script-hash "$HASH" --prefix 0x01 --start 0
```

`contract get` accepts exactly one of `--script-hash` and `--id`. Use a
signed 32-bit ID from `contract list` or `contract list-native-contracts`.
Negative IDs identify native contracts. The CLI checks the configured
network magic and returned identity. It also verifies each native script
hash against the canonical name in the manifest. In JSON mode `get` and
`native` return one object and `list-native-contracts` returns an array.

### Neo Name Service

Choose the [NeoNS deployment](https://docs.neo.org/docs/n3/Advances/neons/index.html)
for the network you query. The CLI requires an explicit `--resolver` hash.
These examples only read chain data.

```bash
neo-cli --format json contract nns --resolver "$RESOLVER" quote alice.neo
neo-cli --format json contract nns --resolver "$RESOLVER" registration alice.neo
neo-cli contract nns --resolver "$RESOLVER" resolve www.alice.neo --type A
neo-cli contract nns --resolver "$RESOLVER" resolve alice.neo --type TXT --direct
neo-cli contract nns --resolver "$RESOLVER" address alice.neo
neo-cli contract nns --resolver "$RESOLVER" records alice.neo --limit 25 --batch-size 5
neo-cli contract nns --resolver "$RESOLVER" roots --expand
```

- `quote` reads the annual fee and public availability together. If
  `requires_committee` is true, `available` is false even for an unowned name.
  Both price fields are then null. Otherwise prices are decimal strings.
- `registration` returns the owner, optional administrator and raw expiration
  for an active name. Current NeoNS contracts use Unix milliseconds.
- `resolve` follows aliases by default. Use `--direct` for the stored value.
  Types are A, AAAA, CNAME and TXT (default). JSON `data` is null for an
  absent record and an empty string for empty text. VM faults exit with an error.
- `address` validates the N3 address in a resolved TXT record. The address
  can differ from both the owner and the administrator.
- `records` includes subdomains. Both `records` and `roots` support the same
  limits and `--expand` behavior as `contract list`.

#### Preview a NeoNS change

Use `preview` with one or more `--account` options in signer order before the
operation. Each signer uses `CalledByEntry` scope. The command does not
open a wallet, sign or submit a transaction.

```bash
neo-cli --format json contract nns --resolver "$RESOLVER" preview \
  --account "$OWNER" register alice.neo --owner "$OWNER"
neo-cli contract nns --resolver "$RESOLVER" preview --account "$OWNER" renew alice.neo --years 2
neo-cli contract nns --resolver "$RESOLVER" preview \
  --account "$OWNER" --account "$ADMIN" set-admin alice.neo --admin "$ADMIN"
neo-cli contract nns --resolver "$RESOLVER" preview \
  --account "$ADMIN" set-record www.alice.neo --type TXT --data "example"
neo-cli contract nns --resolver "$RESOLVER" preview --account "$OWNER" clear-admin alice.neo
neo-cli contract nns --resolver "$RESOLVER" preview \
  --account "$OWNER" delete-record www.alice.neo --type TXT
```

For committee operations, use `add-root sdk` or
`set-price --prices 2,restricted,0,1.25` with the committee multisig account.
The latter simulates replacing the whole schedule. The first value is the
default annual GAS price. Each later value applies to the corresponding
label length in bytes, starting at one. Use `restricted` for lengths that
require committee approval. Each numeric price accepts up to eight
fractional digits and must be between 0 and 10,000 GAS.

JSON includes `script_hex`, `resolver`, `simulated`, execution cost
`gas_consumed` in GAS and the new raw `expiration` for a renewal (otherwise
null). VM faults and registration rejections exit with an error. A positive
simulation does not establish signer ownership or guarantee a future price.

### Notary deposits

Supply an N3 address or a 20-byte script hash. First check the minimum
GAS payment and earliest allowed lock argument. Set `TILL` to an absolute
block height with room for the chain to advance.

```bash
neo-cli --format json contract notary --account "$ADDRESS"
neo-cli contract preview-notary-deposit --account "$ADDRESS" --amount 0.25 --till "$TILL"
neo-cli contract preview-notary-lock --account "$ADDRESS" --till "$TILL"
neo-cli contract preview-notary-withdraw --account "$ADDRESS"
```

The preview commands do not open a wallet, sign or submit a transaction.
JSON includes the simulated `script_hex` and the execution cost
`gas_consumed` in GAS. The payment and balance fields `gas` and
`base_units` are decimal strings. `unlocked` requires an existing deposit
whose expiration block has been persisted.

Use `--beneficiary` on a deposit for a different owner. The requested
lock can differ from `estimated_till` when the beneficiary is not the
transaction sender. Use `--to` on withdrawal to simulate another recipient.
See the [Notary examples](../docs/contracts/system-contracts.md#notary-deposits)
for the SDK calls and lock rules.

### Contract query results

`contract neo-account` accepts an N3 address or a 20-byte script hash.
JSON output is `null` if the account has no NEO state. Otherwise it includes
`balance` in whole NEO, `balance_height`, the voting `public_key` or `null`,
and `last_gas_per_vote` as a decimal string or `null`. This raw accumulator
is separate from the account's unclaimed GAS.

`contract candidates` lists eligible public keys and their vote counts.
It supports the same paging and expansion options as `contract list`.
`contract oracle-price` returns the request fee as strings in `base_units`
and `gas`. It excludes the GAS budget for the response.

`contract designated` takes `--role notary`, `oracle`, `state-validator`
or `neofs-alphabet`. It reports compressed public keys and the block index
queried. Without `--height` it uses the last persisted block. To inspect
a change before it takes effect, pass the next block index.

`contract policy` reads eight policy settings with one VM invocation.
JSON uses `null` for getters absent from the active contract. A node or VM
error fails the command. Fees use GAS base units (datoshi), except for
`exec_pico_fee_factor` in picoGAS. One datoshi equals 10,000 picoGAS.
Use the precise factor when available, even if `exec_fee_factor` is zero.

`contract blocked-accounts` lists script hashes. `contract whitelist-fees`
lists fixed fees by `contract_hash`, `method` and `arg_count`. JSON encodes
`fixed_fee` as a decimal string in datoshi. Both commands require HF_Faun
and accept the same paging and expansion options as `contract list`.

`contract list` returns up to 100 non-native contracts by default. JSON
output is an array of `id` and `hash` pairs. Use `--limit` for the total and
`--batch-size` for each iterator request. If a node sends neither values
nor a handle, the CLI checks the result with a bounded VM script. It never
replays a failed traversal. If the node explicitly truncates the result,
use `--expand` to execute a single bounded VM script. This mode is subject
to the node's GAS and stack limits and cannot be combined with `--batch-size`.
For native contracts use `contract list-native-contracts`.

Use `contract preview-verify` for the verification trigger. Supply arguments
with `--params` and repeat `--account` in signer order for `CalledByEntry`
scope. Omit `--account` to supply no signers. For example, on a network with
HF_Faun, set `COMMITTEE` to the committee multisig address and run

```bash
neo-cli --format json contract preview-verify \
  --script-hash 0x156326f25b1b5d839a4d326aeaa75383c9563ac1 --account "$COMMITTEE"
```

JSON `accepted` describes a hypothetical signer context. No wallet is opened
and the command cannot prove that an account signed a transaction. A clean
rejection returns `accepted: false` with exit code zero. VM faults and invalid
results exit with an error.

`contract call` and `contract invoke --test-invoke` simulate the method without
submitting a transaction. Both fail on a VM fault or a reported exception.
`invoke --test-invoke` displays the consumed amount in GAS and says
`not reported` if the node omitted the amount. Both commands accept integer
base units and quoted decimal GAS from the node. They reject floating-point
JSON amounts and fractional VM integers, including in JSON output mode.

Add `--format json` before `contract` to print the invocation result as a
single JSON object. The CLI closes any returned iterator session. Buffered
prefixes with a closed continuation carry `truncated: true`. `--params` accepts a JSON array in method argument order.

```bash
neo-cli --format json contract call --script-hash "$HASH" --method balanceOf \
  --params '["@0x000102030405060708090a0b0c0d0e0f10111213"]'
```

| Argument | Value passed to the method |
| --- | --- |
| `18446744073709551617` | Exact VM integer |
| `"0x00ff"` | Two bytes, 0 and 255 |
| `"@N…"` or `"@0x…"` | Hash160 from an N3 address or 20-byte hash |
| `{"type":"String","value":"0x00ff"}` | Literal text |
| `{"type":"ByteArray","value":"AP8="}` | Base64 data using the RPC format |
| `{"type":"Map","value":[{"key":"id","value":42}]}` | Ordered VM map |

Integers must fit the signed 256-bit range. Quote fractions and exponential
notation to send text. Invalid byte and hash prefixes fail locally. Nested
errors include zero-based argument positions. The parsers accept up to 32
levels of nesting. Map keys must be distinct after encoding. For example,
`"A"` and `"0x41"` are the same byte string. NFT JSON properties and transfer data keep ordinary
strings literal and map object fields in source order. Free-form transfer
notes are also accepted.

#### Preview or submit a contract transaction

`contract invoke`, `deploy` and `update` accept `--test-invoke` (also
`--dry-run`). A preview calls `invokefunction` and needs no password.
Use `--account` to simulate the payer's `CalledByEntry` scope from a public
address. An explicit `--wallet` selects its default account or checks that
the selected account belongs to it. An anonymous `contract call` uses no signer.

```bash
neo-cli --format json contract invoke --script-hash "$HASH" --method symbol \
  --test-invoke --account "$N3_ADDRESS"
neo-cli contract deploy --nef app.nef --manifest app.manifest.json --dry-run
neo-cli contract update --script-hash "$HASH" --nef app.nef \
  --manifest app.manifest.json --wallet my-wallet.json --dry-run
```

For submission, pass `--wallet PATH` and omit the simulation flag. The CLI
prompts for the NEP-6 password, signs and submits the transaction. It
requires an unlocked single-signature account with a signing key. Use a
simulation first to review the method and expected costs. Saved nonzero
chain IDs and wallet network constraints are checked before signing.
A submitted transaction still needs confirmation.

`deploy` calls ContractManagement. `update` calls the target contract's
two-argument `update(nef, manifest)` method. Both receive the NEF and the
original UTF-8 manifest as byte arrays. For a different update ABI, use
`contract invoke` with the contract's method and argument list.

Storage keys and prefixes are hexadecimal. The CLI accepts one optional `0x`
or `0X` prefix and returns Base64 values. Use `--format json` for a JSON string
when reading a single key.

```bash
neo-cli --format json contract storage --script-hash "$HASH" --key 0x01
neo-cli contract find-storage --script-hash "$HASH" --prefix 01 --pages 3
neo-cli blockchain find-storage --contract "$HASH" --prefix 01 --start 20 --all
```

Both `find-storage` commands return one page by default. With `--pages N` or
`--all`, stdout contains a JSON array of pages in node order. The CLI writes
each page as it arrives. A failed scan exits with an error and reports the
next `--start` index on stderr. If earlier pages succeeded, stdout retains
those pages in a closed array. Storage can change between requests.

### NEP-17 tokens

```bash
neo-cli de-fi token NEO
neo-cli de-fi balance GAS "$N3_ADDRESS"
neo-cli de-fi --wallet my-wallet.json transfer GAS "$N3_ADDRESS" 0.001 "test memo" --dry-run
```

Balances and supply retain full VM integer precision. The optional `name`
method can be absent. Required methods must halt and return a valid value.
`de-fi --wallet PATH transfer` accepts a token, recipient, amount and optional
UTF-8 data as positional arguments. Transfer amounts can use up to `2^255 - 1`
base units, subject to the token's decimal scale and contract rules.

Use `--dry-run` with `wallet send` or `de-fi transfer` to simulate a transfer
from a watch-only or encrypted wallet without signing or broadcasting. The RPC
node sees the sender, recipient, amount and any transfer data. Simulation checks
the contract response. It cannot guarantee that a later transaction will be
accepted or cover its fees. For a live transfer the CLI displays the sender and
token contract and asks for confirmation before signing.

If you choose to wait for confirmation, the CLI checks block inclusion
and the transfer result within a single ten-minute window. It reports a
VM fault or a Boolean `false` as a failed transfer. If the node lacks
`getapplicationlog`, the transaction can be included while the transfer
outcome remains unknown. Check `neo-cli blockchain app-log --hash <tx-hash>`
on a node with application logs before retrying.

### NEP-11 NFTs

```bash
neo-cli --network mainnet --format json nft info --contract 0x50ac1c37690cc2cfc594472833cf57505d5f46de --token-id neow3j.neo
neo-cli --network mainnet nft metadata --contract 0x50ac1c37690cc2cfc594472833cf57505d5f46de --token-id 0x6e656f77336a2e6e656f --output domain.json
neo-cli --format json nft list --owner <address> --contract <contract-hash>
neo-cli --format json nft transfer --from <owner> --to <recipient> --contract <contract-hash> --token-id 0x00ff --dry-run
neo-cli --format json nft transfer --from <owner> --to <recipient> --contract <divisible-contract> --token-id 0x00ff --amount 0.05 --dry-run
```

All NFT commands treat plain IDs as UTF-8. Prefix binary IDs with `0x`.
When migrating `info` or `metadata` scripts, use `0x01` for one byte.
Plain `01` now means two characters. For literal text starting with `0x`,
encode the entire string as hex, e.g. `0x30783031` for the text `0x01`.
`list` prints reusable hex IDs and decimal amounts. The contract filter also
applies to `--detailed` and JSON output.

`metadata` prints the on-chain properties, including nulls. Use `--output PATH`
or `--download` to save JSON. The generated filename includes the contract
and hex ID. Both options refuse to overwrite an existing file. Neither
fetches external URLs.

For a **divisible NFT**, `--amount` is a decimal share from 0 to 1.
At two decimals, `--amount 0.05` transfers 5 base units. Omit `--amount`
for a non-divisible NFT. Excess nonzero decimal places are rejected.

The table shows the formatted amount and base units. In both `list`
and fractional `--dry-run` JSON, `amount` is an integer string in base
units and `amount_display` is the exact decimal string. For example, a
two-decimal balance of `80` units has `amount_display` equal to `0.80`.
Pass `--amount 0.80` to transfer that entire balance.

`mint`, `burn` and `set-properties` depend on the contract's interface.
Add `--dry-run` to simulate without signing or broadcasting. Supply the public sender via
`--from` for transfers, `--owner` for burns or `--account` for the other two
commands. For minting and property updates, `--wallet PATH` can select the
default account. A simulated transfer must return true. Other methods can
return a token ID or no value. An explicit Boolean false stops submission.
For submission, supply a NEP-6 wallet in the same invocation. The CLI
prompts for confirmation after simulation and before unlocking the account.

### NeoFS

`fs` and `neo-fs` share the NeoFS settings in the selected file. The NeoFS
default is independent of the N3 RPC selection. New profiles start with
`mainnet-grpc`. For a private gateway, set an explicit URL before uploading.

```bash
neo-cli --config ./lab.json fs endpoints add --name store --network lab --type rest --url http://127.0.0.1:8080/proxy
neo-cli --config ./lab.json fs endpoints set-default --name store
neo-cli --config ./lab.json neo-fs config get
neo-cli --config ./lab.json fs endpoints test --network lab --type rest
neo-cli --config ./lab.json fs status
```

`neo-fs config set-endpoint --env lab --type rest --url URL` creates or updates
`lab-rest` and makes it the default. For a single command, put `--endpoint URL`
after `fs` or `neo-fs`. A custom URL keeps its host, port, path prefix and
query string. Only built-in gateways have automatic sibling service addresses.

`fs endpoints test --type grpc --endpoint HOST:PORT` checks TCP reachability.
`fs status` and `neo-fs status` require a JSON `/status` response containing
`status`, `network`, `version`, `nodes` and `epoch`.

```bash
# REST gateway with /v1 routes and Base64 object payloads
neo-cli fs --endpoint "$GATEWAY" container list --owner "$N3_ADDRESS"
neo-cli fs --endpoint "$GATEWAY" object put --owner "$N3_ADDRESS" --container "$CID" --file ./data.bin
neo-cli fs --endpoint "$GATEWAY" object get --container "$CID" --id "$OID" --output ./copy.bin

# HTTP gateway with /upload and /get routes, suitable for large files
neo-cli neo-fs --endpoint "$GATEWAY" object put --container "$CID" --file ./data.bin
neo-cli neo-fs --endpoint "$GATEWAY" object get --container "$CID" --object "$OID" --output ./copy.bin
```

`--owner` supplies a public N3 address for gateways that support these
requests. Container creation, container deletion and ACL operations need a
native signing backend. HTTP uploads stream in 64 KiB chunks and print a
SHA-256 digest. Both download commands stage data beside the output file and
replace it after successful transfer and validation.

## Configuration

By default Neo CLI reads `.neo-cli/config.json` in your home directory.
Without a saved configuration it uses TestNet. Use `--config` before the
command to select a different file, including on Windows.

```bash
neo-cli --config ./local.json init --network local
neo-cli --config ./local.json network list
neo-cli --config ./local.json --network testnet network list
```

`local` selects `http://localhost:10332` unless your configuration defines
a different `local` endpoint. The separate `private-net` example uses port
50012. Older files that select `local` without defining it also use port 10332.
An unknown or ambiguous default returns an error. Specify a full network name
or an HTTP(S) URL with `--network` to override the default for one command.

`neo-cli --config ./local.json --format json config` prints the file as JSON
or `null` if it is absent. Profile edits preserve additional JSON fields, check
for concurrent changes and replace the file using a temporary file in the same
directory. A sibling `.lock` file coordinates CLI writers and can remain on
disk after the command exits. If a save reports a conflict, check the latest
profile before retrying.

## Testing

The [integration tests](tests/README.md) use temporary profiles, test wallets and local HTTP servers.

### Running Tests

To run CLI tests:

```bash
cargo test --locked -p neo-cli
```

### Test Structure

- **Unit Tests**: Test individual functions and components
- **Integration Tests**: Test the CLI commands from a user perspective
  - `defi_tests.rs`: Tests for DeFi and well-known contract commands
  - `fs_tests.rs`: Tests for NeoFS storage operations
  - `blockchain_tests.rs`: Tests for blockchain query commands
  - `wallet_tests.rs`: Tests for wallet management commands

### Writing New Tests

When adding new features to the CLI, follow this pattern for testing:

1. Create unit tests for new functions in the source files
2. Add integration tests in the appropriate test module
3. Run the tests to verify functionality
4. Ensure both success cases and error handling are tested

## Development

### Building from Source

```bash
cargo build --release -p neo-cli
```

## License

MIT License

## Credits

Developed by the R3E Network team

---
Copyright © 2020-2025 R3E Network. All rights reserved.
