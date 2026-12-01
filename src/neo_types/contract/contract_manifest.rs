//! Contract manifest — canonical node types with an SDK ergonomics facade.
//!
//! The contract manifest is a JSON-formatted description of a smart contract
//! that provides essential information about the contract's structure,
//! interfaces, and security permissions. It is required for all Neo N3 smart
//! contracts and is stored on-chain alongside the contract's bytecode.
//!
//! # Example Manifest Structure
//!
//! ```json
//! {
//!   "name": "MyToken",
//!   "groups": [],
//!   "features": {},
//!   "supportedstandards": ["NEP-17"],
//!   "abi": {
//!     "methods": [...],
//!     "events": [...]
//!   },
//!   "permissions": [{"contract": "*", "methods": ["transfer"]}],
//!   "trusts": [],
//!   "extra": null
//! }
//! ```
//!
//! # Security Model
//!
//! The permissions and trusts fields define the contract's security boundaries:
//!
//! - **Permissions**: Control which external contracts and methods this contract
//!   is allowed to invoke. The wildcard `"*"` can be used to grant broad
//!   permissions.
//!
//! - **Trusts**: Specifies which contracts are trusted. A contract can only call
//!   methods marked as `safe` on untrusted contracts unless explicitly permitted.
//!
//! # Convergence
//!
//! The SDK previously carried its own manifest model (optional `name`/`abi`,
//! string-encoded groups and permissions). Every manifest type is now the
//! canonical node implementation from `neo3-smart-contract`, which matches the
//! C# node's JSON wire format exactly:
//!
//! - [`ContractManifest`] — the manifest itself (`name` and `abi` required)
//! - [`ContractAbi`] with [`ContractMethodDescriptor`] / [`ContractEventDescriptor`]
//! - [`ContractGroup`] — `pubkey` hex plus a Base64 `signature`
//! - [`ContractPermission`] / [`ContractPermissionDescriptor`]
//! - [`WildCardContainer`] — the `"*"` wildcard for `trusts` and `methods`
//!
//! SDK ergonomics (tolerant parsing, a neutral placeholder, index accessors)
//! live in the [`ContractManifestExt`] facade trait.

pub use neo3_smart_contract::{
	ContractAbi, ContractEventDescriptor, ContractGroup, ContractManifest,
	ContractMethodDescriptor, ContractParameterDefinition, ContractPermission,
	ContractPermissionDescriptor, WildCardContainer,
};

// Compatibility aliases for the pre-convergence SDK names.
pub use ContractAbi as ContractABI;
pub use ContractEventDescriptor as ContractEvent;
pub use ContractMethodDescriptor as ContractMethod;
pub use ContractParameterDefinition as ContractParameter2;

use crate::TypeError;

/// SDK ergonomics layered on top of the canonical [`ContractManifest`].
pub trait ContractManifestExt: Sized {
	/// Parses a manifest from JSON, backfilling the fields the canonical
	/// (C#-matching) model requires but trimmed-down manifests may omit.
	///
	/// `name` defaults to an empty string and `abi` to an empty method/event
	/// set, mirroring the defaults the legacy SDK model carried.
	///
	/// # Errors
	///
	/// Returns [`TypeError::Deserialization`] when the payload is not valid
	/// JSON or cannot be deserialized even after backfilling.
	fn parse_lossy(json: &str) -> Result<ContractManifest, TypeError>;

	/// Returns a neutral manifest: empty name, empty groups/standards, default
	/// ABI, no permissions and no trusts.
	///
	/// The canonical type intentionally has no `Default` (the C# node always
	/// requires `name` and `abi` on real manifests); this substitutes for it at
	/// call sites that only need a placeholder.
	fn default_manifest() -> Self;

	/// Returns a reference to the supported standard at the given index.
	///
	/// # Errors
	///
	/// Returns [`TypeError::IndexOutOfBounds`] when the index is out of range.
	fn get_supported_standard(&self, index: usize) -> Result<&String, TypeError>;

	/// Returns a reference to the first supported standard.
	///
	/// # Errors
	///
	/// Returns [`TypeError::IndexOutOfBounds`] when no standards are declared.
	fn get_first_supported_standard(&self) -> Result<&String, TypeError>;

