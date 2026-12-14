use super::client::{builtin, endpoint_url, validate_endpoint};
use super::{
	AclCommands, ConfigCommands, ContainerCommands, NeoFSArgs, NeoFSClient, NeoFSCommands,
	ObjectCommands,
};
use crate::{
	errors::CliError,
	utils::config::{ConfigFile, NeoFSEndpoint},
	utils_core::{print_info, print_success},
};
use std::path::PathBuf;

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

pub(in crate::commands) fn unsupported_signed_neofs_operation(operation: &str) -> CliError {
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
pub(in crate::commands) async fn handle_status_command(
	client: &NeoFSClient,
) -> Result<(), CliError> {
	print_info(&format!("Checking NeoFS status on endpoint: {}", client.rest_endpoint));
	let status = client.get_network_status().await?;
	println!("Status: {}", status.status);
	println!("Network: {}", status.network);
	println!("Version: {}", status.version);
	println!("Nodes: {}", status.nodes);
	println!("Epoch: {}", status.epoch);
	Ok(())
}
