# Neo N3 System Contracts

The Rust examples below take a configured RPC client so they can run against
your chosen network. Reads return decoded values. Methods that prepare state
changes return unsigned transaction builders. See the [transaction tutorial](../src/tutorials/transactions.md)
for signing and submission.

## NeoToken Contract

NEO balances and vote counts are whole numbers. The native account record
also carries the height of the last balance change, an optional voting key,
and a cumulative reward value. Use `get_account_state_exact` for that
record. A VM null means the account has no NEO state.

```rust,no_run
use neo3::{
    neo_clients::{HttpProvider, RpcClient},
    neo_contract::{ContractError, NeoToken, TokenTrait},
    prelude::H160,
};

async fn inspect_neo(client: &RpcClient<HttpProvider>, owner: H160, end: u32)
    -> Result<(), ContractError>
{
    let mut neo = NeoToken::new(Some(client));
    let symbol = neo.get_symbol().await?;
    let decimals = neo.get_decimals().await?;
    let supply = neo.get_total_supply_exact().await?;
    println!("{symbol} has {decimals} decimals and a supply of {supply}");

    if let Some(state) = neo.get_account_state_exact(&owner).await? {
        println!("{} NEO at height {}", state.balance, state.balance_height);
        if let Some(target) = state.public_key {
            println!("Voting for {target:?}");
        }
        if let Some(raw) = state.last_gas_per_vote {
            println!("Last GAS per vote, raw value {raw}");
        }
    }
    let unclaimed = neo.unclaimed_gas_contract(&owner, end).await?;
    println!("Unclaimed GAS in base units {unclaimed}");
    Ok(())
}
```

The last GAS per vote is a raw accumulator. Use `unclaimed_gas_contract`
to calculate the claimable amount at an end height. Older account records
can omit the accumulator. The legacy `get_account_state` maps a missing
account to a zero balance and returns an error if the accumulator exceeds
`i64`.

### Candidates and committee

`get_candidates` returns a snapshot that the node can cap at 256 entries.
For a specific key, `is_candidate` checks registration with one
`getCandidateVote` call. Zero votes still counts as registered. The list
of eligible candidates also reflects the network's block list.

```rust,no_run
use neo3::{
    neo_clients::{HttpProvider, RpcClient},
    neo_contract::{ContractError, NeoToken},
};

async fn inspect_candidates(client: &RpcClient<HttpProvider>) -> Result<(), ContractError> {
    let neo = NeoToken::new(Some(client));
    let committee = neo.get_committee().await?;
    let validators = neo.get_next_block_validators().await?;
    println!("{} committee members, {} validators", committee.len(), validators.len());

    for candidate in neo.get_all_candidates_up_to(500, 50).await? {
        println!("{:?} received {} votes", candidate.public_key, candidate.votes);
    }
    Ok(())
}
```

Use `get_all_candidates` for manual paging and call `terminate_session`
when finished. `get_all_candidates_expanded` requests a bounded prefix in
one VM script. It is subject to the node's GAS and stack limits.

The committee can set issuance between 0 and 10 GAS per block and a
strictly positive candidate registration fee. Both `set_gas_per_block`
and `set_register_price` take GAS base units and validate the amount
before preparing the script.

### Voting

Build a vote or a cancellation for the voter's script hash. Add the voter
as a signer before submission.

```rust,no_run
use neo3::{
    neo_clients::{HttpProvider, RpcClient},
    neo_contract::{ContractError, NeoToken},
    neo_crypto::Secp256r1PublicKey,
    prelude::H160,
};

async fn prepare_vote(client: &RpcClient<HttpProvider>, voter: H160, key: Secp256r1PublicKey)
    -> Result<(), ContractError>
{
    let neo = NeoToken::new(Some(client));
    let vote = neo.vote(&voter, Some(&key)).await?;
    let cancel = neo.cancel_vote(&voter).await?;
    assert_ne!(vote.script(), cancel.script());
    Ok(())
}
```

## GasToken Contract

One GAS is 100,000,000 base units. Use integer units to read balances
and prepare a transfer. The [token guide](token-standards.md) also shows
how to convert user-entered decimals.