	/// Returns a reference to the permission at the given index.
	///
	/// # Errors
	///
	/// Returns [`TypeError::IndexOutOfBounds`] when the index is out of range.
	fn get_permission(&self, index: usize) -> Result<&ContractPermission, TypeError>;

	/// Returns a reference to the first permission.
	///
	/// # Errors
	///
	/// Returns [`TypeError::IndexOutOfBounds`] when the manifest has no
	/// permissions (the contract may then only call `safe` methods).
	fn get_first_permission(&self) -> Result<&ContractPermission, TypeError>;

	/// Returns a reference to the trusted contract at the given index.
	///
	/// # Errors
	///
	/// Returns [`TypeError::IndexOutOfBounds`] when the index is out of range,
	/// when the trust list is a wildcard (no concrete entries), or when no
	/// trusts are declared.
	fn get_trust(&self, index: usize) -> Result<&ContractPermissionDescriptor, TypeError>;

	/// Returns a reference to the first trusted contract.
	///
	/// # Errors
	///
	/// Returns [`TypeError::IndexOutOfBounds`] when no concrete trust entries
	/// exist.
	fn get_first_trust(&self) -> Result<&ContractPermissionDescriptor, TypeError>;
}

impl ContractManifestExt for ContractManifest {
	fn parse_lossy(json: &str) -> Result<ContractManifest, TypeError> {
		let mut value: serde_json::Value =
			serde_json::from_str(json).map_err(|e| TypeError::Deserialization(e.to_string()))?;
		if let Some(obj) = value.as_object_mut() {
			// The canonical model requires `name` and `abi`, exactly like the
			// C# node; backfill them for manifests that omit the fields.
			obj.entry("name").or_insert(serde_json::Value::String(String::new()));
			obj.entry("abi").or_insert(serde_json::json!({ "methods": [], "events": [] }));
		}
		serde_json::from_value(value).map_err(|e| TypeError::Deserialization(e.to_string()))
	}

	fn default_manifest() -> Self {
		ContractManifest {
			name: String::new(),
			groups: Vec::new(),
			features: std::collections::HashMap::new(),
			supported_standards: Vec::new(),
			abi: ContractAbi::default(),
			permissions: Vec::new(),
			trusts: WildCardContainer::default(),
			extra: None,
		}
	}

	fn get_supported_standard(&self, index: usize) -> Result<&String, TypeError> {
		if index >= self.supported_standards.len() {
			return Err(TypeError::IndexOutOfBounds(format!(
				"This contract only supports {} standards. Tried to access a supported standard at index {} in the manifest",
				self.supported_standards.len(),
				index
			)));
		}
		Ok(&self.supported_standards[index])
	}

	fn get_first_supported_standard(&self) -> Result<&String, TypeError> {
		if self.supported_standards.is_empty() {
			return Err(TypeError::IndexOutOfBounds(
				"This contract does not support any standard.".to_string(),
			));
		}
		self.get_supported_standard(0)
	}

	fn get_permission(&self, index: usize) -> Result<&ContractPermission, TypeError> {
		if index >= self.permissions.len() {
			return Err(TypeError::IndexOutOfBounds(format!(
				"This contract only has permission for {} contracts. Tried to access a permission at index {} in the manifest.",
				self.permissions.len(),
				index
			)));
		}
		Ok(&self.permissions[index])
	}

	fn get_first_permission(&self) -> Result<&ContractPermission, TypeError> {
		if self.permissions.is_empty() {
			return Err(TypeError::IndexOutOfBounds(
				"This contract does not have any permissions. It is not permitted to invoke any other contract's method if it is not marked safe (i.e., read-only).".to_string(),
			));
		}
		self.get_permission(0)
	}

	fn get_trust(&self, index: usize) -> Result<&ContractPermissionDescriptor, TypeError> {
		let WildCardContainer::List(trusts) = &self.trusts else {
			return Err(TypeError::IndexOutOfBounds(
				"This contract trusts every contract (wildcard); there are no concrete trust entries."
					.to_string(),
			));
		};
		if index >= trusts.len() {
			return Err(TypeError::IndexOutOfBounds(format!(
				"This contract trusts only {} contracts. Tried to access a trusted contract at index {} in the manifest.",
				trusts.len(),
				index
			)));
		}
		Ok(&trusts[index])
	}

