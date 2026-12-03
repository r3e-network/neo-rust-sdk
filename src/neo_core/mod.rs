//! Facade over the canonical Neo N3 foundation crates owned by the node
//! ([neo-rs](https://github.com/r3e-network/neo-rs)).
//!
//! The SDK and the node share one implementation of the protocol, codec and
//! crypto primitives instead of maintaining two. The canonical crates are
//! consumed under their publication names (`neo3-*`, matching this SDK crate)
//! through git-tag dependencies until the family is published to crates.io —
//! see `docs/CRATE_PUBLICATION.md` in the neo-rs repository.
//!
//! Import canonical types through this module so the underlying dependency
//! names stay an implementation detail of the facade. SDK-owned value-add
//! (the high-level [`crate::sdk`] client, [`crate::neo_error`],
//! [`crate::neo_config`], [`crate::monitoring`], [`crate::neo_x`]) keeps
//! living in its own modules.

/// Canonical primitives: script-hash types, Base58Check, hex, address format.
pub use neo3_primitives;

/// Canonical serialization: `Serializable`, `BinaryWriter`, var-size values.
pub use neo3_codec;

/// Canonical JSON token model (`JToken`, `JObject`, `JArray`), matching C# Neo.Json.
pub use neo3_json;

/// Canonical crypto: hashing, Base58/Base64/hex, EC curves, signatures.
pub use neo3_cryptography;

/// Canonical wallets: keys, NEP-2, NEP-6, signing service.
pub use neo3_wallets;
