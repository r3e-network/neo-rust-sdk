# Neo X examples

Run these commands from the SDK workspace root with the Rust toolchain specified by the workspace. The bridge example never signs or broadcasts a transaction.

## Inspect a deposit offline

```sh
cargo run --locked -p neo_x_examples --example neo_x_bridge
```

The example builds an unsigned N3 `depositNative` script with test addresses and prints its size and signer count. Its example amount and fee cap are fixed test inputs.

## Read the N3 deposit fee

Pass an N3 HTTP or HTTPS endpoint to select the published MainNet or TestNet deployment by network magic. The example reads the contract manifest and `nativeDepositFee` before running the offline demonstration.

```sh
cargo run --locked -p neo_x_examples --example neo_x_bridge -- https://testnet1.neo.coz.io:443
```

## Read Neo X withdrawal limits

Verify the TokenBridge proxy against the [deployment list](https://github.com/bane-labs/bridge-evm-contracts#deployments-on-neo-x-mainnet-and-testnet) for your network and set `NEOX_BRIDGE_EVM_ADDRESS` to its address. Pass the corresponding Neo X endpoint after `--neox`.

```sh
cargo run --locked -p neo_x_examples --example neo_x_bridge -- --neox "$NEOX_RPC_URL"
```

This mode reads `nativeBridge()` and displays the withdrawal fee and net bounds in GAS. The payable withdrawal amount includes the bridge fee. See the [native bridge guide](../../docs/neo-x/bridge.md) for precision, fee limits and confirmation semantics.

## Other examples

- `unified_ecosystem` queries the decimal GAS balance of a newly created wallet over RPC.
- `neo_x_evm` introduces EVM transaction concepts.

Build all three examples with `cargo check --locked -p neo_x_examples --examples`.