```rust,no_run
use neo3::{
    neo_clients::{HttpProvider, RpcClient},
    neo_contract::{ContractError, FungibleTokenTrait, GasToken},
    neo_protocol::Account,
    prelude::H160,
};

async fn prepare_gas(client: &RpcClient<HttpProvider>, sender: &Account, recipient: H160)
    -> Result<(), ContractError>
{
    let gas = GasToken::new(Some(client));
    let balance = gas.get_balance_of_exact(&recipient).await?;
    println!("Recipient has {balance} base units");
    let _transfer = gas.transfer_from_account(sender, &recipient, 100_000_000, None).await?;
    Ok(())
}
```

## PolicyContract

Use `get_snapshot` to read network fees and block settings together in
one `invokescript` request. The script checks optional getters against
the active Policy ABI. An unavailable getter gives `None`. RPC errors,
failed VM execution and malformed results fail the snapshot.

```rust,no_run
use neo3::{
    neo_clients::{HttpProvider, RpcClient},
    neo_contract::{ContractError, PolicyContract},
    prelude::H160,
};

async fn inspect_policy(client: &RpcClient<HttpProvider>, account: H160)
    -> Result<(), ContractError>
{
    let policy = PolicyContract::new(Some(client));
    let snapshot = policy.get_snapshot().await?;
    println!("Fee per byte in datoshi {}", snapshot.fee_per_byte);
    println!("Storage price in datoshi {}", snapshot.storage_price);
    match snapshot.exec_pico_fee_factor {
        Some(raw) => println!("Execution fee factor in picoGAS {raw}"),
        None => println!("Execution fee factor in datoshi {}", snapshot.exec_fee_factor),
    }
    println!("Account blocked {}", policy.is_blocked(&account).await?);
    Ok(())
}
```


One datoshi equals 10,000 picoGAS. On a network with HF_Faun active,
`exec_fee_factor` discards the fractional part. For example, a raw factor
of 1,234 picoGAS gives a whole factor of zero. Use `exec_pico_fee_factor`
when present. The separate `is_blocked` call observes the node at the
time of that request.

The `set_exec_fee_factor` builder takes raw units for the target network.
The allowed range is 1 to 100 datoshi before HF_Faun and 1 to 1,000,000
picoGAS afterwards. Offline builders check the widest supported range.
The node checks the active fork, current block limits and committee
authorization when executing the proposal.

### Blocked accounts and fixed fees

On networks with HF_Faun active, bound the number of entries to read.
The first argument limits the total and the second limits each traversal.

```rust,no_run
use neo3::{
    neo_clients::{HttpProvider, RpcClient},
    neo_contract::{ContractError, PolicyContract},
};

async fn inspect_lists(client: &RpcClient<HttpProvider>) -> Result<(), ContractError> {
    let policy = PolicyContract::new(Some(client));
    for hash in policy.get_blocked_accounts_up_to(50, 10).await? {
        println!("Blocked account {hash:#x}");
    }
    for entry in policy.get_whitelist_fee_contracts_up_to(50, 10).await? {
        println!("{:#x} {:?}/{} costs {} datoshi",
                 entry.contract_hash, entry.method, entry.arg_count, entry.fixed_fee);
    }
    Ok(())
}
```

Both helpers close the session when finished. If the node explicitly
truncates inline results, use `get_blocked_accounts_expanded` or
`get_whitelist_fee_contracts_expanded` with a total limit. These methods
run one script subject to the node's GAS and stack limits.

## Notary deposits

On networks with HF_Echidna, `NotaryContract::get_deposit` reads the
owner's balance and expiration, ledger height, NotaryAssisted fee and
maximum NotValidBefore delta in one script. It keeps GAS amounts at VM
precision. For a balance alone, use `balance_of_exact`. The older
`balance_of` returns an error if the balance exceeds `i64`.

### Check and simulate a payment

The deposit is a GAS transfer with a two-element payment payload. The
owner defaults to the payer. Pass an explicit beneficiary to credit a
different account. The first payment must cover twice the current
NotaryAssisted fee. An existing deposit can be topped up for less.

