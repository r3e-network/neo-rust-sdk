use crate::{errors::CliError, utils::config::NeoFSConfig};
use reqwest::{Client as HttpClient, Response};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use url::Url;

// NeoFS endpoint constants
pub(super) const DEFAULT_MAINNET_ENDPOINT: &str = "https://grpc.fs.neo.org";
pub(super) const DEFAULT_TESTNET_ENDPOINT: &str = "https://grpc.testnet.fs.neo.org";
pub(super) const DEFAULT_MAINNET_HTTP_GATEWAY: &str = "https://http.fs.neo.org";
pub(super) const DEFAULT_TESTNET_HTTP_GATEWAY: &str = "https://http.testnet.fs.neo.org";
pub(super) const DEFAULT_MAINNET_REST_ENDPOINT: &str = "https://rest.fs.neo.org";
pub(super) const DEFAULT_TESTNET_REST_ENDPOINT: &str = "https://rest.testnet.fs.neo.org";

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

pub(in crate::commands) fn endpoint_url(endpoint: &str) -> Result<Url, CliError> {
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

pub(super) fn builtin(url: &Url) -> Option<(&'static str, [&'static str; 3], &'static str)> {
	let base = url.as_str().strip_suffix('/').unwrap_or(url.as_str());
	GATEWAYS.into_iter().find_map(|(network, urls)| {
		urls.iter().position(|u| *u == base).map(|i| (network, urls, KINDS[i]))
	})
}

pub(in crate::commands) fn validate_endpoint(
	endpoint: &str,
	network: &str,
	kind: &str,
) -> Result<(), CliError> {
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

pub(in crate::commands) fn endpoint_for_test<'a>(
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

pub(in crate::commands) struct NeoFSClient {
	pub(super) http_gateway: Url,
	pub(in crate::commands) rest_endpoint: Url,
	http_client: HttpClient,
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct ContainerInfo {
	pub id: String,
	pub name: String,
	pub owner: String,
	pub created_at: String,
	pub basic_acl: u32,
	pub placement_policy: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct ObjectInfo {
	pub id: String,
	pub container_id: String,
	pub owner: String,
	pub created_at: String,
	pub size: u64,
	pub checksum: String,
	pub content_type: String,
}

#[derive(Debug, Deserialize)]
pub(super) struct UploadResponse {
	#[serde(alias = "objectId", alias = "objectID")]
	object_id: String,
	#[serde(alias = "containerId", alias = "containerID")]
	container_id: String,
}

#[derive(Debug)]
pub(super) struct UploadedObjectInfo {
	pub id: String,
	pub container_id: String,
	pub size: u64,
	pub checksum: String,
	pub content_type: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct NetworkStatus {
	pub status: String,
	pub network: String,
	pub version: String,
	pub nodes: u32,
	pub epoch: u64,
}

impl NeoFSClient {
	pub(in crate::commands) fn configured(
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

	pub(super) fn with_endpoint_using(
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

	pub(super) async fn get_network_status(&self) -> Result<NetworkStatus, CliError> {
		let url = gateway_path(&self.rest_endpoint, &["status"])?;

		match self.http_client.get(url).send().await {
			Ok(response) => Self::parse_json(response, "Failed to get NeoFS network status").await,
			Err(e) => Err(CliError::Network(format!("Connection error: {}", e))),
		}
	}

	pub(super) async fn list_containers(&self) -> Result<Vec<ContainerInfo>, CliError> {
		let url = gateway_path(&self.rest_endpoint, &["containers"])?;

		match self.http_client.get(url).send().await {
			Ok(response) => Self::parse_json(response, "Failed to list NeoFS containers").await,
			Err(e) => Err(CliError::Network(format!("Connection error: {}", e))),
		}
	}

	pub(super) async fn get_container(
		&self,
		container_id: &str,
	) -> Result<ContainerInfo, CliError> {
		let url = gateway_path(&self.rest_endpoint, &["containers", container_id])?;

		match self.http_client.get(url).send().await {
			Ok(response) => Self::parse_json(response, "Failed to get NeoFS container").await,
			Err(e) => Err(CliError::Network(format!("Connection error: {}", e))),
		}
	}

	pub(super) async fn list_objects(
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

	pub(super) async fn upload_object(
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

	pub(super) async fn download_object(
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
pub(in crate::commands) struct Download {
	pub(in crate::commands) file: tokio::fs::File,
	temp: tempfile::TempPath,
	destination: PathBuf,
}

impl Download {
	pub(in crate::commands) async fn new(destination: &Path) -> Result<Self, CliError> {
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
	pub(in crate::commands) async fn finish(mut self) -> Result<(), CliError> {
		self.file.flush().await?;
		self.file.sync_all().await?;
		drop(self.file);
		self.temp.persist(&self.destination).map_err(|e| CliError::Io(e.error))?;
		Ok(())
	}
}
