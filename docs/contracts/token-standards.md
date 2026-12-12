# Neo N3 Token Standards

## Overview

Neo N3 provides standard interfaces for token contracts, similar to Ethereum's ERC standards. These standards ensure that tokens on the Neo blockchain maintain consistent behavior and compatibility with wallets, exchanges, and other applications.

## NEP-17: Fungible Tokens

NEP-17 is the standard for fungible tokens on Neo N3, similar to Ethereum's ERC-20 standard. Fungible tokens are interchangeable with each other, like currencies.

### Standard Interface

| Method | Parameters | Return Type | Description |
| ------ | ---------- | ----------- | ----------- |
| `symbol` | None | String | Returns the token symbol |
| `decimals` | None | Integer | Returns the number of decimal places |
| `totalSupply` | None | Integer | Returns the total token supply |
| `balanceOf` | Hash160 (account) | Integer | Returns the token balance for an account |
| `transfer` | Hash160 (from), Hash160 (to), Integer (amount), Any (data) | Boolean | Transfers tokens between accounts |

### Read native balances

Use `NeoToken` for governance and `GasToken` for fees. Both expose
`FungibleTokenTrait`, which provides exact balances in base units.
`unclaimed_gas_contract` reads the GAS claim for a given height.

```rust,no_run
use neo3::{
    neo_clients::{HttpProvider, RpcClient},
    neo_contract::{ContractError, FungibleTokenTrait, GasToken, NeoToken},
    prelude::H160,
};

async fn native_balances(
    client: &RpcClient<HttpProvider>,
    owner: H160,
    height: u32,
) -> Result<(), ContractError> {
    let neo = NeoToken::new(Some(client));
    let gas = GasToken::new(Some(client));
    let neo_balance = neo.get_balance_of_exact(&owner).await?;
    let gas_balance = gas.get_balance_of_exact(&owner).await?;
    let unclaimed = neo.unclaimed_gas_contract(&owner, height).await?;
    println!("NEO {neo_balance}, GAS base units {gas_balance}, unclaimed {unclaimed}");
    Ok(())
}
```

