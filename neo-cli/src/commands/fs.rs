use super::neofs::{self, endpoint_for_test, endpoint_url, validate_endpoint};
use crate::{
	errors::CliError,
	utils::{
		config::{ConfigFile, NeoFSEndpoint},
		print_error, print_info, print_success,
	},
};
use clap::{Args, Subcommand};
use neo3::neo_fs::{
	ContainerId, NeoFSClient, NeoFSService, Object, ObjectId,
	client::{NeoFSAuth, NeoFSConfig},
};
use std::{
	path::PathBuf,
	time::{Duration, Instant},
};
use tokio::io::AsyncWriteExt;
use tokio::time::timeout;

/// NeoFS Commands
#[derive(Args, Debug)]
pub struct FSArgs {
	/// NeoFS endpoint URL
	#[arg(short, long)]
	pub endpoint: Option<String>,

	#[command(subcommand)]
	pub command: FSCommands,
}

/// NeoFS Command variants
#[derive(Subcommand, Debug)]
pub enum FSCommands {
	/// Container commands
	Container {
		#[command(subcommand)]
		command: ContainerCommands,
	},
	/// Object commands
	Object {
		#[command(subcommand)]
		command: ObjectCommands,
	},
	/// NeoFS Endpoints management and information
	Endpoints {
		#[command(subcommand)]
		command: EndpointCommands,
	},
	/// Show NeoFS status and connection information
	Status,
}

/// Endpoint Command variants
#[derive(Subcommand, Debug)]
pub enum EndpointCommands {
	/// List all available NeoFS endpoints
	List {
		/// Network label to list endpoints for
		#[arg(long, default_value = "mainnet")]
		network: String,
	},
	/// Test connection to a NeoFS endpoint
	Test {
		/// Endpoint URL to test
		#[arg(short, long)]
		endpoint: Option<String>,

		/// Network label (mainnet, testnet, or a custom name)
		#[arg(long, default_value = "mainnet")]
		network: String,

		/// Endpoint type (grpc, http, rest)
		#[arg(short, long="type", default_value = "grpc",value_parser=["grpc","http","rest"])]
		type_: String,
	},
	/// Add a new NeoFS endpoint
	Add {
		/// Endpoint name
		#[arg(short, long)]
		name: String,

		/// Endpoint URL
		#[arg(short, long)]
		url: String,

		/// Network label (mainnet, testnet, or a custom name)
		#[arg(long, default_value = "mainnet")]
		network: String,

		/// Endpoint type (grpc, http, rest)
		#[arg(short, long="type", default_value = "grpc",value_parser=["grpc","http","rest"])]
		type_: String,
	},
	/// Remove a NeoFS endpoint
	Remove {
		/// Endpoint name
		#[arg(short, long)]
		name: String,
	},
	/// Set default NeoFS endpoint
	SetDefault {
		/// Endpoint name
		#[arg(short, long)]
		name: String,
	},
}

/// Container Command variants
#[derive(Subcommand, Debug)]
pub enum ContainerCommands {
	/// Create a container (requires a native signing backend)
	Create {
		/// Container name
		#[arg(short, long)]
		name: String,
	},
	/// Get container info
	Get {
		/// Container ID
		#[arg(short, long)]
		id: String,
	},
	/// List containers for a given N3 owner
	List {
		/// N3 address of the container owner
		#[arg(long)]
		owner: String,
	},
	/// Delete a container (requires a native signing backend)
	Delete {
		/// Container ID
		#[arg(short, long)]
		id: String,
	},
}

/// Object Command variants
#[derive(Subcommand, Debug)]
pub enum ObjectCommands {
	/// Upload an object
	Put {
		/// Container ID
		#[arg(short, long)]
		container: String,

		/// N3 address of the object owner for the REST gateway
		#[arg(long)]
		owner: String,

		/// Path to the file to upload
		#[arg(short, long)]
		file: PathBuf,
	},
	/// Download an object
	Get {
		/// Container ID
		#[arg(short, long)]
		container: String,

		/// Object ID
		#[arg(short, long)]
		id: String,

		/// Output file path
		#[arg(short, long)]
		output: PathBuf,
	},
	/// List objects in a container
	List {
		/// Container ID
		#[arg(short, long)]
		container: String,
	},
	/// Delete an object
	Delete {
		/// Container ID
		#[arg(short, long)]
		container: String,

		/// Object ID
		#[arg(short, long)]
		id: String,
	},
}