```rust,no_run
use neo3::{
    neo_clients::{HttpProvider, RpcClient},
    neo_contract::{NotaryContract, SmartContractTrait},
    neo_protocol::Account,
    sdk::DecimalAmount,
};

async fn preview(client: &RpcClient<HttpProvider>, payer: &Account, amount: &str, till: u32)
    -> Result<(), Box<dyn std::error::Error>>
{
    let notary = NotaryContract::new(Some(client));
    let owner = payer.get_script_hash();
    let state = notary.get_deposit(&owner).await?;
    let units = DecimalAmount::parse(amount, 8)?.raw_vm_integer()
        .ok_or("GAS amount exceeds the VM integer range")?;
    let estimated_till = state.check_payment(&owner, &units, till)?;
    let tx = notary.deposit_from_account(payer, None, units, till).await?;
    let script = tx.script().as_deref().ok_or("Missing deposit script")?;
    let result = notary.call_script_value(script, tx.signers()).await?;
    result.require_transfer_success()?;
    println!("Simulation passed at height {} with estimated expiration {estimated_till}",
             state.block_height);
    Ok(())
}
```

`deposit_from_account` attaches the payer as a CalledByEntry signer.
`deposit` takes a payer hash and leaves signer selection to the caller.
Both builders work offline. Simulation checks the transfer result and
does not persist the payment.

### Lock and withdrawal

`till` is an absolute block height. It must be at least the last persisted
height plus two and at least the existing expiration. Only the owner as
first signer can change the lock. On NeoGo, a different sender creates a
new deposit with the default 5,760-block lock or keeps the existing
expiration. `check_payment` estimates this from the snapshot. Block height
and policy may change before execution.

Use `check_lock` before building `lock_deposit_until`. Withdrawal becomes
possible after the expiration block has been persisted. Both operations
require an owner witness and return a boolean. A false result means the
operation failed even when the VM halts normally.

```rust,no_run
use neo3::{
    neo_clients::{HttpProvider, RpcClient},
    neo_contract::{ContractError, NotaryContract},
    prelude::H160,
};

async fn inspect_lock(client: &RpcClient<HttpProvider>, owner: H160)
    -> Result<(), ContractError>
{
    let notary = NotaryContract::new(Some(client));
    let state = notary.get_deposit(&owner).await?;
    if state.is_unlocked() {
        let _unsigned = notary.withdraw(&owner, None).await?;
    } else if state.exists() {
        println!("Locked through block {}", state.till);
    }
    Ok(())
}
```

## ContractManagement

Look up a deployed contract by hash or enumerate non-native contracts.
Use a NEF with a valid checksum and a matching UTF-8 JSON manifest to
prepare a deployment.

```rust,no_run
use neo3::{
    neo_clients::{HttpProvider, RpcClient},
    neo_contract::{ContractManagement, ContractError},
    neo_types::NefFile,
    prelude::H160,
};

async fn contracts(client: &RpcClient<HttpProvider>, hash: H160, nef: &NefFile, manifest: &[u8])
    -> Result<(), ContractError>
{
    let management = ContractManagement::new(Some(client));
    let state = management.get_contract(hash).await?;
    println!("Contract {} has {} updates", state.id, state.update_counter);
    for row in management.get_contract_hashes_up_to(50, 10).await? {
        println!("{} {:#x}", row.id, row.hash);
    }
    let _deploy = management.deploy(nef, manifest, None).await?;
    Ok(())
}
```

## RoleManagement

Use `get_designation` for the current persisted block or a specific `u32`
height. A change at block N takes effect at N + 1, so the next index is
also queryable. Empty results mean the role has no designated nodes at
that height. A `designate_as_role` proposal accepts 1 to 32 distinct keys.

```rust,no_run
use neo3::{
    neo_clients::{HttpProvider, RpcClient},
    neo_contract::{ContractError, Role, RoleManagement},
};

async fn inspect_roles(client: &RpcClient<HttpProvider>, height: u32)
    -> Result<(), ContractError>
{
    let roles = RoleManagement::new(Some(client));
    let current = roles.get_designation(Role::P2PNotary, None).await?;
    println!("{} Notary nodes at block {}", current.public_keys.len(), current.block_index);
    for role in [Role::Oracle, Role::StateValidator] {
        let row = roles.get_designation(role, Some(height)).await?;
        println!("{role:?} has {} designated keys", row.public_keys.len());
    }
    Ok(())
}
```

