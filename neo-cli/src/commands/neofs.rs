use crate::{
	errors::CliError,
	utils::config::{ConfigFile, NeoFSConfig, NeoFSEndpoint},
	utils::{print_info, print_success},
};
use clap::{Args, Subcommand};
use serde::de::DeserializeOwned;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use url::Url;

// NeoFS endpoint constants
const DEFAULT_MAINNET_ENDPOINT: &str = "https://grpc.fs.neo.org";
const DEFAULT_TESTNET_ENDPOINT: &str = "https://grpc.testnet.fs.neo.org";
const DEFAULT_MAINNET_HTTP_GATEWAY: &str = "https://http.fs.neo.org";
const DEFAULT_TESTNET_HTTP_GATEWAY: &str = "https://http.testnet.fs.neo.org";
const DEFAULT_MAINNET_REST_ENDPOINT: &str = "https://rest.fs.neo.org";
const DEFAULT_TESTNET_REST_ENDPOINT: &str = "https://rest.testnet.fs.neo.org";

use reqwest::{Client as HttpClient, Response};
use serde::{Deserialize, Serialize};

const GATEWAYS: [(&str, [&str; 3]); 2] = [
	(
		"mainnet",
		[DEFAULT_MAINNET_ENDPOINT, DEFAULT_MAINNET_HTTP_GATEWAY, DEFAULT_MAINNET_REST_ENDPOINT],
	),
	(
		"testnet",
		[DEFAULT_TESTNET_ENDPOINT, DEFAULT_TESTNET_HTTP_GATEWAY, DEFAULT_TESTNET_REST_ENDPOINT],
	),
];
const KINDS: [&str; 3] = ["grpc", "http", "rest"];

pub(super) fn endpoint_url(endpoint: &str) -> Result<Url, CliError> {
	let url = Url::parse(endpoint)
		.map_err(|err| CliError::InvalidInput(format!("Invalid NeoFS endpoint URL: {err}")))?;
	if !matches!(url.scheme(), "http" | "https")
		|| !url.has_host()
		|| url.fragment().is_some()
		|| endpoint.trim() != endpoint
	{
		return Err(CliError::InvalidInput(
			"Expected an HTTP(S) NeoFS endpoint with a host and no fragment".into(),
		));
	}
	Ok(url)
}

fn builtin(url: &Url) -> Option<(&'static str, [&'static str; 3], &'static str)> {
	let base = url.as_str().strip_suffix('/').unwrap_or(url.as_str());
	GATEWAYS.into_iter().find_map(|(network, urls)| {
		urls.iter().position(|u| *u == base).map(|i| (network, urls, KINDS[i]))
	})
}

pub(super) fn validate_endpoint(endpoint: &str, network: &str, kind: &str) -> Result<(), CliError> {
	let url = endpoint_url(endpoint)?;
	if network.trim().is_empty() || network.trim() != network || !KINDS.contains(&kind) {
		return Err(CliError::InvalidInput(
			"Specify a network name and a type (grpc, http, rest)".into(),
		));
	}
	if let Some((env, _, protocol)) = builtin(&url)
		&& (network != env || kind != protocol)
	{
		return Err(CliError::InvalidInput(format!("This built-in endpoint is {env} {protocol}")));
	}
	Ok(())
}

pub(super) fn endpoint_for_test<'a>(
	config: &'a NeoFSConfig,
	network: &str,
	kind: &str,
) -> Result<&'a str, CliError> {
	let mut candidates = config
		.endpoints
		.iter()
		.filter(|e| e.network == network && e.endpoint_type == kind);
	if let Some(default) =
		candidates.clone().find(|e| Some(&e.name) == config.default_endpoint.as_ref())
	{
		return Ok(&default.url);
	}
	if let Some(endpoint) = candidates.next() {
		if candidates.next().is_some() {
			return Err(CliError::Config(format!(
				"Multiple {network} {kind} endpoints. Specify --endpoint"
			)));
		}
		return Ok(&endpoint.url);
	}
	GATEWAYS
		.into_iter()
		.find(|(name, _)| *name == network)
		.and_then(|(_, urls)| KINDS.iter().position(|k| *k == kind).map(|i| urls[i]))
		.ok_or_else(|| CliError::Config(format!("No {network} {kind} endpoint configured")))
}