/// Main handler for NeoFS commands
pub async fn handle_fs_command(args: FSArgs, file: ConfigFile) -> Result<(), CliError> {
	if let FSCommands::Endpoints { command } = args.command {
		return handle_endpoint_command(command, file, args.endpoint).await;
	}
	let client = neofs::NeoFSClient::configured(&file.config.neofs, args.endpoint.as_deref())?;
	match args.command {
		FSCommands::Container { command } => handle_container_command(command, &client).await,
		FSCommands::Object { command } => handle_object_command(command, &client).await,
		FSCommands::Endpoints { .. } => unreachable!("handled before client setup"),
		FSCommands::Status => neofs::handle_status_command(&client).await,
	}
}

/// Handle endpoint-related commands
async fn handle_endpoint_command(
	command: EndpointCommands,
	mut file: ConfigFile,
	explicit: Option<String>,
) -> Result<(), CliError> {
	let config = &mut file.config;
	match command {
		EndpointCommands::List { network } => {
			let endpoints: Vec<&NeoFSEndpoint> =
				config.neofs.endpoints.iter().filter(|e| e.network == network).collect();

			if endpoints.is_empty() {
				print_info(&format!("No endpoints found for {} network", network));
				return Ok(());
			}

			print_info(&format!("NeoFS endpoints for {} network:", network));
			for endpoint in endpoints {
				let default = if let Some(default) = &config.neofs.default_endpoint {
					if default == &endpoint.name { " (default)" } else { "" }
				} else {
					""
				};

				print_info(&format!(
					"- {} ({}): {}{}",
					endpoint.name, endpoint.endpoint_type, endpoint.url, default
				));
			}

			Ok(())
		},
		EndpointCommands::Test { endpoint, network, type_ } => {
			let explicit = endpoint.or(explicit);
			let selected = match explicit.as_deref() {
				Some(url) => url,
				None => endpoint_for_test(&config.neofs, &network, &type_)?,
			};
			let url = if type_ == "grpc" && !selected.contains("://") {
				let url = endpoint_url(&format!("https://{selected}"))?;
				if selected.parse::<std::net::SocketAddr>().is_err()
					&& selected.rsplit_once(':').and_then(|(_, s)| s.parse::<u16>().ok()).is_none()
				{
					return Err(CliError::InvalidInput(
						"Specify a gRPC host:port or an HTTP(S) URL".into(),
					));
				}
				url
			} else {
				endpoint_url(selected)?
			};
			let start = Instant::now();
			let probe = timeout(Duration::from_secs(10), test_neofs_connection(url, &type_))
				.await
				.map_err(|_| {
					CliError::Timeout("NeoFS endpoint test timed out after 10s".into())
				})??;
			print_success(&format!(
				"{selected} reachable ({probe}, {:.1} ms)",
				start.elapsed().as_secs_f64() * 1000.0
			));
			Ok(())
		},
		EndpointCommands::Add { name, url, network, type_ } => {
			validate_endpoint(&url, &network, &type_)?;
			if name.is_empty() || name.trim() != name {
				return Err(CliError::InvalidInput(
					"Specify an endpoint name without surrounding whitespace".into(),
				));
			}
			// Check if endpoint with this name already exists
			if config.neofs.endpoints.iter().any(|e| e.name.eq_ignore_ascii_case(&name)) {
				return Err(CliError::InvalidArgument(
					"name".to_string(),
					"An endpoint with this name already exists".to_string(),
				));
			}

			// Add the new endpoint
			config.neofs.endpoints.push(NeoFSEndpoint {
				name: name.clone(),
				url: url.clone(),
				network,
				endpoint_type: type_,
				extra: Default::default(),
			});

			// If this is the first endpoint, set it as default
			if config.neofs.default_endpoint.is_none() {
				config.neofs.default_endpoint = Some(name.clone());
			}

			// Save the updated config
			file.save()?;

			print_success(&format!("Added NeoFS endpoint: {} ({})", name, url));
			Ok(())
		},
		EndpointCommands::Remove { name } => {
			let index = endpoint_index(&config.neofs.endpoints, &name)?;
			if config.neofs.default_endpoint.as_ref() == Some(&name) {
				return Err(CliError::Config("Choose another default with fs endpoints set-default before removing this endpoint".into()));
			}
			config.neofs.endpoints.remove(index);
			// Save the updated config
			file.save()?;

			print_success(&format!("Removed NeoFS endpoint: {}", name));
			Ok(())
		},
		EndpointCommands::SetDefault { name } => {
			let endpoint = &config.neofs.endpoints[endpoint_index(&config.neofs.endpoints, &name)?];
			validate_endpoint(&endpoint.url, &endpoint.network, &endpoint.endpoint_type)?;
			// Set the default endpoint
			config.neofs.default_endpoint = Some(name.clone());

			// Save the updated config
			file.save()?;

			print_success(&format!("Set default NeoFS endpoint to: {}", name));
			Ok(())
		},
	}
}

