use crate::TypeError;
use derive_more::Display;
use getset::Getters;
use serde::{Deserialize, Serialize};

/// A validated NeoNS name with two to eight lowercase ASCII labels.
#[derive(Debug, Clone, Display, PartialEq, Eq, Hash, Serialize, Deserialize, Getters)]
pub struct NNSName {
	#[getset(get = "pub")]
	#[serde(deserialize_with = "deserialize_name")]
	name: String,
}

fn deserialize_name<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
	let name = String::deserialize(deserializer)?;
	NNSName::validate(&name, true).map_err(serde::de::Error::custom)?;
	Ok(name)
}

impl std::str::FromStr for NNSName {
	type Err = TypeError;
	fn from_str(name: &str) -> Result<Self, Self::Err> {
		Self::new(name)
	}
}

impl AsRef<[u8]> for NNSName {
	fn as_ref(&self) -> &[u8] {
		self.name.as_bytes()
	}
}

impl NNSName {
	pub fn new(name: &str) -> Result<Self, TypeError> {
		Self::validate(name, true)?;
		Ok(Self { name: name.to_owned() })
	}

	pub fn is_valid(name: &str, allow_multi_fragments: bool) -> Result<(), TypeError> {
		if name.len() < 3 || name.len() > 255 {
			return Err(TypeError::InvalidNeoName("Invalid name length".to_string()));
		}

		let mut fragments = name.rsplit('.');
		let root = fragments.next().unwrap_or_default();
		Self::validate_fragment(root, true)?;
		let mut count = 1;
		for fragment in fragments {
			count += 1;
			if count > 8 {
				return Err(TypeError::InvalidNeoName("Invalid fragment count".to_string()));
			}
			if count > 2 && !allow_multi_fragments {
				return Err(TypeError::InvalidNeoName(
					"Multiple fragments not allowed".to_string(),
				));
			}
			Self::validate_fragment(fragment, false)?;
		}
		if count < 2 {
			return Err(TypeError::InvalidNeoName("Invalid fragment count".to_string()));
		}
		Ok(())
	}

	// The contract checks lowercase ASCII letters and digits, with hyphens
	// allowed only between them. Do not normalize the user's intended name.
	fn validate_fragment(fragment: &str, is_root: bool) -> Result<(), TypeError> {
		let bytes = fragment.as_bytes();
		let max_length = if is_root { 16 } else { 63 };
		if bytes.is_empty() || bytes.len() > max_length {
			return Err(TypeError::InvalidNeoName("Invalid fragment length".into()));
		}
		if is_root && !bytes[0].is_ascii_lowercase() {
			return Err(TypeError::InvalidNeoName(
				"Root must start with a lowercase letter".into(),
			));
		}
		if bytes.first() == Some(&b'-')
			|| bytes.last() == Some(&b'-')
			|| !bytes.iter().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
		{
			return Err(TypeError::InvalidNeoName("Invalid domain fragment".into()));
		}
		Ok(())
	}

	pub fn validate(name: &str, allow_multi_fragments: bool) -> Result<(), TypeError> {
		Self::is_valid(name, allow_multi_fragments)
	}

	pub fn bytes(&self) -> Vec<u8> {
		self.name.as_bytes().to_vec()
	}

	pub fn is_second_level_domain(&self) -> bool {
		self.name.split_once('.').is_some_and(|(_, root)| !root.contains('.'))
	}
}

/// A validated NeoNS root such as `neo`, without a leading dot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NNSRoot {
	#[serde(deserialize_with = "deserialize_root")]
	root: String,
}

fn deserialize_root<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
	let root = String::deserialize(deserializer)?;
	NNSRoot::validate(&root).map_err(serde::de::Error::custom)?;
	Ok(root)
}

impl NNSRoot {
	pub fn new(root: &str) -> Result<Self, TypeError> {
		Self::validate(root)?;
		Ok(Self { root: root.to_owned() })
	}

	/// The validated root label, without a leading dot.
	pub fn root(&self) -> &str {
		&self.root
	}

	pub(crate) fn validate(root: &str) -> Result<(), TypeError> {
		NNSName::validate_fragment(root, true)
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use serde_json::json;
	#[test]
	fn label_and_domain_length_boundaries() {
		let max_label = "a".repeat(63);
		let max_name = format!("{max_label}.{max_label}.{max_label}.{}.neo", "x".repeat(59));
		assert_eq!(max_name.len(), 255);
		assert!(NNSName::new(&max_name).is_ok());
		assert!(NNSName::new(&max_name.replace("x.neo", "xx.neo")).is_err());
		assert!(NNSName::new(&format!("a{max_label}.neo")).is_err());
		assert!(NNSName::new("a.a.a.a.a.a.a.neo").is_ok());
		assert!(NNSName::new("a.a.a.a.a.a.a.a.neo").is_err());
		assert!(NNSRoot::new(&"a".repeat(16)).is_ok());
		assert!(NNSRoot::new(&"a".repeat(17)).is_err());
		let parsed = "x.neo".parse::<NNSName>().unwrap();
		assert_eq!(parsed.as_ref(), b"x.neo");
		assert!(parsed.is_second_level_domain());
		assert!(!NNSName::new("sub.x.neo").unwrap().is_second_level_domain());
	}

	#[test]
	fn deserialization_checks_the_same_domain_rules_as_construction() {
		for name in [
			"",
			"alice",
			"Alice.neo",
			"alice.NEO",
			"alice..neo",
			"-alice.neo",
			"alice.1neo",
			"x.网络",
		] {
			assert!(NNSName::new(name).is_err(), "{name}");
			assert!(serde_json::from_value::<NNSName>(json!({"name":name})).is_err());
		}
		assert!(serde_json::from_value::<NNSRoot>(json!({"root":"bad."})).is_err());
		let good = NNSName::new("1.a-b.neo").unwrap();
		assert_eq!(serde_json::from_value::<NNSName>(json!(good)).unwrap(), good);
	}
}
