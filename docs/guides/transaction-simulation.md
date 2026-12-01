# Transaction Simulation Guide

`neo3::sdk::transaction_simulator::TransactionSimulator` runs a script through
the node and reports what the real transaction would cost and change. Every
number comes from the node:

| Figure | Source |
| --- | --- |
| VM state, exception, notifications, storage trace | one `invokescript` call with diagnostics |
| System fee | exactly the gas the script consumed |
| Network fee | the node's `calculatenetworkfee` for the unsigned transaction |
| Balance changes | the NEP-17 `Transfer` notifications of the execution |
| Fee coverage | the GAS `balanceOf` of every signer |

A script that faults cannot be sent, so its network fee and total fee are
`None` and the first warning is the failure.

## Example

A simulation needs at least one signer: the witness scopes decide what the
script may do and what the fee is.

```rust,no_run
use std::sync::Arc;

use neo3::neo_builder::{AccountSigner, ScriptBuilder, Signer};
use neo3::neo_clients::{HttpProvider, RpcClient};
use neo3::neo_protocol::{Account, AccountTrait};
use neo3::sdk::transaction_simulator::TransactionSimulator;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let client = Arc::new(RpcClient::new(HttpProvider::new("https://testnet1.neo.org:443")?));
    let mut simulator = TransactionSimulator::new(client);

    let account = Account::create()?;
    let signer: Signer = AccountSigner::called_by_entry(&account)?.into();
    let script = ScriptBuilder::new().push_data(vec![0x01, 0x02, 0x03]).to_bytes();

    let result = simulator.simulate_script(&script, vec![signer]).await?;

    println!("VM state: {:?}", result.vm_state);
    println!("Gas consumed: {}", result.gas_consumed);
    match (result.network_fee, result.total_fee) {
        (Some(network_fee), Some(total_fee)) => {
            println!("Network fee: {network_fee}");
            println!("Total fee: {total_fee}");
        }
        _ => println!("The script faulted: {:?}", result.exception),
    }
    for warning in &result.warnings {
        println!("{:?}: {}", warning.level, warning.message);
    }
    Ok(())
}
```

To price a contract call instead of a raw script, use `estimate_gas`: it
builds the call script, simulates it and returns the exact fees together with
a safety margin over the system fee. The margin is a policy for callers who
want headroom in the fee they attach; the fees themselves are the node's.

## Reading the result

- **Warnings are part of the result.** When a fact could not be measured (the
  node returned no diagnostics, a balance lookup failed, a signer holds no
  verification script locally), the result says so in a warning. Nothing is
  filled in with a default.
- **Fees are quoted before signing.** The network fee is the node's price for
  the unsigned transaction with one witness per signer. It is what the signed
  transaction pays unless a signer is verified by a script other than a
  standard single-signature or multi-sig one; the result names such signers in
  an `Info` warning.
- **Results are cached per script and signer set** for the configured lifetime,
  so a repeated simulation costs no RPC calls.

## Recommendations

- Simulate before every user-facing transaction, and refuse to send when
  `success` is `false`.
- Configure the cache lifetime and the safety margin with
  `TransactionSimulatorBuilder`; a shorter lifetime trades RPC calls for
  freshness.
