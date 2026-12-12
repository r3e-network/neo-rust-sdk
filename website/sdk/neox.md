---
sidebar_position: 5
---

# Neo X with Alloy

The SDK uses Alloy for Neo X. `EcosystemClient` provides one interface for a Neo N3 wallet or a Neo X wallet. The wallet type determines the chain and the destination format.

## Read a balance

Pass an HTTP or HTTPS RPC endpoint for the intended network. This read-only example uses a fresh wallet.

```rust,no_run
use neo3::neo_x::{NeoXProvider, NeoXWallet};
use neo3::sdk::unified::EcosystemClient;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let endpoint = std::env::var("NEOX_RPC_URL")?;
    let provider = NeoXProvider::new(&endpoint, None);
    let client = EcosystemClient::new_neox(NeoXWallet::create_random(), provider);
    println!("Balance is {} GAS", client.get_balance().await?);
    Ok(())
}
```

`EcosystemClient::get_balance` returns decimal GAS on both chains. The lower-level `NeoXClient::get_balance` returns the integer balance in wei. `NeoXProvider::get_gas_price_exact` returns the full gas quote as a `u128`.

## Bridge native GAS

Use `bridge_with_max_fee(destination, total_gas, maximum_bridge_fee)` to cap the fee. Both values are decimal GAS on the source chain. The total includes the bridge fee. The source wallet also pays network fees. For withdrawals from Neo X, set `NEOX_BRIDGE_EVM_ADDRESS` to the verified bridge proxy for the network. A source transaction hash does not confirm destination delivery.

[Read the bridge guide](https://docs.rs/neo3/latest/neo3/neo_x/bridge/) for the source-chain confirmation rules and an offline example.

## Execution results

Neo X transfers through `EcosystemClient` require a matching successful receipt. If receipt polling times out after broadcast, check the local hash in `NeoError::Transaction` before submitting again. Protected RPC routing is optional and depends on the endpoint operator.