For a custom token, use [FungibleTokenContract](./README.md#nep-17-fungible-tokens)
and pass the contract hash to its constructor.

### Prepare an exact NEP-17 transfer

`DecimalAmount::raw_vm_integer` checks the N3 integer limit before
building an invocation. A balance can still be displayed when its raw
value is too large for a single VM integer.

```rust,no_run
use neo3::{
    neo_clients::{HttpProvider, RpcClient},
    neo_contract::{FungibleTokenContract, FungibleTokenTrait, TokenTrait},
    neo_protocol::Account,
    prelude::*,
};

async fn prepare_payment(
    client: &RpcClient<HttpProvider>,
    asset: H160,
    sender: &Account,
    recipient: H160,
    amount: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut token = FungibleTokenContract::new(&asset, Some(client));
    let value = DecimalAmount::parse(amount, token.get_decimals().await?)?;
    let units = value.raw_vm_integer().ok_or("Payment exceeds the Neo VM range")?;
    let _builder = token.transfer_from_account_exact(sender, &recipient, units, None).await?;
    Ok(())
}
```

For a NeoNS destination pass a validated `NNSName` to
`transfer_from_account_to_nns_exact`. To configure signers separately,
use `transfer_from_hash160_exact` or `transfer_from_hash160_to_nns_exact`.
All four methods accept integer base units and preserve the optional data.

### Check a single transfer

For a single NEP-17 or NEP-11 call that leaves its result on the stack,
`builder.sign_transfer().await?` checks the invocation used for fee
estimation before signing. It requires a clean halt and exactly one Boolean
`true`. A fault, `false`, an integer or an unexpected number of results
stops the operation before the network fee request. For batches or scripts
that consume the result, use `sign` and check the script's own return format.

`Transfer::simulate` returns the raw invocation so a caller can inspect
a rejection without signing. Call `require_transfer_success()` on that
result. Submission repeats the check during fee estimation because chain
state can change. Use `Neo::wait_for_transfer` after submission to
check the persisted result of one transfer. If you already have the
transaction log, `log.require_transfer_success()?` checks it locally.

```rust,no_run
use neo3::sdk::{Neo, TxHash};
use std::time::Duration;

async fn confirm(neo: &Neo, hash: TxHash) -> Result<(), Box<dyn std::error::Error>> {
    let log = neo.wait_for_application_log(hash, Duration::from_secs(60)).await?;
    log.require_transfer_success()?;
    for event in &log.get_first_execution()?.notifications {
        println!("{}", event.event_name);
    }
    Ok(())
}
```

## NEP-11: Non-Fungible Tokens

The [NEP-11 standard](https://github.com/neo-project/proposals/blob/master/nep-11.mediawiki)
identifies each token by a byte string within its collection. Two different
collections may use the same ID. Keep the contract hash together with the ID.

### Non-divisible tokens

| Method | Parameters | Return type |
| --- | --- | --- |
| `symbol` | None | String |
| `decimals` | None | Integer, zero for non-divisible tokens |
| `totalSupply` | None | Integer |
| `balanceOf` | Hash160 account | Integer |
| `ownerOf` | ByteArray tokenId | Hash160 |
| `tokensOf` | Hash160 account | Iterator of IDs |
| `transfer` | Hash160 to, ByteArray tokenId, Any data | Boolean |
| `tokens` (optional) | None | Iterator of IDs |
| `properties` (optional) | ByteArray tokenId | Map |

### List a collection's tokens for an account

`tokens_of` returns a node iterator. `collect_up_to` reads at most the
requested number of IDs and closes the session. A node that truncates
the results without a session may return `ContractError::IteratorTruncated`.

```rust,no_run
use neo3::{neo_clients::{HttpProvider, RpcClient}, neo_contract::ContractError, prelude::*};

async fn nep11_example(
    client: &RpcClient<HttpProvider>,
    contract: H160,
    account: H160,
) -> Result<(), ContractError> {
    let mut nft = NftContract::new(&contract, Some(client));
    let iter = nft.tokens_of(account).await?;
    for id in iter.collect_up_to(50, 10).await? {
        println!("Token ID bytes {id:?}");
    }
    Ok(())
}
```

For a single ID, [read ownership and metadata](./README.md#nep-11-non-fungible-tokens).
Use `nft.owner_of(id)` for non-divisible tokens and `nft.owners_of(id)`
for the iterator of owners on a divisible collection.

## NEP-11 Divisible Tokens

NEP-11 supports divisible NFTs, which can be partially owned by multiple accounts. These add additional methods to the standard:

| Method | Parameters | Return Type | Description |
| ------ | ---------- | ----------- | ----------- |
| `ownerOf` | ByteArray (tokenId) | Iterator | Returns all owners of a token |
| `balanceOf` | Hash160 (account), ByteArray (tokenId) | Integer | Returns account's balance of a specific token |
| `transfer` | Hash160 (from), Hash160 (to), Integer (amount), ByteArray (tokenId), Any (data) | Boolean | Transfers a portion of a token |

### Transfer a share without narrowing the amount

`balance_of_exact` returns the aggregate balance and `balance_of_divisible_exact`
reads one share by ID. Both preserve the full VM integer. The original
`i64` balance methods return an error if the result is too large.

The transaction builders take **integer base units**. A share of `0.05`
at two decimals is `5` units. Read the contract scale once and parse
decimal input with `DecimalAmount`. The SDK caches the scale on this
contract instance.

```rust,no_run
use neo3::{
    neo_clients::{HttpProvider, RpcClient},
    neo_contract::TokenTrait,
    neo_protocol::Account,
    prelude::*,
};

async fn prepare_share(
    client: &RpcClient<HttpProvider>,
    collection: H160,
    sender: &Account,
    recipient: H160,
    id: Vec<u8>,
    fraction: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut nft = NftContract::new(&collection, Some(client));
    let share = DecimalAmount::parse(fraction, nft.get_decimals().await?)?;
    let units = share.raw_vm_integer().ok_or("Share exceeds the Neo VM range")?;
    let _builder = nft.transfer_divisible_exact(sender, &recipient, units, id, None).await?;
    Ok(())
}
```

The high-level builders check the [NEP-11 recommended range](https://github.com/neo-project/proposals/blob/master/nep-11.mediawiki#divisible-nft-methods)
from zero through one token, including both endpoints. This also applies
to existing `i32` builder methods. The largest positive VM integer is
`2^255 - 1`. The offline `build_divisible_transfer_script_exact` method
checks addresses and the VM range without querying collection precision.

| Recipient | Attach account signer | Leave signers unset |
| --- | --- | --- |
| Script hash | `transfer_divisible_exact` | `transfer_divisible_from_hashes_exact` |
| NeoNS name | `transfer_divisible_from_name_exact` | `transfer_divisible_to_name_exact` |

The account variants set `CalledByEntry`. All four return a builder and
leave signing and submission to the caller. For a simulation, pass the
result of `divisible_transfer_parameters` to `invoke_function` with the
method name `transfer` and the intended signer.

## Events

Both NEP-17 and NEP-11 standards define events that must be emitted by compliant contracts:

### NEP-17 Events

```text
Transfer(Hash160 from, Hash160 to, Integer amount)
```

### NEP-11 Events

```text
Transfer(Hash160 from, Hash160 to, Integer amount, ByteArray tokenId)
```

A mint has a null sender and a burn has a null recipient. The fourth
event field is the token ID. The optional payment data belongs to the
receiver callback.

## Custom Token Implementation

To implement a custom token contract, you'll need to develop a Neo N3 smart contract that complies with the relevant NEP standard. This requires:

1. Implementing all standard methods defined by the NEP
2. Emitting the required events
3. Handling token transfers correctly, including access control
4. Properly managing token balances and supply

## Build transfers

These methods return transaction builders. The sender authorizes the
non-divisible NFT transfer as a signer. The method on the contract
receives the destination, ID and optional data. For a divisible token,
use `transfer_divisible_exact` and specify the amount in base units.

```rust,no_run
use neo3::{
    neo_clients::{HttpProvider, RpcClient},
    neo_contract::{ContractError, FungibleTokenTrait, GasToken},
    neo_protocol::Account,
    prelude::*,
};

async fn prepare_transfers(
    client: &RpcClient<HttpProvider>,
    sender: &Account,
    recipient: H160,
    collection: H160,
    id: Vec<u8>,
) -> Result<(), ContractError> {
    let gas = GasToken::new(Some(client));
    let _gas_tx = gas.transfer_from_account(sender, &recipient, 100_000_000, None).await?;
    let mut nft = NftContract::new(&collection, Some(client));
    let _nft_tx = nft.transfer(sender, recipient, id, None).await?;
    Ok(())
}
```

Neither builder signs or broadcasts a transaction in this example.