fn gateway_path(base: &Url, parts: &[&str]) -> Result<Url, CliError> {
	if parts.iter().any(|p| matches!(p.trim(), "" | "." | "..")) {
		return Err(CliError::InvalidInput("Expected a non-empty NeoFS identifier".into()));
	}
	let mut url = base.clone();
	url.path_segments_mut()
		.map_err(|_| CliError::InvalidInput("Invalid gateway URL".into()))?
		.pop_if_empty()
		.extend(parts);
	Ok(url)
}

pub(super) struct NeoFSClient {
	http_gateway: Url,
	pub(super) rest_endpoint: Url,
	http_client: HttpClient,
}

#[derive(Debug, Serialize, Deserialize)]
struct ContainerInfo {
	pub id: String,
	pub name: String,
	pub owner: String,
	pub created_at: String,
	pub basic_acl: u32,
	pub placement_policy: String,
}

#[derive(Debug, Serialize, Deserialize)]
struct ObjectInfo {
	pub id: String,
	pub container_id: String,
	pub owner: String,
	pub created_at: String,
	pub size: u64,
	pub checksum: String,
	pub content_type: String,
}

#[derive(Debug, Deserialize)]
struct UploadResponse {
	#[serde(alias = "objectId", alias = "objectID")]
	object_id: String,
	#[serde(alias = "containerId", alias = "containerID")]
	container_id: String,
}

#[derive(Debug)]
struct UploadedObjectInfo {
	pub id: String,
	pub container_id: String,
	pub size: u64,
	pub checksum: String,
	pub content_type: String,
}

#[derive(Debug, Serialize, Deserialize)]
struct NetworkStatus {
	pub status: String,
	pub network: String,
	pub version: String,
	pub nodes: u32,
	pub epoch: u64,
}

impl NeoFSClient {
	pub(super) fn configured(
		config: &NeoFSConfig,
		override_url: Option<&str>,
	) -> Result<Self, CliError> {
		let endpoint = if let Some(url) = override_url {
			url
		} else if let Some(name) = &config.default_endpoint {
			let mut matches = config.endpoints.iter().filter(|e| e.name == *name);
			let Some(endpoint) = matches.next() else {
				return Err(CliError::Config(format!(
					"Default NeoFS endpoint '{name}' is not present in the configured endpoint list"
				)));
			};
			if matches.next().is_some() {
				return Err(CliError::Config(format!("Ambiguous NeoFS endpoint '{name}'")));
			}
			validate_endpoint(&endpoint.url, &endpoint.network, &endpoint.endpoint_type)?;
			&endpoint.url
		} else if config.endpoints.is_empty() {
			DEFAULT_MAINNET_ENDPOINT
		} else {
			return Err(CliError::Config("Choose a default NeoFS endpoint with fs endpoints set-default or supply --endpoint".into()));
		};
		Self::with_endpoint_using(endpoint, |builder| {
			builder
				.build()
				.map_err(|err| CliError::Network(format!("Cannot create NeoFS HTTP client: {err}")))
		})
	}

	fn with_endpoint_using(
		endpoint: &str,
		build: impl FnOnce(reqwest::ClientBuilder) -> Result<HttpClient, CliError>,
	) -> Result<Self, CliError> {
		let url = endpoint_url(endpoint)?;
		// Only the exact built-in gateways have known sibling services. A custom
		// gateway can include a reverse-proxy prefix and must stay on that URL.
		let (http_gateway, rest_endpoint) = match builtin(&url) {
			Some((_, [_, http, rest], _)) => (endpoint_url(http)?, endpoint_url(rest)?),
			None => (url.clone(), url),
		};
		let http_client = build(HttpClient::builder().timeout(std::time::Duration::from_secs(60)))?;
		Ok(Self { http_gateway, rest_endpoint, http_client })
	}

	async fn parse_json<T: DeserializeOwned>(
		response: Response,
		context: &str,
	) -> Result<T, CliError> {
		let status = response.status();
		if !status.is_success() {
			let body = response.text().await.unwrap_or_default();
			let detail =
				if body.trim().is_empty() { String::new() } else { format!(": {}", body.trim()) };
			return Err(CliError::Network(format!("{context}: HTTP {status}{detail}")));
		}

		response
			.json::<T>()
			.await
			.map_err(|e| CliError::Network(format!("{context}: invalid JSON response: {e}")))
	}

