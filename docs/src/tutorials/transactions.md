# Transactions

A Neo N3 transaction contains a VM script, signers, fees, a nonce and a
`valid_until_block` height. Each witness authorizes a signer. Changing the
unsigned fields changes the transaction ID and requires fresh signatures.

## Creating a Basic Transaction

Use `Neo::testnet().await?` for a TestNet client. Start with a reviewed
script and an account you control. The builder fills in the validity window
from the connected node and estimates fees. This example stops before signing.

```rust,no_run
use neo3::neo_builder::{AccountSigner, TransactionBuilder};
use neo3::neo_protocol::Account;
use neo3::sdk::Neo;

async fn preview(neo: &Neo, account: &Account, script: Vec<u8>)
    -> Result<(), Box<dyn std::error::Error>>
{
    let signer = AccountSigner::called_by_entry(account)?;
    let tx = TransactionBuilder::with_client(neo.client())
        .extend_script(script)
        .set_signers(vec![signer.into()])?
        .get_unsigned_tx().await?;

    println!("Valid until block {}", tx.valid_until_block);
    println!("System fee {} and network fee {} in GAS base units", tx.sys_fee, tx.net_fee);
    Ok(())
}
```

### Choose a validity window

`client.get_valid_until_block(100).await?` returns the absolute height up to
100 blocks ahead, capped by the endpoint's limit. Use
`client.get_max_valid_until_block().await?` for the longest permitted window.
Both reuse the client's cached `getversion` response and read a fresh block
count. The current height is the count minus one.

For offline review, supply the network's maximum increment. The range
contains the **current heights** at which the transaction can be submitted.
In this example, a tip of 110 still allows inclusion in block 111.

```rust
use neo3::{neo_builder::{Transaction, TransactionAttribute}, neo_clients::HttpProvider};

let mut tx = Transaction::<HttpProvider>::new();
tx.valid_until_block = 111;
tx.attributes.push(TransactionAttribute::not_valid_before(102));
assert_eq!(tx.validity_window(12)?, 102..111);
# Ok::<(), Box<dyn std::error::Error>>(())
```

`tx.send_tx()` returns `TransactionError::OutsideValidityWindow` if the
current height falls outside the allowed range. The maximum increment is
checked when the client knows the node version. On an unpinned client
using custom scripts, call `client.get_node_version().await?` first to load it.
A rejected retry says nothing about inclusion of a previous attempt.
Tracking reports `TransactionExpired` after checking all eligible blocks.

### Authorize a high-priority transaction

Fetch the current majority multisig script with
`client.get_committee_verification_script().await?` and include its account
among the signers. One member's own account or a different signing threshold
does not authorize `HighPriority`. The builder uses the committee script to
price its witness even if the signer only supplies the account hash.
Collect the required signatures before sending. Typed submission queries
`getcommittee` again because membership can change after signing.

### Check local signing readiness

`builder.validate()?` checks the transaction structure locally.
`builder.validate_for_signing()?` also checks the signing accounts and
the number of distinct multisig participants who supplied signatures.
Both methods borrow the builder and make no RPC requests. `sign` and
`sign_transfer` run the signing checks automatically. A watch-only
account can still request a fee quote with `get_unsigned_tx`.

For a balance check, set
`builder.throw_if_sender_cannot_cover_fees(TransactionError::InsufficientFunds)?`
before building. This checks the first signer's GAS balance against the
combined system and network fees. A failed or ambiguous balance lookup
returns its own error. A successful fee check says nothing about the
amount of tokens available for transfer.

## Transferring NEO or GAS

Pass amounts in base units to `Neo::transfer`. One NEO is `1` unit.
One GAS is `100_000_000` units. Use the token contract's decimals for
other NEP-17 assets. Check the network, recipient and amount before signing.
The wallet needs an unlocked default account with enough GAS to pay fees.

```rust,no_run
use neo3::neo_wallets::wallet::Wallet;
use neo3::sdk::{Neo, Token, TxHash};
use std::time::Duration;

async fn send_one_neo(neo: &Neo, wallet: &Wallet, recipient: &str)
    -> Result<TxHash, Box<dyn std::error::Error>>
{
    let hash = neo.transfer(wallet, recipient, 1, Token::NEO).await?;
    println!("Submitted {hash:#x}");
    neo.wait_for_nep17_transfer(hash, Duration::from_secs(60)).await?;
    Ok(hash)
}
```

