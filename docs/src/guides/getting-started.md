# Getting Started with NeoRust SDK

Follow the [installation guide](installation.md) to configure the SDK and Tokio. For an offline smoke test, run the decimal conversion example there.

## Read the latest TestNet block height

This example needs a reachable TestNet RPC endpoint. The genesis block has index zero. Use `get_block_count()` to retrieve the total including genesis.

```rust
use neo3::sdk::Neo;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let neo = Neo::testnet().await?;
    let height = neo.get_block_height().await?;
    println!("Latest block index: {height}");
    Ok(())
}
```

## Next Steps

- Learn about [Wallet Management](../tutorials/wallet-management.md)
- Explore [Smart Contract Interaction](../tutorials/smart-contracts.md)
- See [Examples](../examples/README.md) for more code samples

<!-- toc -->
