# NEP-2

NEP-2 is the passphrase-protected encoding of a Neo private key, shared by every
Neo wallet (neo-cli, Neonsdk, neo-go, polynetwork).

The SDK does not implement the format itself: `neo3::neo_protocol::NEP2` is a
facade over the node's `neo-wallets` crate (`neo3::neo_core::neo3_wallets`), so
a key written by the SDK opens in any other wallet and the other way round.

## Structure

A NEP-2 key is 39 bytes in Base58Check (58 characters, starting with `6P`):

| Bytes | Content                                        |
|-------|------------------------------------------------|
| 0-1   | `0x01 0x42` prefix                             |
| 2     | reserved, `0xe0`                               |
| 3-6   | address hash: first 4 bytes of the address's hash256 |
| 7-38  | AES-256-ECB encrypted private key              |

The address hash is the first four bytes of SHA-256(SHA-256(address)) of the
account the key controls, where `address` is the Base58Check address text
(`N...`).

## Encryption

1. Derive the account's public key from the private key and its address.
2. Run scrypt over the passphrase with the address hash as salt
   (`N = 16384`, `r = 8`, `p = 8`, 64-byte output).
3. XOR the 32-byte private key with the first half of the output.
4. Encrypt with AES-256-ECB under the second half (two independent blocks).
5. Assemble prefix, address hash and ciphertext; encode as Base58Check.

## Decryption

1. Decode Base58Check; validate the length and the prefix bytes.
2. Run the same scrypt derivation with the embedded address hash as salt.
3. Decrypt and XOR to recover the candidate private key.
4. Derive its address hash and compare with the embedded one. A mismatch is a
   wrong passphrase.

## Security

- scrypt is memory-hard: the standard parameters need 16 MiB and take a
  noticeable fraction of a second, which is what makes brute force expensive.
  Do not lower them for keys that leave your process.
- A wrong passphrase yields a random key, which is why the address hash check
  is the password check; the comparison is constant-time.
- Parameters above 1 GiB of scrypt scratch memory are refused, so an untrusted
  wallet file cannot force a fatal allocation.
- The SDK refuses an empty passphrase.
- The private key is zeroized after use.

## Usage

```rust,no_run
use neo3::neo_crypto::{KeyPair, Secp256r1PrivateKey};
use neo3::neo_protocol::NEP2;

let key_pair = KeyPair::from_secret_key(&Secp256r1PrivateKey::new_random());

// Encrypt with the standard parameters
let encrypted = NEP2::encrypt("my-secure-password", &key_pair).expect("Encryption failed");

// Decrypt the key pair
let decrypted_key_pair = NEP2::decrypt("my-secure-password", &encrypted)
    .expect("Decryption failed");
```

`encrypt_async` / `decrypt_async` do the same off the async runtime's worker
threads.

## Custom parameters

The `scrypt` crate names its cost parameter `log N` (`14` is the standard
`16384`). Only use other values for keys that stay inside your own system.

```rust,no_run
use neo3::neo_crypto::{KeyPair, Secp256r1PrivateKey};
use neo3::neo_protocol::NEP2;
use scrypt::Params;

let key_pair = KeyPair::from_secret_key(&Secp256r1PrivateKey::new_random());
let params = Params::new(15, 8, 8).unwrap();

let encrypted = NEP2::encrypt_with_params("my-secure-password", &key_pair, params)
    .expect("Encryption failed");
let decrypted_key_pair = NEP2::decrypt_with_params("my-secure-password", &encrypted, params)
    .expect("Decryption failed");
```

## Errors

`NEP2` returns `neo3::neo_crypto::Nep2Error`:

| Variant             | Cause                                                    |
|---------------------|----------------------------------------------------------|
| `InvalidPassphrase` | The passphrase is empty                                  |
| `InvalidFormat`     | The string is not a well-formed NEP-2 key                |
| `InvalidPrivateKey` | No private key to encrypt, or the recovered bytes are not a key |
| `VerificationFailed`| The passphrase does not match the key                     |
| `ScryptError`       | The parameters are invalid or exceed the memory bound     |
| `EncryptionError` / `DecryptionError` | AES or a worker failure       |