	async fn get_network_status(&self) -> Result<NetworkStatus, CliError> {
		let url = gateway_path(&self.rest_endpoint, &["status"])?;

		match self.http_client.get(url).send().await {
			Ok(response) => Self::parse_json(response, "Failed to get NeoFS network status").await,
			Err(e) => Err(CliError::Network(format!("Connection error: {}", e))),
		}
	}

	async fn list_containers(&self) -> Result<Vec<ContainerInfo>, CliError> {
		let url = gateway_path(&self.rest_endpoint, &["containers"])?;

		match self.http_client.get(url).send().await {
			Ok(response) => Self::parse_json(response, "Failed to list NeoFS containers").await,
			Err(e) => Err(CliError::Network(format!("Connection error: {}", e))),
		}
	}

	async fn get_container(&self, container_id: &str) -> Result<ContainerInfo, CliError> {
		let url = gateway_path(&self.rest_endpoint, &["containers", container_id])?;

		match self.http_client.get(url).send().await {
			Ok(response) => Self::parse_json(response, "Failed to get NeoFS container").await,
			Err(e) => Err(CliError::Network(format!("Connection error: {}", e))),
		}
	}

	async fn list_objects(
		&self,
		container_id: &str,
		prefix: Option<&str>,
	) -> Result<Vec<ObjectInfo>, CliError> {
		let mut url = gateway_path(&self.rest_endpoint, &["containers", container_id, "objects"])?;
		if let Some(prefix) = prefix {
			url.query_pairs_mut().append_pair("prefix", prefix);
		}

		match self.http_client.get(url).send().await {
			Ok(response) => Self::parse_json(response, "Failed to list NeoFS objects").await,
			Err(e) => Err(CliError::Network(format!("Connection error: {}", e))),
		}
	}

	async fn upload_object(
		&self,
		file_path: &Path,
		container_id: &str,
		object_path: Option<&str>,
	) -> Result<UploadedObjectInfo, CliError> {
		let url = gateway_path(&self.http_gateway, &["upload", container_id])?;
		let file_name = file_path.file_name().unwrap_or_default().to_string_lossy();
		let upload_path = object_path.unwrap_or(&file_name);
		if upload_path.trim().is_empty() || upload_path.chars().any(char::is_control) {
			return Err(CliError::InvalidInput(
				"Object path must be non-empty and free of control characters".into(),
			));
		}
		let content_type = mime_guess::from_path(file_path)
			.first_or_octet_stream()
			.essence_str()
			.to_string();
		let mut file = tokio::fs::File::open(file_path).await?;
		let metadata = file.metadata().await?;
		if !metadata.is_file() {
			return Err(CliError::InvalidInput("Expected a regular file".into()));
		}
		let size = metadata.len();
		let boundary = format!("neo-cli-{}", uuid::Uuid::new_v4());
		let name = upload_path.replace('\\', "\\\\").replace('"', "%22");
		let prefix=format!("--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{name}\"\r\nContent-Type: {content_type}\r\n\r\n").into_bytes();
		let suffix = format!("\r\n--{boundary}--\r\n").into_bytes();
		let length = size
			.checked_add((prefix.len() + suffix.len()) as u64)
			.ok_or_else(|| CliError::InvalidInput("Upload length overflow".into()))?;
		// Hash the same bytes that go over the wire. The closing boundary is
		// emitted only once the file has supplied all advertised bytes.
		let (sender, mut digest) = tokio::sync::oneshot::channel();
		let body = reqwest::Body::wrap_stream(async_stream::stream! {
			yield Ok::<_,std::io::Error>(prefix);
			let mut hash=Sha256::new();
			let mut remaining=size;
			while remaining>0{
				let mut chunk=vec![0;remaining.min(64*1024) as usize];
				if let Err(err)=file.read_exact(&mut chunk).await{
					yield Err(err);
					return;
				}
				hash.update(&chunk);
				remaining-=chunk.len() as u64;
				yield Ok(chunk);
			}
			let _=sender.send(hash.finalize());
			yield Ok(suffix);
		});
		let response = self
			.http_client
			.post(url)
			.header(
				reqwest::header::CONTENT_TYPE,
				format!("multipart/form-data; boundary={boundary}"),
			)
			.header(reqwest::header::CONTENT_LENGTH, length)
			.body(body)
			.send()
			.await
			.map_err(|err| CliError::Network(format!("Upload error: {err}")))?;
		let upload: UploadResponse =
			Self::parse_json(response, "Failed to upload NeoFS object").await?;
		if upload.object_id.trim().is_empty() || upload.container_id.trim().is_empty() {
			return Err(CliError::Network(
				"Empty object or container ID in upload response".into(),
			));
		}
		let hash = digest.try_recv().map_err(|_| {
			CliError::Network("Gateway responded before the upload completed".into())
		})?;
		Ok(UploadedObjectInfo {
			id: upload.object_id,
			container_id: upload.container_id,
			size,
			checksum: format!("sha256:{}", hex::encode(hash)),
			content_type,
		})
	}