## Treasury verification

Treasury accepts NEP-11 and NEP-17 payments on networks with HF_Faun.
When Treasury acts as a signer, its verification method checks the
committee witness. Use the **committee multisig account** for this
simulation. An individual member's account does not represent the committee.

```rust,no_run
use neo3::{
    neo_builder::AccountSigner,
    neo_clients::{HttpProvider, RpcClient},
    neo_contract::TreasuryContract,
};
use primitive_types::H160;

async fn preview_committee(client: &RpcClient<HttpProvider>, committee: H160)
    -> Result<bool, Box<dyn std::error::Error>>
{
    let treasury = TreasuryContract::new(Some(client));
    let signer = AccountSigner::called_by_entry_hash160(committee)?;
    Ok(treasury.verify_with_signers(vec![signer.into()]).await?)
}
```

`TreasuryContract::verify()` supplies no signers and normally returns
`Ok(false)`. For other contracts, use `neo3::neo_contract::simulate_contract_verify`
with the contract hash, verification arguments and simulated signers.
These APIs use `invokecontractverify` and close any RPC session. A VM
fault or an unavailable contract returns an error. A positive result
only describes the supplied signer context. It does not prove that
the committee signed a transaction.

## NameService

NeoNameService is a deployed contract. Supply the resolver hash for the
network in use. Address resolution reads a TXT record. A name's optional
administrator can differ from its owner. Check the deployment's timestamp
unit before converting the raw expiration value to a date.

```rust,no_run
use neo3::{
    neo_clients::{HttpProvider, RpcClient},
    neo_contract::{ContractError, NeoNameService},
    prelude::H160,
};

async fn names(client: &RpcClient<HttpProvider>, resolver: H160, existing: &str,
               available: &str, owner: H160) -> Result<(), ContractError> {
    let service = NeoNameService::with_script_hash(resolver, Some(client));
    let registration = service.get_registration(existing).await?;
    println!("Owner {:#x}, expiration {}", registration.owner, registration.state.expiration);
    println!("Resolved address hash {:#x}", service.resolve_address(existing).await?);
    let _register = service.register(available, owner).await?;
    Ok(())
}
```

## Oracle Contract

`get_price` returns the request price in units of 0.00000001 GAS. Budget
separately for executing the response. A deployed contract issues `request`
and implements the callback. A direct wallet call cannot supply that
contract context.

```rust,no_run
use neo3::{
    neo_clients::{HttpProvider, RpcClient},
    neo_contract::{ContractError, OracleContract},
};

async fn oracle(client: &RpcClient<HttpProvider>, proposed_price: i64)
    -> Result<(), ContractError>
{
    let oracle = OracleContract::new(Some(client));
    println!("Request price in base units {}", oracle.get_price().await?);
    let _proposal = oracle.set_price(proposed_price).await?;
    Ok(())
}
```

`set_price` accepts positive prices. A change requires committee
authorization. The builder does not add a signer or submit the proposal.

## Interoperability

Resolve a name once and use the same script hash for both balance reads.
Each read observes the node's current state, which may change between requests.

```rust,no_run
use neo3::{
    neo_clients::{HttpProvider, RpcClient},
    neo_contract::{ContractError, FungibleTokenTrait, GasToken, NeoNameService, NeoToken},
    prelude::H160,
};

async fn balances(client: &RpcClient<HttpProvider>, resolver: H160, name: &str)
    -> Result<(), ContractError>
{
    let service = NeoNameService::with_script_hash(resolver, Some(client));
    let owner = service.resolve_address(name).await?;
    let neo = NeoToken::new(Some(client)).get_account_state_exact(&owner).await?;
    let gas = GasToken::new(Some(client)).get_balance_of_exact(&owner).await?;
    println!("{} NEO and {gas} GAS base units", neo.map_or(0, |state| state.balance));
    Ok(())
}
```
