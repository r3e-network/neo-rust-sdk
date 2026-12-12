# Native GAS bridge

`EcosystemClient` submits GAS transfers through the version 3 bridge. The active wallet determines the direction. Verify the source network and the recipient on the receiving chain before signing.

| Source | Destination | Amount precision | Source result |
| --- | --- | --- | --- |
| Neo N3 | Nonzero 20-byte EVM address in hex | 8 decimal places | Broadcast accepted |
| Neo X | Nonzero N3 address in Base58Check | 18 decimal places, with at most 8 after deducting the bridge fee | Successful EVM receipt |

## Set a spending limit

`bridge_with_max_fee` takes decimal GAS strings. The first amount is the total bridge budget, including the bridge fee. The second is the largest bridge fee you accept within that budget. The source wallet also pays network fees.

For example, a budget of 5 GAS and a quoted bridge fee of 0.1 GAS leave 4.9 GAS for the recipient. These numbers illustrate the calculation. The client queries the contract before submitting. If the fee exceeds your limit or the remaining amount is zero, it stops before signing.

```rust,no_run
use neo3::sdk::unified::EcosystemClient;
use neo3::neo_types::TxHash;

async fn submit(
    client: &EcosystemClient<'_>,
    destination: &str,
    total_gas: &str,
    maximum_bridge_fee: &str,
) -> Result<TxHash, Box<dyn std::error::Error>> {
    let hash = client.bridge_with_max_fee(destination, total_gas, maximum_bridge_fee).await?;
    println!("Source transaction {hash:#x}");
    Ok(hash)
}
```

`bridge_to_other_chain` uses the current quote without a user-supplied fee limit and returns a descriptive string. Both paths pass the quoted fee to the contract as the maximum. If the on-chain fee changes before execution, check the actual amount and fee in the source transaction.

## From Neo N3

The unified client selects the [published N3 deployment](https://github.com/bane-labs/bridge-neo-contracts#mainnet) using the endpoint's network magic. An unknown network requires a custom contract binding. For low-level calls, `NeoXBridgeContract::new` selects MainNet and `for_network` selects MainNet or TestNet. Use `with_script_hash` for a custom deployment.

The low-level `deposit_native` method takes the **net amount** and a **separate fee cap** in N3 base units. You can build the [depositNative](https://github.com/bane-labs/bridge-neo-contracts/blob/3.0.0/src/main/java/network/bane/bridge/BridgeContract.java) script offline.

```rust
use neo3::{
    neo_clients::HttpProvider,
    neo_protocol::Account,
    neo_types::ScriptHash,
    neo_x::NeoXBridgeContract,
};

# async fn prepare() -> Result<(), Box<dyn std::error::Error>> {
let bridge = NeoXBridgeContract::<HttpProvider>::new(None)?;
let sender = Account::from(ScriptHash::repeat_byte(0x11));
let recipient = ScriptHash::repeat_byte(0x22);
let builder = bridge.deposit_native(recipient, 100_000_000, 1_000_000, &sender).await?;
assert_eq!(builder.signers().len(), 1);
assert!(builder.script().is_some());
# Ok(())
# }
# tokio::runtime::Runtime::new().unwrap().block_on(prepare()).unwrap();
```

Run `cargo run --locked -p neo_x_examples --example neo_x_bridge` for an unsigned example. Append `-- <N3_RPC_URL>` to also read the contract name and current deposit fee.

## From Neo X

Set `NEOX_BRIDGE_EVM_ADDRESS` to the verified TokenBridge proxy for the source network. Consult the [published Neo X deployments](https://github.com/bane-labs/bridge-evm-contracts#deployments-on-neo-x-mainnet-and-testnet). The SDK requires an explicit nonzero address.

The client reads `nativeBridge()`, checks the pause flag, amount bounds and decimal scaling, then encodes [withdrawNative(address,uint256)](https://github.com/bane-labs/bridge-evm-contracts/blob/3.0.0/contracts/bridge/BridgeImpl.sol). The payable value includes the bridge fee. Amounts that would require rounding on N3 are rejected.

## Check delivery

Record the source hash and check the destination separately. A successful source operation does not guarantee that the destination transfer has completed. A Neo X receipt timeout leaves the result unknown. Look up the hash in `NeoError::Transaction` before deciding whether to submit another transaction.