	async fn download_object(
		&self,
		container_id: &str,
		object_id: &str,
		output_path: &Path,
	) -> Result<(), CliError> {
		let mut parts = vec!["get", container_id];
		parts.extend(object_id.split('/'));
		let url = gateway_path(&self.http_gateway, &parts)?;
		let mut response = self
			.http_client
			.get(url)
			.send()
			.await
			.map_err(|err| CliError::Network(format!("Download error: {err}")))?;
		if response.status() != reqwest::StatusCode::OK {
			return Err(CliError::Network(format!(
				"Expected a complete object, received HTTP {}",
				response.status()
			)));
		}
		let mut output = Download::new(output_path).await?;
		while let Some(chunk) = response
			.chunk()
			.await
			.map_err(|err| CliError::Network(format!("Incomplete download: {err}")))?
		{
			output.file.write_all(&chunk).await?;
		}
		output.finish().await
	}
}

/// Stage downloads beside the destination so incomplete responses or write
/// failures leave an existing file intact. TempPath removes abandoned data.
pub(super) struct Download {
	pub(super) file: tokio::fs::File,
	temp: tempfile::TempPath,
	destination: PathBuf,
}

impl Download {
	pub(super) async fn new(destination: &Path) -> Result<Self, CliError> {
		let destination = if destination.is_symlink() {
			tokio::fs::canonicalize(destination).await?
		} else {
			destination.to_path_buf()
		};
		let dir = destination
			.parent()
			.filter(|path| !path.as_os_str().is_empty())
			.unwrap_or(Path::new("."));
		tokio::fs::create_dir_all(dir).await?;
		let (file, temp) = tempfile::NamedTempFile::new_in(dir)?.into_parts();
		match tokio::fs::metadata(&destination).await {
			Ok(metadata) if !metadata.is_file() || metadata.permissions().readonly() => {
				return Err(CliError::FileSystem(format!(
					"Cannot replace '{}'",
					destination.display()
				)));
			},
			Ok(metadata) => file.set_permissions(metadata.permissions())?,
			Err(err) if err.kind() == std::io::ErrorKind::NotFound => {},
			Err(err) => return Err(err.into()),
		}
		Ok(Self { file: tokio::fs::File::from_std(file), temp, destination })
	}
	pub(super) async fn finish(mut self) -> Result<(), CliError> {
		self.file.flush().await?;
		self.file.sync_all().await?;
		drop(self.file);
		self.temp.persist(&self.destination).map_err(|e| CliError::Io(e.error))?;
		Ok(())
	}
}

/// NeoFS Commands
#[derive(Args, Debug)]
pub struct NeoFSArgs {
	/// NeoFS endpoint URL
	#[arg(short, long)]
	pub endpoint: Option<String>,

	#[command(subcommand)]
	pub command: NeoFSCommands,
}

/// NeoFS Command variants
#[derive(Subcommand, Debug)]
pub enum NeoFSCommands {
	/// Container management commands
	Container {
		#[command(subcommand)]
		command: ContainerCommands,
	},

	/// Object management commands
	Object {
		#[command(subcommand)]
		command: ObjectCommands,
	},

	/// ACL management commands
	Acl {
		#[command(subcommand)]
		command: AclCommands,
	},

