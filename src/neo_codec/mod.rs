//! Binary encoding and decoding for the Neo N3 wire format.
//!
//! This module implements the byte-level serialization rules the Neo N3
//! protocol uses on the wire and inside `NeoVM`. It is what
//! [`neo_builder`](crate::neo_builder) reaches for when assembling
//! transactions and what [`neo_clients`](crate::neo_clients) uses to parse
//! raw RPC payloads.
//!
//! The wire-format rules (varint encoding, little-endian integer order) are
//! delegated to the canonical `neo-io` crate shared with the node (see
//! [`crate::neo_core`]); [`NeoSerializable`], the canonical `UInt160`/`UInt256`
//! impls and the [`Encoder::write_canonical`](Encoder::write_canonical) /
//! [`Decoder::read_canonical`](Decoder::read_canonical) bridges form the compat
//! mapping to the canonical `Serializable` trait.
//!
//! ## Encoding complete values
//!
//! Use [`NeoSerializable::encode_checked`] for a fallible encoding. The
//! checked [`Encoder`] methods stage composite values so an invalid item
//! leaves the destination unchanged. List errors include the zero-based
//! index of the item that failed.
//!
//! Choose the reader that matches the prefix written by the encoder.
//!
//! | Encoder method | Decoder method | Prefix |
//! | --- | --- | --- |
//! | `try_write_serializable_fixed` | `read_serializable` | None |
//! | `write_serializable_variable_bytes` | `read_serializable_var_bytes_bounded` | Payload bytes |
//! | `write_serializable_variable_list` | `read_serializable_list_bounded` | Item count |
//! | `write_serializable_variable_list_bytes` | `read_serializable_list_var_bytes_bounded` | Payload bytes |
//!
//! ```
//! use neo3::codec::{Decoder, Encoder};
//!
//! let mut writer = Encoder::new();
//! writer.write_serializable_variable_list_bytes(&[4_u8, 9])?;
//! writer.write_u8(42);
//! let mut reader = Decoder::new(writer.as_bytes());
//! let values = reader.read_serializable_list_var_bytes_bounded::<u8>(16, 2)?;
//! assert_eq!(values, [4, 9]);
//! assert_eq!(reader.read_u8_safe()?, 42);
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! If a count-prefixed list fails, the reader stays at its prefix. For a
//! byte-length-prefixed field, the reader consumes a complete frame even
//! if its contents fail to decode. An incomplete or oversized frame leaves
//! the reader at the length prefix.

pub use binary_decoder::*;
pub use binary_encoder::*;
pub use encode::*;
pub use error::*;

mod binary_decoder;
mod binary_encoder;
mod encode;
mod error;
