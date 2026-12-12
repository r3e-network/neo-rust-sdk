# NEP-17 Tokens

The [NEP-17 standard](https://github.com/neo-project/proposals/blob/master/nep-17.mediawiki)
defines the methods and transfer event for fungible tokens on Neo N3.
Identify a token by its contract hash on the selected network. Symbols are
display labels and can be shared by unrelated contracts.

## Creating a NEP-17 Token Instance

Use `FungibleTokenContract::new(&hash, Some(neo.client()))` for a known
contract. The client must outlive the wrapper. `Token::NEO.contract_hash()`
and `Token::GAS.contract_hash()` provide both native hashes.

## Getting Token Information

`TokenTrait` supplies `get_symbol`, `get_decimals` and `get_total_supply_exact`.
The first two cache successful lookups on the wrapper. Supply is read from
the node each time. Read the decimals before formatting the raw integer.

## Checking Token Balance

```rust,no_run
use neo3::neo_contract::{FungibleTokenContract, FungibleTokenTrait, TokenTrait};
use neo3::neo_types::ScriptHash;
use neo3::sdk::{DecimalAmount, Neo};

async fn inspect(neo: &Neo, hash: ScriptHash, owner: ScriptHash)
    -> Result<(), Box<dyn std::error::Error>>
{
    let mut token = FungibleTokenContract::new(&hash, Some(neo.client()));
    let symbol = token.get_symbol().await?;
    let decimals = token.get_decimals().await?;
    let supply = token.get_total_supply_exact().await?;
    let balance = token.get_balance_of_exact(&owner).await?;
    println!("Supply {} {symbol}", DecimalAmount::try_from_raw(supply.to_string(), decimals)?);
    println!("Balance {} {symbol}", DecimalAmount::try_from_raw(balance.to_string(), decimals)?);
    Ok(())
}
```

The exact methods preserve VM integers wider than `u64`. To list tokens
held at an address, use `neo.get_balance_report(address).await?` and check
its metadata issues before displaying amounts.

## Transferring Tokens

`Neo::transfer` takes base units. Convert decimal user input without rounding.
This example requires an unlocked default account. It rejects amounts too
large for the high-level transfer method before submitting anything.

```rust,no_run
use neo3::neo_contract::{FungibleTokenContract, TokenTrait};
use neo3::neo_types::ScriptHash;
use neo3::neo_wallets::wallet::Wallet;
use neo3::sdk::{DecimalAmount, Neo, Token};
use std::time::Duration;

async fn send(
    neo: &Neo, wallet: &Wallet, hash: ScriptHash, recipient: &str, amount: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut token = FungibleTokenContract::new(&hash, Some(neo.client()));
    let decimals = token.get_decimals().await?;
    let units = DecimalAmount::parse(amount, decimals)?.raw_u64()
        .ok_or("Amount exceeds u64 base units")?;
    let tx = neo.transfer(wallet, recipient, units, Token::Custom(hash)).await?;
    println!("Submitted {tx:#x}");
    neo.wait_for_nep17_transfer(tx, Duration::from_secs(60)).await?;
    Ok(())
}
```

Keep the hash if confirmation times out. The [transaction tutorial](transactions.md)
covers checking an existing transaction, fees and multisig signing.
For larger amounts, `FungibleTokenTrait::build_transfer_script_exact`
accepts a nonnegative integer that fits the signed 256-bit VM range.

## Working with NEO and GAS Tokens

[Native NEO and GAS](https://docs.neo.org/docs/n3/foundation/Native%20tokens.html)
have different scales. One NEO is one base unit. One GAS is 100,000,000
base units. The following checks run offline.

```rust
use neo3::sdk::DecimalAmount;

assert_eq!(DecimalAmount::parse("1", 0)?.raw_u64(), Some(1));
assert!(DecimalAmount::parse("0.1", 0).is_err());
assert_eq!(DecimalAmount::parse("1", 8)?.raw_u64(), Some(100_000_000));
assert_eq!(DecimalAmount::parse("0.00000001", 8)?.raw_u64(), Some(1));
# Ok::<(), Box<dyn std::error::Error>>(())
```

## Monitoring Token Transfers

Query a bounded range of blocks. The cursor applies `successful_only()`
before pagination. Each event retains its transaction hash and VM state
payload. Inspect the sender, recipient and amount before crediting a payment.

```rust,no_run
use neo3::neo_contract::ContractEventQuery;
use neo3::neo_types::ScriptHash;
use neo3::sdk::Neo;

async fn transfers(neo: &Neo, hash: ScriptHash, start: u32, end: u32)
    -> Result<(), Box<dyn std::error::Error>>
{
    let mut cursor = ContractEventQuery::new(hash)
        .event_name("Transfer")
        .successful_only()
        .block_range(start, end)
        .page_size(50)
        .cursor(neo.client())?;
    loop {
        let page = cursor.next_page().await?;
        if page.is_empty() {
            break;
        }
        for event in page {
            println!("{:#x} {:?}", event.tx_hash, event.state);
        }
    }
    Ok(())
}
```

## Working with Famous Neo N3 Contracts

These operations are specific to each deployment. Check the deployed
contract hash and ABI for your network. The examples build scripts without
signing or broadcasting them.

### Flamingo Finance

```rust,no_run
use neo3::neo_contract::FlamingoContract;
use neo3::neo_protocol::Account;
use neo3::neo_types::ScriptHash;
use neo3::sdk::{Neo, Token};

async fn prepare_liquidity(neo: &Neo, router: ScriptHash, account: &Account)
    -> Result<(), Box<dyn std::error::Error>>
{
    let contract = FlamingoContract::with_script_hash(router, Some(neo.client()));
    let neo_hash = Token::NEO.contract_hash();
    let gas_hash = Token::GAS.contract_hash();
    let _builder = contract.add_liquidity(&neo_hash, &gas_hash, 1, 100_000_000, account).await?;
    Ok(())
}
```

### NeoburgerNeo

Wrapping uses native NEO units. Unwrapping uses the wrapped token's own
base units. Query its decimals separately.

```rust,no_run
use neo3::neo_contract::{NeoburgerContract, TokenTrait};
use neo3::neo_protocol::Account;
use neo3::neo_types::ScriptHash;
use neo3::sdk::{DecimalAmount, Neo};

async fn prepare_wrapping(neo: &Neo, hash: ScriptHash, account: &Account)
    -> Result<(), Box<dyn std::error::Error>>
{
    let mut contract = NeoburgerContract::with_script_hash(hash, Some(neo.client()));
    let decimals = contract.get_decimals().await?;
    let units = DecimalAmount::parse("1", decimals)?.raw_i64()
        .ok_or("Wrapped amount exceeds i64 base units")?;
    let _wrap = contract.wrap(1, account).await?;
    let _unwrap = contract.unwrap(units, account).await?;
    Ok(())
}
```

## Best Practices

- Verify the network, contract and recipient before authorizing a transfer.
- Use integer base units throughout calculations and decimal strings at the UI boundary.
- Check both VM state and the Boolean transfer result. A clean halt can still return `false`.