	/// Configuration and endpoint management
	Config {
		#[command(subcommand)]
		command: ConfigCommands,
	},

	/// Show NeoFS network status
	Status,
}

/// Container management commands
#[derive(Subcommand, Debug)]
pub enum ContainerCommands {
	/// Create a new container
	Create {
		/// Container name
		#[arg(short, long)]
		name: String,

		/// Basic ACL setting (public, private, etc.)
		#[arg(short, long)]
		acl: Option<String>,

		/// Additional container options in JSON format
		#[arg(short, long)]
		options: Option<String>,
	},

	/// List all containers
	List,

	/// Get container info
	Get {
		/// Container ID or name
		#[arg(short, long)]
		id: String,
	},

	/// Delete a container
	Delete {
		/// Container ID or name
		#[arg(short, long)]
		id: String,

		/// Force deletion without confirmation
		#[arg(short, long)]
		force: bool,
	},
}

/// Object management commands
#[derive(Subcommand, Debug)]
pub enum ObjectCommands {
	/// Upload an object to NeoFS
	Put {
		/// Path to local file
		#[arg(short, long)]
		file: PathBuf,

		/// Container ID or name
		#[arg(short, long)]
		container: String,

		/// Path within container
		#[arg(short, long)]
		path: Option<String>,
	},

	/// Download an object from NeoFS
	Get {
		/// Container ID or name
		#[arg(short, long)]
		container: String,

		/// Object ID or path
		#[arg(short = 'i', long)]
		object: String,

		/// Path to save file locally
		#[arg(short, long)]
		output: Option<PathBuf>,
	},

	/// List objects in a container
	List {
		/// Container ID or name
		#[arg(short, long)]
		container: String,

		/// Path prefix for filtering
		#[arg(short, long)]
		prefix: Option<String>,
	},

	/// Delete an object
	Delete {
		/// Container ID or name
		#[arg(short, long)]
		container: String,

		/// Object ID or path
		#[arg(short, long)]
		object: String,

		/// Force deletion without confirmation
		#[arg(short, long)]
		force: bool,
	},
}

/// ACL management commands
#[derive(Subcommand, Debug)]
pub enum AclCommands {
	/// Get ACL for a container
	Get {
		/// Container ID or name
		#[arg(short, long)]
		container: String,
	},

	/// Set ACL for a container
	Set {
		/// Container ID or name
		#[arg(short, long)]
		container: String,

		/// ACL rules in JSON format
		#[arg(short, long)]
		rules: String,
	},
}

/// Configuration commands
#[derive(Subcommand, Debug)]
pub enum ConfigCommands {
	/// Set the default endpoint
	SetEndpoint {
		/// NeoFS endpoint URL
		#[arg(short, long)]
		url: String,

		/// Network label (mainnet, testnet, or a custom name)
		#[arg(short, long)]
		env: Option<String>,
		/// Protocol of the configured gateway
		#[arg(long="type",value_parser=["grpc","http","rest"])]
		kind: Option<String>,
	},

	/// Get current configuration
	Get,
}

/// Handle NeoFS commands
pub async fn handle_neofs_command(args: NeoFSArgs, file: ConfigFile) -> Result<(), CliError> {
	if let NeoFSCommands::Config { command } = args.command {
		return handle_config_command(command, file);
	}
	let client = NeoFSClient::configured(&file.config.neofs, args.endpoint.as_deref())?;
	match args.command {
		NeoFSCommands::Container { command } => handle_container_command(command, &client).await,
		NeoFSCommands::Object { command } => handle_object_command(command, &client).await,
		NeoFSCommands::Acl { command } => handle_acl_command(command, &client).await,
		NeoFSCommands::Config { .. } => unreachable!("handled before client setup"),
		NeoFSCommands::Status => handle_status_command(&client).await,
	}
}

pub(super) fn unsupported_signed_neofs_operation(operation: &str) -> CliError {
	CliError::InvalidOperation(format!(
		"{operation} requires NeoFS native signed API support. Use a native NeoFS client for this operation."
	))
}

