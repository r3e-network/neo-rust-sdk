# Property tests in the Neo Rust SDK

The SDK registers three integration test targets in [Cargo.toml](Cargo.toml). Each target combines randomized checks with fixed regression cases.

| Cargo target | Coverage |
| --- | --- |
| [script_parser_fuzz](tests/fuzz/script_parser_fuzz.rs) | Script lengths, opcodes and stack items |
| [cryptographic_fuzz](tests/fuzz/cryptographic_fuzz.rs) | Hashes, keys and signatures |
| [rpc_response_fuzz](tests/fuzz/rpc_response_fuzz.rs) | Invocation results, VM state, block primitives and Unicode |

## Run the tests

From the repository root, run all three targets together.

```sh
cargo test --locked -p neo3 --test script_parser_fuzz --test cryptographic_fuzz --test rpc_response_fuzz
```

To run one target, specify its name. To select a single test, append a name filter.

```sh
cargo test --locked -p neo3 --test rpc_response_fuzz
cargo test --locked -p neo3 --test rpc_response_fuzz test_special_characters_unicode_real_types
```

The regular SDK suite also runs these targets with `cargo test --locked -p neo3 --lib --tests`. Cargo supplies `proptest` as a development dependency. No feature flag or separate test runner is required.

## Adjust the case count

The tests inherit Proptest's configuration. Set `PROPTEST_CASES` for a local run to override the number of randomized cases per property. Fixed regression cases run independently.

In Bash, scope the variable to the test command.

```bash
PROPTEST_CASES=100 cargo test --locked -p neo3 --test rpc_response_fuzz
```

In PowerShell, restore the previous value after the test.

```powershell
$previousCases = $env:PROPTEST_CASES
try {
    $env:PROPTEST_CASES = '100'
    cargo test --locked -p neo3 --test rpc_response_fuzz
} finally {
    $env:PROPTEST_CASES = $previousCases
}
```

## CI and regression cases

The [GitHub Actions workflow](.github/workflows/fuzz-test.yml) runs the three targets in release mode. It also checks the library with all features. The workflow runs daily at 02:00 UTC, on pull requests targeting `main` or `master`, on selected changes pushed to those branches, and on manual dispatch.

For a failing property, keep the test name and the minimized input from the test output. Add a fixed regression case alongside the property, check that it reproduces the failure, then verify the fix with both the selected test and the full suite. To match the CI build profile for these targets, add `--release` to the Cargo command.