	fn get_first_trust(&self) -> Result<&ContractPermissionDescriptor, TypeError> {
		if self.trusts.is_wildcard() {
			return Err(TypeError::IndexOutOfBounds(
				"This contract trusts every contract (wildcard).".to_string(),
			));
		}
		if self.trusts.count() == 0 {
			return Err(TypeError::IndexOutOfBounds(
				"This contract does not trust any other contracts.".to_string(),
			));
		}
		self.get_trust(0)
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::neo_types::ContractParameterType;

	const FULL_MANIFEST: &str = r#"{
		"name": "NEP17",
		"groups": [],
		"features": {},
		"supportedstandards": ["NEP-17"],
		"abi": {
			"methods": [
				{
					"name": "transfer",
					"parameters": [{ "name": "to", "type": "Hash160" }],
					"returntype": "Boolean",
					"offset": 0,
					"safe": true
				}
			],
			"events": []
		},
		"permissions": [{ "contract": "*", "methods": ["transfer", "balanceOf"] }],
		"trusts": ["0xef4073a0f2b305a38ec4050e4d3d28bc40ea63f5"],
		"extra": null
	}"#;

	#[test]
	fn parses_the_canonical_manifest_wire_format() {
		let manifest = ContractManifest::parse_lossy(FULL_MANIFEST).expect("valid manifest");
		assert_eq!(manifest.name, "NEP17");
		assert_eq!(manifest.supported_standards, vec!["NEP-17".to_string()]);
		assert_eq!(manifest.abi.methods.len(), 1);
		assert_eq!(manifest.abi.methods[0].return_type, ContractParameterType::Boolean);
		assert_eq!(manifest.permissions.len(), 1);
		assert_eq!(
			manifest.permissions[0].methods,
			WildCardContainer::create(vec!["transfer".to_string(), "balanceOf".to_string()])
		);

		let trust = manifest.get_first_trust().expect("trust entry");
		assert!(matches!(trust, ContractPermissionDescriptor::Hash(_)));
	}

	#[test]
	fn parse_lossy_backfills_the_required_fields() {
		let manifest = ContractManifest::parse_lossy(r#"{"name": "MyToken"}"#).expect("manifest");
		assert_eq!(manifest.name, "MyToken");
		assert!(manifest.abi.methods.is_empty());

		let manifest = ContractManifest::parse_lossy("{}").expect("manifest");
		assert_eq!(manifest.name, "");

		assert!(ContractManifest::parse_lossy("null").is_err());
	}

	#[test]
	fn default_manifest_matches_the_legacy_placeholder() {
		let manifest = ContractManifest::default_manifest();
		assert_eq!(manifest.name, "");
		assert!(manifest.groups.is_empty());
		assert!(manifest.permissions.is_empty());
		assert!(manifest.trusts.count() == 0);
		assert!(manifest.get_first_supported_standard().is_err());
		assert!(manifest.get_first_permission().is_err());
		assert!(manifest.get_first_trust().is_err());
	}

	#[test]
	fn contract_group_round_trips_the_csharp_wire_format() {
		let pubkey_hex = "03b209fd4f53a7170ea4444e0cb0a6bb6a53c2bd016926989cf85f9b0fba17a70c";
		let group = ContractGroup {
			pub_key: neo3_crypto::ECPoint::decode(
				&neo3_crypto::Hex::try_decode(pubkey_hex).expect("hex"),
				neo3_crypto::ECCurve::secp256r1(),
			)
			.expect("valid ECPoint"),
			signature: vec![0xAB; 64],
		};

		let json = serde_json::to_value(&group).expect("serialize group");
		assert_eq!(json["pubkey"], pubkey_hex);
		// The C# wire key is `signature` (Base64); `sig` only existed in the
		// Neo 3 preview era and must never come back.
		assert!(json.get("signature").is_some());
		assert!(json.get("sig").is_none());

		let round_tripped: ContractGroup = serde_json::from_value(json).expect("round trip");
		assert_eq!(round_tripped, group);
	}

	#[test]
	fn wildcard_trusts_have_no_concrete_entries() {
		let manifest = ContractManifest::parse_lossy(&FULL_MANIFEST.replace(
			r#""trusts": ["0xef4073a0f2b305a38ec4050e4d3d28bc40ea63f5"]"#,
			r#""trusts": "*""#,
		))
		.expect("manifest");

		assert!(manifest.trusts.is_wildcard());
		assert!(manifest.get_first_trust().is_err());
	}
}
