# Testing neo3

Run commands from the workspace root. The SDK package is `neo3` and the CLI
package is `neo-cli`. The commands below use the checked-in lockfile.

## Run a focused test

Library unit tests live beside their implementations under [src](../src).
Use a module or test name as a filter. Integration targets are selected by
file name without the `.rs` suffix.

```sh
cargo test --locked -p neo3 --lib -- signing_context::tests
cargo test --locked -p neo3 --test sdk_integration_tests -- offline_multisig_context_matches
cargo test --locked -p neo3 --test script_parser_fuzz
```

To see the full test names, append `-- --list` to a Cargo test command
without a filter. For an exact match, include the module path.

```sh
cargo test --locked -p neo3 --test sdk_integration_tests -- sdk_tests::offline_multisig_context_matches_independent_wire_vector --exact --nocapture
```

## Choose a target

| Target | What it exercises | Feature |
| --- | --- | --- |
| [sdk_integration_tests](sdk_integration_tests.rs) | High-level API, network selection, amounts and offline signing | Default, plus connection tests with `mock` |
| [gas_estimator_integration_tests](gas_estimator_integration_tests.rs) | Gas estimation with a simulated RPC provider | `mock` |
| [hd_wallet_regression_tests](hd_wallet_regression_tests.rs) | HD wallet regression cases | Default |
| [integration_wallet_security](integration_wallet_security.rs) | Wallet encryption and account behavior | Default |
| [ledger_tests](ledger_tests.rs) | HD path encoding without a physical device | `ledger` |
| [script_parser_fuzz](fuzz/script_parser_fuzz.rs) | Script and wire decoding | Default |
| [cryptographic_fuzz](fuzz/cryptographic_fuzz.rs) | Cryptographic operations and hash comparisons | Default |
| [rpc_response_fuzz](fuzz/rpc_response_fuzz.rs) | RPC response parsing | Default |

Cargo registers the three targets under [fuzz](fuzz) explicitly in
[Cargo.toml](../Cargo.toml). Run them with `cargo test --test` like other
integration targets.

## Control network access

The `mock` feature enables mock providers and also compiles the MainNet
and TestNet connection tests in `sdk_integration_tests`. To skip the live
checks that honor `NEORUST_SKIP_NETWORK_TESTS`, set it before running Cargo.

```sh
# Bash
export NEORUST_SKIP_NETWORK_TESTS=1
```

```powershell
# PowerShell
$env:NEORUST_SKIP_NETWORK_TESTS = '1'
```

Those checks skip whenever the variable is present, even if its value is
`0`. Unset it to opt back in. The connection tests prefer `NEO_TESTNET_RPC_URL`
and `NEO_MAINNET_RPC_URL`, falling back to `NEO_TESTNET_URL` and
`NEO_MAINNET_URL`, then the SDK defaults. Other tests can still start
loopback servers. Cargo's `--offline` flag controls dependency access only.

## Run the full checks

```sh
cargo test --locked -p neo3 --lib --tests --no-fail-fast
cargo test --locked -p neo3 --all-features --lib --tests --no-fail-fast
cargo test --locked -p neo3 --all-features --doc
cargo test --locked -p neo-cli --bin neo-cli --tests
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-features --all-targets -- -D warnings
```

The [system contract guide](../docs/contracts/system-contracts.md) is
compiled in every documentation test configuration. Run just its examples
with `cargo test --locked -p neo3 --doc -- system_contracts_guide`.

With the `ws` feature enabled, documentation tests also compile and run
the [root README](../README.md) examples according to their code block
attributes. Run each configuration to completion before
starting another build of the same targets on Windows. A running test
executable can prevent the linker from replacing it.

## Check the offline signing vector

[neo_multisig_context.json](fixtures/neo_multisig_context.json) was built
independently of the SDK with Python's `struct`, `hashlib` and `cryptography`.
It uses sample network magic 42, nonce `0x12345678`, system and network fees
123 and 456, expiry 100, a single CalledByEntry signer and a one-byte
`RET` script. The standard 2-of-3 script lists the P-256 points `2G`, `G`,
`3G` in that order. The first and third slots sign. The Neo JSON parameters
store those signatures in reverse order.

The integration test verifies the received signatures, checks the JSON
round trip and compares the digest of the assembled 297-byte transaction
against an independent expected value. Keep the expected digest independent
of the SDK encoder when changing this fixture.

## Reproduce wallet and script checks

```sh
cargo test --locked -p neo3 --test hd_wallet_regression_tests
cargo test --locked -p neo3 --lib -- hd_wallet::tests
cargo test --locked -p neo3 --test script_parser_fuzz
```

The wallet regression tests use a public test mnemonic and fixed addresses
from the earlier implementation. The library tests compare batches with
individual derivations and check how older exports with raw child numbers
are restored. Keep real wallet material out of fixtures.

The script tests feed arbitrary bytes into `ScriptReader::instructions`.
A valid instruction must consume its complete operand. A parse error must
identify the next byte offset and terminate the stream. The fixed cases
cover truncated operands and all three `PUSHDATA` length widths.

## Benchmarks

Run a named target in [benches](../benches), for example
`cargo bench --locked -p neo3 --bench script_builder_benchmarks`.
The other targets are `crypto_benchmarks`, `gas_estimator_benchmarks`,
`production_benchmarks` and `wallet_benchmarks`.

To compare 32 individual HD derivations with one 32-address batch, run
`cargo bench --locked -p neo3 --bench wallet_benchmarks -- wallet/hd`.
Both cases start from the same public test mnemonic with a cold account
cache. Criterion excludes wallet initialization from the timed operation.
Compare the results on the same machine and build profile.

Use `cargo metadata --locked --no-deps --format-version 1` to inspect
the registered targets after adding a new test or benchmark.