/// Handle container commands
async fn handle_container_command(
	command: ContainerCommands,
	client: &NeoFSClient,
) -> Result<(), CliError> {
	match command {
		ContainerCommands::Create { name, acl: _, options: _ } => {
			if name.is_empty() {
				return Err(CliError::InvalidInput("Container name cannot be empty".to_string()));
			}
			Err(unsupported_signed_neofs_operation("Container creation"))
		},
		ContainerCommands::List => {
			print_info("Retrieving containers from NeoFS network...");
			match client.list_containers().await {
				Ok(containers) => {
					if containers.is_empty() {
						println!("No containers found.");
					} else {
						println!(
							"{:<32} | {:<20} | {:<20} | {}",
							"Container ID", "Name", "Owner", "Created"
						);
						println!("{}", "-".repeat(100));
						for container in containers {
							println!(
								"{:<32} | {:<20} | {:<20} | {}",
								container.id,
								container.name,
								container.owner.chars().take(20).collect::<String>(),
								container.created_at
							);
						}
					}
					Ok(())
				},
				Err(e) => {
					eprintln!("Failed to list containers: {e}");
					Err(e)
				},
			}
		},
		ContainerCommands::Get { id } => {
			print_info(&format!("Retrieving container {} from NeoFS network...", id));
			match client.get_container(&id).await {
				Ok(container) => {
					println!("Container Details:");
					println!("  ID: {}", container.id);
					println!("  Name: {}", container.name);
					println!("  Owner: {}", container.owner);
					println!("  Created: {}", container.created_at);
					println!("  Basic ACL: 0x{:08X}", container.basic_acl);
					println!("  Placement Policy: {}", container.placement_policy);
					Ok(())
				},
				Err(e) => {
					eprintln!("Failed to get container: {e}");
					Err(e)
				},
			}
		},
		ContainerCommands::Delete { id, force } => {
			let _ = (id, force);
			Err(unsupported_signed_neofs_operation("Container deletion"))
		},
	}
}

/// Handle object commands
async fn handle_object_command(
	command: ObjectCommands,
	client: &NeoFSClient,
) -> Result<(), CliError> {
	match command {
		ObjectCommands::Put { file, container, path } => {
			if !file.exists() {
				return Err(CliError::FileSystem(format!("File not found: {}", file.display())));
			}

			let default_filename =
				file.file_name().unwrap_or_default().to_string_lossy().to_string();
			let path_str = path.as_deref().unwrap_or(&default_filename);
			print_info(&format!(
				"Uploading file {} to container {} at path {}...",
				file.display(),
				container,
				path_str
			));

			match client.upload_object(&file, &container, path.as_deref()).await {
				Ok(object_info) => {
					print_success(&format!("Object uploaded successfully!"));
					println!("  Object ID: {}", object_info.id);
					println!("  Container ID: {}", object_info.container_id);
					println!("  Size: {} bytes", object_info.size);
					println!("  Checksum: {}", object_info.checksum);
					println!("  Content Type: {}", object_info.content_type);
					Ok(())
				},
				Err(e) => {
					eprintln!("Failed to upload object: {e}");
					Err(e)
				},
			}
		},
		ObjectCommands::Get { container, object, output } => {
			let output = match output {
				Some(path) => path,
				None => {
					let name = object.rsplit(['/', '\\']).next().unwrap_or_default();
					if name.is_empty() || name.contains(':') {
						return Err(CliError::InvalidInput(
							"Specify a local filename with --output".into(),
						));
					}
					PathBuf::from(format!("downloaded_{name}"))
				},
			};
			print_info(&format!(
				"Downloading object {object} from container {container} to {}...",
				output.display()
			));
			client.download_object(&container, &object, &output).await?;
			print_success(&format!("Object downloaded to {}", output.display()));
			Ok(())
		},
		ObjectCommands::List { container, prefix } => {
			let prefix_str = prefix.as_deref().unwrap_or("");
			print_info(&format!(
				"Listing objects in container {} with prefix '{}'...",
				container, prefix_str
			));

			match client.list_objects(&container, prefix.as_deref()).await {
				Ok(objects) => {
					if objects.is_empty() {
						println!("No objects found in container.");
					} else {
						println!(
							"{:<32} | {:<20} | {:<10} | {}",
							"Object ID", "Content Type", "Size", "Created"
						);
						println!("{}", "-".repeat(80));
						for object in objects {
							println!(
								"{:<32} | {:<20} | {:<10} | {}",
								object.id,
								object.content_type,
								format!("{} B", object.size),
								object.created_at
							);
						}
					}
					Ok(())
				},
				Err(e) => {
					eprintln!("Failed to list objects: {e}");
					Err(e)
				},
			}
		},
		ObjectCommands::Delete { container, object, force } => {
			let _ = (container, object, force);
			Err(unsupported_signed_neofs_operation("Object deletion"))
		},
	}
}

