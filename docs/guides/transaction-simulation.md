# Transaction Simulation Guide

`TransactionSimulator` previews a script against a node without signing or
broadcasting a transaction. All fee fields use GAS base units. One GAS
equals 100,000,000 base units.

| Result | How to interpret it |
| --- | --- |
| `success` | The VM reached `HALT` without an exception. Check the returned stack for the contract method's own success value. |
| `system_fee` | The GAS consumed by `invokescript`. |
| `network_fee` | The node's quote for the unsigned transaction with one witness per signer. |
| `total_fee` | The sum of the system and network fees. |
| `state_changes` | Storage changes and call counts from diagnostics, plus transfers and contract events from notifications. |
| `warnings` | Includes unavailable diagnostics, estimated witness sizes, and fee coverage for the first signer. |

If execution fails, `network_fee` and `total_fee` are `None` and the first
warning describes the failure. RPC and response parsing failures return `Err`.

## Example

Use the same signer order and witness scopes you intend to submit. This
example creates a temporary account and connects to a local node. An
unfunded account produces a fee coverage warning.

```rust,no_run
use std::sync::Arc;

use neo3::neo_builder::{AccountSigner, ScriptBuilder, ScriptBuilderExt, Signer};
use neo3::neo_clients::{HttpProvider, RpcClient};
use neo3::neo_protocol::{Account, AccountTrait};
use neo3::sdk::transaction_simulator::TransactionSimulator;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let client = Arc::new(RpcClient::new(HttpProvider::new("http://localhost:10332")?));
    let mut simulator = TransactionSimulator::new(client);

    let account = Account::create().map_err(|_| "account creation failed")?;
    let signer: Signer = AccountSigner::called_by_entry(&account)
        .map_err(|_| "signer creation failed")?
        .into();
    let script = ScriptBuilder::new().push_data(vec![0x01, 0x02, 0x03]).to_bytes();

    let result = simulator.simulate_script(&script, vec![signer]).await?;

    println!("VM state: {:?}", result.vm_state);
    println!("Gas consumed: {}", result.gas_consumed);
    match (result.network_fee, result.total_fee) {
        (Some(network_fee), Some(total_fee)) => {
            println!("Network fee: {network_fee}");
            println!("Total fee: {total_fee}");
        }
        _ => println!("Execution failed: {:?}", result.exception),
    }
    for warning in &result.warnings {
        println!("{:?}: {}", warning.level, warning.message);
    }
    Ok(())
}
```

## Interpreting a quote

- Inspect `warnings` even after a successful execution. The simulator checks
  the GAS balance of the **first signer**. If the balance lookup fails, fee
  coverage remains unknown. A different warning reports insufficient funds.
- If a verification script is unavailable, the quote uses a standard
  single-signature or multi-signature witness size. A custom verification
  script can change the network fee.
- A missing storage trace leaves the storage and call lists empty. Check for
  a diagnostics warning before concluding that the script made no writes.
- Transfers use exact integer amounts in each token's base units. The
  simulator looks up each token symbol at most once per execution. If that
  fails, the transfer identifies the token by its contract hash.
- For a contract call, `estimate_gas` also reports a suggested margin over
  the system fee. The margin is separate from `total_fee`.

## Requesting fresh results

The default cache keeps up to 256 results for 60 seconds each. Repeating the
same script with the same ordered signer payloads and witness bytes can reuse
a quote, including any warnings. A new block or a balance change during this
interval can make the preview stale.

For a fresh preview each time, replace `TransactionSimulator::new(client)`
in the example with the builder below.

```rust
let mut simulator = neo3::sdk::transaction_simulator::TransactionSimulatorBuilder::new()
    .client(client)
    .cache_duration(std::time::Duration::ZERO)
    .build()?;
```
