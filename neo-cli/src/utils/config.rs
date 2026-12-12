use neo3::sdk::Network;
use std::{
	fs,
	io::{ErrorKind, Write},
	path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

type ExtraFields = serde_json::Map<String, serde_json::Value>;

use crate::errors::CliError;
use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct Config {
	pub networks: Vec<NetworkConfig>,
	pub default_network: String,
	pub wallet_path: Option<String>,
	#[serde(default)]
	pub auto_connect: bool,
	#[serde(default)]
	pub neofs: NeoFSConfig,
	#[serde(flatten)]
	pub extra: ExtraFields,
}

#[derive(Debug, Serialize, Deserialize, Clone, Default)]
pub struct NetworkConfig {
	pub name: String,
	pub rpc_url: String,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub network_type: Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub chain_id: Option<u32>,
	#[serde(flatten)]
	pub extra: ExtraFields,
}

#[derive(Debug, Serialize, Deserialize, Clone, Default)]
pub struct NeoFSConfig {
	pub endpoints: Vec<NeoFSEndpoint>,
	pub default_endpoint: Option<String>,
	#[serde(flatten)]
	pub extra: ExtraFields,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct NeoFSEndpoint {
	pub name: String,
	pub url: String,
	pub network: String,       // mainnet, testnet, private
	pub endpoint_type: String, // grpc, http, rest
	#[serde(flatten)]
	pub extra: ExtraFields,
}

impl Default for Config {
	fn default() -> Self {
		Config {
			networks: vec![
				NetworkConfig {
					name: "mainnet".to_string(),
					rpc_url: Network::MainNet.rpc_url().to_owned(),
					..Default::default()
				},
				NetworkConfig {
					name: "testnet".to_string(),
					rpc_url: Network::TestNet.rpc_url().to_owned(),
					..Default::default()
				},
				NetworkConfig {
					name: "local".to_string(),
					rpc_url: "http://localhost:10332".to_string(),
					..Default::default()
				},
				NetworkConfig {
					name: "private-net".to_string(),
					rpc_url: "http://localhost:50012".to_string(),
					..Default::default()
				},
			],
			default_network: "testnet".to_string(),
			wallet_path: None,
			auto_connect: false,
			neofs: NeoFSConfig {
				endpoints: vec![
					NeoFSEndpoint {
						name: "mainnet-grpc".to_string(),
						url: "https://grpc.fs.neo.org".to_string(),
						network: "mainnet".to_string(),
						endpoint_type: "grpc".to_string(),
						extra: Default::default(),
					},
					NeoFSEndpoint {
						name: "testnet-grpc".to_string(),
						url: "https://grpc.testnet.fs.neo.org".to_string(),
						network: "testnet".to_string(),
						endpoint_type: "grpc".to_string(),
						extra: Default::default(),
					},
					NeoFSEndpoint {
						name: "mainnet-http".to_string(),
						url: "https://http.fs.neo.org".to_string(),
						network: "mainnet".to_string(),
						endpoint_type: "http".to_string(),
						extra: Default::default(),
					},
					NeoFSEndpoint {
						name: "testnet-http".to_string(),
						url: "https://http.testnet.fs.neo.org".to_string(),
						network: "testnet".to_string(),
						endpoint_type: "http".to_string(),
						extra: Default::default(),
					},
				],
				default_endpoint: Some("mainnet-grpc".to_string()),
				extra: Default::default(),
			},
			extra: Default::default(),
		}
	}
}

pub fn get_config_dir() -> Result<PathBuf, CliError> {
	let home = std::env::var_os("HOME")
		.filter(|path| !path.is_empty())
		.map(PathBuf::from)
		.or_else(dirs::home_dir)
		.ok_or_else(|| {
			CliError::Config("Cannot determine the home directory. Specify --config".into())
		})?;
	Ok(home.join(".neo-cli"))
}

pub fn get_config_path() -> Result<PathBuf, CliError> {
	Ok(get_config_dir()?.join("config.json"))
}

/// A command reads exactly one profile. Keep its original bytes so a slow
/// RPC or an interactive prompt cannot silently overwrite a concurrent edit.
pub struct ConfigFile {
	path: PathBuf,
	original: Option<Vec<u8>>,
	pub config: Config,
}

fn read_profile(path: &Path) -> Result<Option<Vec<u8>>, CliError> {
	match fs::read(path) {
		Ok(data) => Ok(Some(data)),
		Err(err) if err.kind() == ErrorKind::NotFound => Ok(None),
		Err(err) => Err(CliError::Config(format!("Cannot read '{}': {err}", path.display()))),
	}
}

impl ConfigFile {
	pub fn open(path: PathBuf) -> Result<Self, CliError> {
		let original = read_profile(&path)?;
		let config = match original.as_deref() {
			Some(bytes) => serde_json::from_slice(bytes).map_err(|err| {
				CliError::Config(format!("Failed to parse config file '{}': {err}", path.display()))
			})?,
			None => Config::default(),
		};
		Ok(Self { path, original, config })
	}

	pub fn initialize(path: &Path, config: &Config, force: bool) -> Result<(), CliError> {
		// A forced reset can replace malformed JSON, but must not lose a later edit.
		let original = if force { read_profile(path)? } else { None };
		write_profile(path, original.as_deref(), config)
	}

	pub fn save(self) -> Result<(), CliError> {
		write_profile(&self.path, self.original.as_deref(), &self.config)
	}
}

fn write_profile(path: &Path, original: Option<&[u8]>, config: &Config) -> Result<(), CliError> {
	let path = if path.is_symlink() { fs::canonicalize(path)? } else { path.to_owned() };
	let parent = path
		.parent()
		.filter(|dir| !dir.as_os_str().is_empty())
		.unwrap_or(Path::new("."));
	fs::create_dir_all(parent)?;
	let mut data = serde_json::to_vec_pretty(config)?;
	data.push(b'\n');

	// Keep the lock on a stable sidecar because replacing the profile changes
	// its file identity. The OS releases it automatically when the handle closes.
	let lock_path = path.with_added_extension("lock");
	let lock = fs::OpenOptions::new()
		.read(true)
		.write(true)
		.create(true)
		.truncate(false)
		.open(&lock_path)?;
	lock.try_lock()
		.map_err(|err| CliError::Config(format!("Cannot lock '{}': {err}", path.display())))?;
	if read_profile(&path)?.as_deref() != original {
		return Err(CliError::Config(format!(
			"Configuration '{}' changed during this command. Retry using the latest file.",
			path.display()
		)));
	}

	let mut temp = NamedTempFile::new_in(parent)?;
	if original.is_some() {
		let permissions = fs::metadata(&path)?.permissions();
		if permissions.readonly() {
			return Err(CliError::Config(format!(
				"Configuration '{}' is read-only",
				path.display()
			)));
		}
		temp.as_file().set_permissions(permissions)?;
	}
	temp.write_all(&data)?;
	temp.as_file().sync_all()?;
	if original.is_some() {
		temp.persist(&path).map_err(|e| CliError::Io(e.error))?;
	} else {
		temp.persist_noclobber(&path).map_err(|e| CliError::Io(e.error))?;
	}
	Ok(())
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn edits_preserve_extensions_and_reject_stale_snapshots() {
		let dir = tempfile::tempdir().unwrap();
		let path = dir.path().join("nested/profile.json");
		let mut first = ConfigFile::open(path.clone()).unwrap();
		let stale = ConfigFile::open(path.clone()).unwrap();
		assert!(!path.parent().unwrap().exists());
		first.config.default_network = "local".into();
		first.save().unwrap();
		assert!(stale.save().is_err());
		let mut initial: serde_json::Value =
			serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
		initial["other"] = serde_json::json!({"keep":[1,2]});
		initial["networks"][0]["other"] = 42.into();
		initial["neofs"]["other"] = true.into();
		initial["neofs"]["endpoints"][0]["other"] = "value".into();
		fs::write(&path, serde_json::to_vec(&initial).unwrap()).unwrap();
		let mut current = ConfigFile::open(path.clone()).unwrap();
		let stale = ConfigFile::open(path.clone()).unwrap();
		current.config.default_network = "testnet".into();
		current.save().unwrap();
		assert!(stale.save().is_err());
		initial["default_network"] = "testnet".into();
		assert_eq!(
			serde_json::from_slice::<serde_json::Value>(&fs::read(path).unwrap()).unwrap(),
			initial
		);
	}

	#[test]
	fn initialization_and_lock_failures_leave_original_untouched() {
		let dir = tempfile::tempdir().unwrap();
		let path = dir.path().join("settings.json");
		fs::write(&path, b"invalid json").unwrap();
		assert!(ConfigFile::open(path.clone()).is_err());
		assert!(ConfigFile::initialize(&path, &Config::default(), false).is_err());
		assert_eq!(fs::read(&path).unwrap(), b"invalid json");
		ConfigFile::initialize(&path, &Config::default(), true).unwrap();
		let original = fs::read(&path).unwrap();
		let lock = fs::File::options()
			.read(true)
			.write(true)
			.open(path.with_added_extension("lock"))
			.unwrap();
		lock.lock().unwrap();
		assert!(ConfigFile::open(path.clone()).unwrap().save().is_err());
		assert_eq!(fs::read(&path).unwrap(), original);
	}
}
