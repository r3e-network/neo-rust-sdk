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

## Submit a transfer

Pass a funded client, a recipient and a decimal GAS amount. A value of `"1.5"` means 1.5 GAS. Neo X accepts 18 decimals and N3 accepts 8.

```rust,no_run
use neo3::sdk::unified::EcosystemClient;

async fn pay(
    client: &EcosystemClient<'_>,
    recipient: &str,
    gas_amount: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let hash = client.transfer(recipient, gas_amount).await?;
    println!("Source transaction {hash:#x}");
    Ok(())
}
```

On Neo X, the unified client checks the signed hash, the node's broadcast response and the mined receipt. It requires an explicit successful execution status and waits up to 120 seconds for a receipt after broadcast. The N3 path returns after broadcast. Use `Neo::wait_for_tx` to confirm execution on N3.

For low-level EVM requests, `NeoXClient::send_transaction_request_checked` accepts a receipt timeout. The raw `send_transaction_request` and `send_transaction` methods also return mined receipts for failed executions so applications can inspect them. A timeout does not undo a broadcast. When `NeoError::Transaction` contains a hash, check it before retrying.

## Endpoint selection

`NeoXProvider::new_anti_mev` and `EcosystemClient::new_neox_anti_mev` route traffic to a third-party endpoint. Any mitigation depends on the endpoint operator. To inspect the underlying Alloy provider use `NeoXProvider::evm_provider`. Deserializing a provider restores the HTTP transport from its URL. A borrowed N3 client is local to the process.

## Bridge native GAS

Use `bridge_with_max_fee(destination, total_gas, maximum_bridge_fee)` to cap the fee. Both values are decimal GAS on the source chain. The total includes the bridge fee. The source wallet also pays network fees. For withdrawals from Neo X, set `NEOX_BRIDGE_EVM_ADDRESS` to the verified bridge proxy for the network. A source transaction hash does not confirm destination delivery.

The [bridge guide](https://docs.rs/neo3/latest/neo3/neo_x/bridge/) includes an offline deposit and explains how to check the source transaction. Run `cargo run --locked -p neo_x_examples --example neo_x_bridge` from the workspace root to inspect an unsigned script.