fn endpoint_index(endpoints: &[NeoFSEndpoint], name: &str) -> Result<usize, CliError> {
	let mut matches = endpoints.iter().enumerate().filter(|(_, e)| e.name == name);
	let Some((index, _)) = matches.next() else {
		return Err(CliError::InvalidInput(format!("Unknown NeoFS endpoint '{name}'")));
	};
	if matches.next().is_some() {
		return Err(CliError::Config(format!("Ambiguous NeoFS endpoint '{name}'")));
	}
	Ok(index)
}

fn rest_client(
	client: &neofs::NeoFSClient,
	owner: Option<String>,
	timeout: u64,
) -> Result<NeoFSClient, CliError> {
	let mut config = NeoFSConfig::builder()
		.endpoint(client.rest_endpoint.to_string())
		.timeout_sec(timeout)
		.insecure(false)
		.build();
	config.auth = owner.map(|wallet_address| NeoFSAuth { wallet_address, private_key: None });
	NeoFSClient::try_new(config).map_err(|err| CliError::NeoFS(err.to_string()))
}

/// Handle container-related commands
async fn handle_container_command(
	command: ContainerCommands,
	client: &neofs::NeoFSClient,
) -> Result<(), CliError> {
	match command {
		ContainerCommands::Create { .. } => {
			Err(neofs::unsupported_signed_neofs_operation("Container creation"))
		},
		ContainerCommands::Get { id } => {
			print_info(&format!("Getting container info: {}", id));

			let neofs_client = rest_client(client, None, 30)?;
			let container_id = ContainerId(id.clone());

			match neofs_client.get_container(&container_id).await {
				Ok(container) => {
					print_info(&format!("Container ID: {}", id));
					print_info(&format!("Owner: {}", container.owner_id.0));
					print_info(&format!("Basic ACL: 0x{:x}", container.basic_acl));
					print_info(&format!("Attributes: {:?}", container.attributes));
				},
				Err(e) => {
					print_error(&format!("Failed to get container info: {}", e));
					return Err(CliError::Network(format!("Failed to get container: {}", e)));
				},
			}

			Ok(())
		},
		ContainerCommands::List { owner } => {
			let neofs_client = rest_client(client, Some(owner), 30)?;
			match neofs_client.list_containers().await {
				Ok(containers) => {
					if containers.is_empty() {
						print_info("No containers found for this account");
					} else {
						print_info("Containers:");
						for container_id in containers {
							print_info(&format!("- {}", container_id.0));
						}
					}
				},
				Err(e) => {
					print_error(&format!("Failed to list containers: {}", e));
					return Err(CliError::Network(format!("Failed to list containers: {}", e)));
				},
			}

			Ok(())
		},
		ContainerCommands::Delete { .. } => {
			Err(neofs::unsupported_signed_neofs_operation("Container deletion"))
		},
	}
}

