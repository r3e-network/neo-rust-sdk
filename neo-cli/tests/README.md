# Neo CLI integration tests

Run these commands from the workspace root. Cargo builds the CLI and supplies
its path to the test harness.

```bash
cargo test --locked -p neo-cli --test integration_tests
cargo test --locked -p neo-cli --test integration_tests wallet_tests
cargo test --locked -p neo-cli --test integration_tests network_profiles_are_verified_saved_and_reloaded
```

## Coverage

- Network and initialization tests verify saved profiles, one-time overrides,
  network magic checks and JSON output.
- Contract and token tests inspect outgoing RPC parameters and check both
  successful execution and VM failures.
- NeoFS tests verify gateway selection, binary transfers, HTTP error handling
  and preservation of existing files on download failure.
- Wallet tests create temporary wallets, reload edits and query a watch-only
  address against a local node.
- Generator tests render every template, check manifests and verify that existing project files survive a repeat invocation. Blockchain tests cover command parsing, optional status counters, network mismatches and interrupted exports.

## Running generated Rust clients

After building the CLI and caching the Rust dependencies, run the following from
the workspace root with Python 3.9 or later. The script expects the CLI in the
default `target/debug` directory.

```bash
cargo build --locked -p neo-cli
python neo-cli/tests/check_templates.py
```

The script generates all five packages in a temporary Cargo workspace and
redirects their `neo3` dependency to this checkout. It runs Cargo offline,
tests the bundled configuration and starts a loopback JSON-RPC server. The
clients must report the expected block height, preserve NEP-17 precision and
return an error when the node reports a VM fault. The script does not compile
Python contracts or submit transactions.

## Adding tests

`CliTest::new()` creates an isolated home directory. Keep generated files in
`cli.temp_dir`. `cli.run(&[...])` launches a fresh process, so pass the profile
or wallet path to each invocation. Use `assert_success` and
`assert_output_contains` for successful commands. For errors, check the failure
status and the expected diagnostic.

`LocalServer::rpc` replies to JSON-RPC requests on an ephemeral loopback port.
`LocalServer::new` handles HTTP requests, and `LocalServer::raw` can simulate
partial or truncated responses. Check the captured request path and body when
testing network behavior. These fixtures require no public node or live wallet.