/// Handle ACL commands
async fn handle_acl_command(command: AclCommands, client: &NeoFSClient) -> Result<(), CliError> {
	match command {
		AclCommands::Get { container } => {
			let _ = (container, client);
			Err(unsupported_signed_neofs_operation("ACL retrieval"))
		},
		AclCommands::Set { container, rules } => {
			let _ = (container, rules, client);
			Err(unsupported_signed_neofs_operation("ACL update"))
		},
	}
}

/// Handle configuration commands
fn handle_config_command(command: ConfigCommands, mut file: ConfigFile) -> Result<(), CliError> {
	let config = &mut file.config;
	match command {
		ConfigCommands::SetEndpoint { url, env, kind } => {
			let parsed = endpoint_url(&url)?;
			let (network, protocol) = builtin(&parsed)
				.map(|(env, _, kind)| (env, kind))
				.unwrap_or(("mainnet", "grpc"));
			let network = env.unwrap_or_else(|| network.into());
			let endpoint_type = kind.unwrap_or_else(|| protocol.into());
			validate_endpoint(&url, &network, &endpoint_type)?;
			let name = format!("{network}-{endpoint_type}");
			let mut matches =
				config.neofs.endpoints.iter_mut().filter(|e| e.name.eq_ignore_ascii_case(&name));
			if let Some(existing) = matches.next() {
				if matches.next().is_some() || existing.name != name {
					return Err(CliError::Config(format!("Ambiguous NeoFS endpoint '{name}'")));
				}
				existing.url = url.clone();
				existing.network = network;
				existing.endpoint_type = endpoint_type;
			} else {
				config.neofs.endpoints.push(NeoFSEndpoint {
					name: name.clone(),
					url: url.clone(),
					network,
					endpoint_type,
					extra: Default::default(),
				});
			}
			config.neofs.default_endpoint = Some(name.clone());
			file.save()?;
			print_success(&format!("Default NeoFS endpoint set to '{}' ({})", name, url));
			Ok(())
		},
		ConfigCommands::Get => {
			print_info("Current NeoFS configuration:");
			println!(
				"Default Endpoint: {}",
				config.neofs.default_endpoint.as_deref().unwrap_or("<none>")
			);
			for endpoint in &config.neofs.endpoints {
				println!(
					"- {} [{} {}]: {}",
					endpoint.name, endpoint.network, endpoint.endpoint_type, endpoint.url
				);
			}
			Ok(())
		},
	}
}

/// Handle status command
pub(super) async fn handle_status_command(client: &NeoFSClient) -> Result<(), CliError> {
	print_info(&format!("Checking NeoFS status on endpoint: {}", client.rest_endpoint));
	let status = client.get_network_status().await?;
	println!("Status: {}", status.status);
	println!("Network: {}", status.network);
	println!("Version: {}", status.version);
	println!("Nodes: {}", status.nodes);
	println!("Epoch: {}", status.epoch);
	Ok(())
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn with_endpoint_uses_testnet_endpoints() {
		let client =
			NeoFSClient::configured(&NeoFSConfig::default(), Some(DEFAULT_TESTNET_ENDPOINT))
				.unwrap();

		assert_eq!(client.http_gateway, endpoint_url(DEFAULT_TESTNET_HTTP_GATEWAY).unwrap());
		assert_eq!(client.rest_endpoint, endpoint_url(DEFAULT_TESTNET_REST_ENDPOINT).unwrap());
	}

	#[test]
	fn with_endpoint_propagates_http_client_creation_error() {
		let result = NeoFSClient::with_endpoint_using("https://grpc.fs.neo.org", |_| {
			Err(CliError::Network("boom".to_string()))
		});

		assert!(matches!(result, Err(CliError::Network(message)) if message == "boom"));
	}
}