/// Handle object-related commands
async fn handle_object_command(
	command: ObjectCommands,
	client: &neofs::NeoFSClient,
) -> Result<(), CliError> {
	match command {
		ObjectCommands::Put { container, file, owner } => {
			print_info(&format!("Uploading file {} to container {}", file.display(), container));

			let neofs_client = rest_client(client, Some(owner), 60)?;
			let owner_id = neofs_client
				.get_owner_id()
				.map_err(|err| CliError::InvalidInput(err.to_string()))?;
			let file_content = tokio::fs::read(&file).await.map_err(|err| {
				CliError::FileSystem(format!("Failed to read {}: {err}", file.display()))
			})?;
			let container_id = ContainerId(container);
			let mut object = Object::new(container_id.clone(), owner_id);
			object.payload = file_content;

			// Add file metadata
			if let Some(filename) = file.file_name().and_then(|n| n.to_str()) {
				object.attributes.add("FileName", filename);
			}
			object.attributes.add("ContentType", "application/octet-stream");
			object.attributes.add(
				"UploadedAt",
				&time::OffsetDateTime::now_utc()
					.format(&time::format_description::well_known::Rfc3339)
					.unwrap_or_default(),
			);

			match neofs_client.put_object(&container_id, &object).await {
				Ok(object_id) => {
					print_success(&format!("File uploaded. Object ID: {}", object_id.0));
				},
				Err(e) => {
					print_error(&format!("Failed to upload file: {}", e));
					return Err(CliError::Network(format!("File upload failed: {}", e)));
				},
			}

			Ok(())
		},
		ObjectCommands::Get { container, id, output } => {
			print_info(&format!(
				"Downloading object {} from container {} to {}",
				id,
				container,
				output.display()
			));

			let neofs_client = rest_client(client, None, 60)?;

			let container_id = ContainerId(container.clone());
			let object_id = ObjectId(id.clone());

			match neofs_client.get_object(&container_id, &object_id).await {
				Ok(object) => {
					let mut staged = neofs::Download::new(&output).await?;
					staged.file.write_all(&object.payload).await?;
					staged.finish().await?;

					print_success(&format!("Object downloaded to {}", output.display()));
					println!("   Size: {} bytes", object.payload.len());

					// Display metadata if available
					if !object.attributes.attributes.is_empty() {
						println!("   Metadata:");
						for (key, value) in object.attributes.attributes.iter() {
							println!("     {}: {}", key, value);
						}
					}
				},
				Err(e) => {
					print_error(&format!("Failed to download object: {}", e));
					return Err(CliError::Network(format!("Object download failed: {}", e)));
				},
			}

			Ok(())
		},
		ObjectCommands::List { container } => {
			print_info(&format!("Listing objects in container {}", container));

			let neofs_client = rest_client(client, None, 30)?;
			let container_id = ContainerId(container.clone());

			match neofs_client.list_objects(&container_id).await {
				Ok(objects) => {
					if objects.is_empty() {
						print_info("No objects found in this container");
					} else {
						print_info("Objects:");
						for object_id in objects {
							print_info(&format!("- {}", object_id.0));
						}
					}
				},
				Err(e) => {
					print_error(&format!("Failed to list objects: {}", e));
					return Err(CliError::Network(format!("Failed to list objects: {}", e)));
				},
			}

			Ok(())
		},
		ObjectCommands::Delete { container, id } => {
			print_info(&format!("Deleting object {} from container {}", id, container));

			let neofs_client = rest_client(client, None, 30)?;

			let container_id = ContainerId(container.clone());
			let object_id = ObjectId(id.clone());

			match neofs_client.delete_object(&container_id, &object_id).await {
				Ok(success) => {
					if success {
						print_success(&format!("Object deleted: {}", id));
					} else {
						print_error(&format!("Failed to delete object: {}", id));
						return Err(CliError::Network("Object deletion failed".to_string()));
					}
				},
				Err(e) => {
					print_error(&format!("Failed to delete object: {}", e));
					return Err(CliError::Network(format!("Object deletion failed: {}", e)));
				},
			}

			Ok(())
		},
	}
}

async fn test_neofs_connection(url: url::Url, kind: &str) -> Result<String, CliError> {
	if kind == "grpc" {
		let host = match url.host() {
			Some(url::Host::Ipv6(ip)) => ip.to_string(),
			Some(host) => host.to_string(),
			None => return Err(CliError::InvalidInput("Missing endpoint host".into())),
		};
		let port = url
			.port_or_known_default()
			.ok_or_else(|| CliError::InvalidInput("Missing endpoint port".into()))?;
		tokio::net::TcpStream::connect((host.as_str(), port))
			.await
			.map_err(|err| CliError::Network(format!("TCP connection failed: {err}")))?;
		return Ok("TCP only".into());
	}
	let response = reqwest::Client::builder()
		.build()
		.map_err(|err| CliError::Network(err.to_string()))?
		.get(url)
		.send()
		.await
		.map_err(|err| CliError::Network(format!("HTTP request failed: {err}")))?;
	let status = response.status();
	if status.is_server_error() {
		return Err(CliError::Network(format!("HTTP {status}")));
	}
	Ok(format!("HTTP {status}"))
}