To send one GAS instead, use `100_000_000, Token::GAS` for the last two
arguments. Save the hash before waiting. A [NEP-17 transfer](https://github.com/neo-project/proposals/blob/master/nep-17.mediawiki)
can return `false` even when the VM halts normally. The transfer waiter
expects exactly one execution and one Boolean `true`. Only use it with a
known single transfer script. For batches, inspect each result separately.

## Collecting witnesses from separate accounts

For a transaction with two single-signature accounts, price the script
once. The first signer pays the fees. Each wallet signs only its own
position and keeps its stored account unchanged. Both signers should
review the transaction and network before signing. This example returns
the signed transaction without broadcasting it.

```rust,no_run
use neo3::neo_builder::{AccountSigner, Transaction, TransactionBuilder};
use neo3::neo_clients::HttpProvider;
use neo3::neo_protocol::Account;
use neo3::neo_wallets::wallet::Wallet;
use neo3::sdk::Neo;

async fn sign_pair<'a>(
    neo: &'a Neo,
    script: Vec<u8>,
    payer: (&Wallet, &Account, &str),
    sender: (&Wallet, &Account, &str),
) -> Result<Transaction<'a, HttpProvider>, Box<dyn std::error::Error>> {
    let (payer_wallet, payer_account, payer_password) = payer;
    let (sender_wallet, sender_account, sender_password) = sender;
    let builder = TransactionBuilder::with_client(neo.client())
        .set_script(Some(script))
        .set_signers(vec![
            AccountSigner::none(payer_account)?.into(),
            AccountSigner::called_by_entry(sender_account)?.into(),
        ])?;
    let mut tx = payer_wallet.sign_transaction(
        builder, &payer_account.get_address(), payer_password
    ).await?;
    sender_wallet.add_transaction_witness(
        &mut tx, &sender_account.get_script_hash(), sender_password
    ).await?;
    Ok(tx)
}
```

`Wallet::get_witness` can also return a standalone witness for the default
account if it appears among the signers. Append separately collected
witnesses in signer order. Keep the original fees, nonce and expiry.

For an external single signer, pass the returned public key and signature
to `tx.add_single_sig_witness(network_magic, &key, &signature)?`. Both
single-signature and multisignature helpers verify earlier standard
witnesses first. When a fee, signer, script or nonce changes, collect
fresh signatures for the revised payload.

## Check a signed transaction offline

Use the network magic that the intended node should report. An application
that accepts only standard signatures can require every entry to pass.

```rust
use neo3::neo_builder::{Transaction, TransactionError};
use neo3::neo_clients::HttpProvider;

fn all_signatures_verified(raw: &[u8], magic: u32) -> Result<bool, TransactionError> {
    let tx = Transaction::<HttpProvider>::from_bytes(raw)?;
    let checks = tx.verify_witnesses(magic)?;
    Ok(checks.iter().all(|check| check.signatures_verified()))
}
```

Invalid standard signatures return an error. A deployed contract or custom
script yields `false` in this example because the node must execute it.
Check block height, fees and the application outcome separately.

## Multi-signature Transactions

For a 2-of-3 account, prepare the unsigned transaction once with the
multisig account as signer. Have two distinct participants independently
review the same transaction and network magic. Each signs the bytes from
`tx.get_hash_data_for_network(network_magic)?`. Collect their public keys
and signatures without moving their private keys.

```rust,no_run
use neo3::neo_builder::{Transaction, VerificationScript};
use neo3::neo_clients::HttpProvider;
use neo3::neo_crypto::{Secp256r1PublicKey, Secp256r1Signature};

fn attach_witness(
    tx: &mut Transaction<'_, HttpProvider>,
    network_magic: u32,
    script: &VerificationScript,
    signatures: &[(Secp256r1PublicKey, Secp256r1Signature)],
) -> Result<(), Box<dyn std::error::Error>> {
    tx.add_multi_sig_witness(network_magic, script, signatures)?;
    Ok(())
}
```

The script must match the next signer. The SDK checks the signatures
against the transaction and network, then orders them for the witness.
After attaching all witnesses, submit with `tx.send_tx().await?` on the
connected transaction. Check that the validity window is still open.

## Transaction Fees

The system fee covers VM execution. The network fee accounts for the
transaction size and witness verification. Both use GAS base units.
Review `sys_fee` and `net_fee` in the preview before signing. A faulted
transaction can still incur fees.

## Checking Transaction Status

If a connection drops during broadcast, keep the local ID from
`Transaction::submitted_hash()` or the `tx_hash` field on `NeoError::Transaction`.
Check it on the same network before creating another transaction. You can
resume after restarting the application with just the ID.

```rust,no_run
use neo3::sdk::{Neo, TxHash};
use std::time::Duration;

async fn locate(neo: &Neo, id: &str) -> Result<u32, Box<dyn std::error::Error>> {
    let hash = id.parse::<TxHash>()?;
    Ok(neo.wait_for_inclusion(hash, Duration::from_secs(60)).await?)
}
```

This checks `gettransactionheight` and verifies that the block contains
the hash. It works without ApplicationLogs. A timeout means that inclusion
is still unknown. An included transaction can still fail during execution.

If you still have the submitted `Transaction`, use
`tx.track_tx_with_timeout(15, Duration::from_secs(90)).await?` to scan at
most 15 new blocks, including the last valid block. `NotIncluded` means
the requested range ended before expiry. `TransactionExpired` means the last
valid block has passed. Changing the unsigned payload invalidates tracking
on that object until you submit the new transaction.

Use `neo.wait_for_tx(hash, timeout)` when you only need a clean VM halt.
Use `wait_for_confirmation` with a hash string. For stack values,
notifications or a fault reason, request the application log directly.

```rust,no_run
use neo3::sdk::{Neo, TxHash};
use std::time::Duration;

async fn inspect(neo: &Neo, hash: TxHash) -> Result<(), Box<dyn std::error::Error>> {
    let log = neo.wait_for_application_log(hash, Duration::from_secs(60)).await?;
    if let Some(failed) = log.first_failed_execution() {
        eprintln!("VM failure {:?} {:?}", failed.vm_state, failed.exception_message);
        return Err("Transaction execution failed".into());
    }
    for execution in &log.executions {
        println!("GAS consumed {}", execution.gas_consumed);
        println!("Return values {:?}", execution.stack);
        for event in &execution.notifications {
            println!("{} emitted {}", event.contract, event.event_name);
        }
    }
    Ok(())
}
```

## Best Practices

- Use a node that supports `getapplicationlog`. A timeout leaves the outcome
  unknown. Look up the same hash again before considering a new submission.
- Check contract return values as well as VM state. For payments from other
  parties, verify the emitting contract, recipient, sender and amount.
- Use `successful_only()` on account and contract event queries to exclude
  notifications from faulted transactions before pagination.
