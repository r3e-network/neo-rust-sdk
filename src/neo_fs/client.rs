// Copyright (c) 2023-2025 R3E Network
// Licensed under the Apache License, Version 2.0 (the "License");
// you may not use this file except in compliance with the License.
// You may obtain a copy of the License at
//
//     http://www.apache.org/licenses/LICENSE-2.0
//
// Unless required by applicable law or agreed to in writing, software
// distributed under the License is distributed on an "AS IS" BASIS,
// WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
// See the License for the specific language governing permissions and
// limitations under the License.

//! Client for interacting with NeoFS.
use base64::Engine;

use crate::{
	neo_fs::{
		AccessPermission, BearerToken, Container, ContainerId, MultipartUpload,
		MultipartUploadResult, NeoFSError, NeoFSResult, NeoFSService, Object, ObjectId, OwnerId,
		Part, SessionToken,
	},
	neo_protocol::Account,
	neo_types::{ScriptHash, ScriptHashExtension},
};
use async_trait::async_trait;
use base64;
use reqwest::{
	Client, Method, RequestBuilder, Url,
	header::{CONTENT_TYPE, HeaderMap, HeaderValue},
};
use serde_json::{Value, json};
use std::time::Duration;

pub use super::{
	DEFAULT_MAINNET_ENDPOINT, DEFAULT_MAINNET_HTTP_GATEWAY, DEFAULT_MAINNET_REST_API,
	DEFAULT_TESTNET_ENDPOINT, DEFAULT_TESTNET_HTTP_GATEWAY, DEFAULT_TESTNET_REST_API, NeoFSAuth,
	NeoFSConfig,
};

/// Client for interacting with NeoFS.
///
/// The legacy [`Self::default`] uses MainNet. [`NeoFSConfig::default`] uses
/// TestNet. To select a gateway explicitly, pass a configuration to [`Self::try_new`].
#[derive(Debug, Clone)]
pub struct NeoFSClient {
	config: NeoFSConfig,
	account: Option<Account>,
	http_client: Result<Client, String>,
	base_url: Result<Url, String>,
}

impl Default for NeoFSClient {
	fn default() -> Self {
		Self::new(NeoFSConfig {
			endpoint: DEFAULT_MAINNET_REST_API.to_string(),
			auth: None,
			timeout_sec: 10,
			insecure: false,
		})
	}
}

impl NeoFSClient {
	fn check_returned_id(data: &Value, key: &str, expected: &str) -> NeoFSResult<()> {
		if let Some(actual) = data.get(key)
			&& actual.as_str() != Some(expected)
		{
			return Err(NeoFSError::UnexpectedResponse(format!(
				"Gateway returned a different {key}"
			)));
		}
		Ok(())
	}

	fn validate_upload_target(container_id: &ContainerId, object: &Object) -> NeoFSResult<()> {
		if matches!(container_id.0.trim(), "" | "." | "..") || container_id != &object.container_id
		{
			return Err(NeoFSError::InvalidArgument(
				"Expected the object's non-empty container ID".into(),
			));
		}
		Ok(())
	}

	fn parse_attributes(data: &Value) -> NeoFSResult<super::Attributes> {
		let Some(value) = data.get("attributes") else { return Ok(Default::default()) };
		// Older clients encoded the metadata map inside an extra "attributes" field.
		let values = match value.get("attributes") {
			Some(inner)
				if inner.is_object() && value.as_object().is_some_and(|map| map.len() == 1) =>
			{
				inner
			},
			_ => value,
		};
		let attributes = serde::Deserialize::deserialize(values)
			.map_err(|err| NeoFSError::UnexpectedResponse(format!("Invalid attributes: {err}")))?;
		Ok(super::Attributes { attributes })
	}

	fn parse_container_ids_response(response: &Value) -> NeoFSResult<Vec<ContainerId>> {
		let containers =
			response.get("containers").and_then(|v| v.as_array()).ok_or_else(|| {
				NeoFSError::UnexpectedResponse(
					"Missing or invalid 'containers' field in response".to_string(),
				)
			})?;

		containers
			.iter()
			.map(|value| {
				let id = value
					.get("containerId")
					.and_then(|id| id.as_str())
					.filter(|s| !s.trim().is_empty())
					.ok_or_else(|| {
						NeoFSError::UnexpectedResponse(
							"Missing or invalid containerId in response".to_string(),
						)
					})?;
				Ok(ContainerId(id.to_string()))
			})
			.collect()
	}

	fn parse_object_ids_response(response: &Value) -> NeoFSResult<Vec<ObjectId>> {
		let objects = response.get("objects").and_then(|v| v.as_array()).ok_or_else(|| {
			NeoFSError::UnexpectedResponse(
				"Missing or invalid 'objects' field in response".to_string(),
			)
		})?;

		objects
			.iter()
			.map(|value| {
				let id = value
					.get("objectId")
					.and_then(|id| id.as_str())
					.filter(|s| !s.trim().is_empty())
					.ok_or_else(|| {
						NeoFSError::UnexpectedResponse(
							"Missing or invalid objectId in response".to_string(),
						)
					})?;
				Ok(ObjectId(id.to_string()))
			})
			.collect()
	}

	fn resolve_base_url(endpoint: &str) -> Result<Url, String> {
		let endpoint = match endpoint.trim() {
			DEFAULT_MAINNET_ENDPOINT => DEFAULT_MAINNET_REST_API,
			DEFAULT_TESTNET_ENDPOINT => DEFAULT_TESTNET_REST_API,
			value => value,
		};
		let url = Url::parse(endpoint).map_err(|err| format!("Invalid NeoFS endpoint: {err}"))?;
		if !matches!(url.scheme(), "http" | "https") || !url.has_host() || url.fragment().is_some()
		{
			return Err("Expected a NeoFS HTTP(S) gateway URL with a host and no fragment, or a built-in gRPC endpoint".into());
		}
		Ok(url)
	}

	/// Validates both the gateway URL and the HTTP client configuration.
	pub fn try_new(config: NeoFSConfig) -> NeoFSResult<Self> {
		let client = Self::new(config);
		client.transport()?;
		Ok(client)
	}

	/// Creates a NeoFS client, deferring setup errors to the first request.
	/// Use [`Self::try_new`] to report configuration errors immediately.
	pub fn new(config: NeoFSConfig) -> Self {
		let builder = Client::builder();
		#[cfg(not(target_arch = "wasm32"))]
		let builder = if config.insecure {
			builder.danger_accept_invalid_certs(true).danger_accept_invalid_hostnames(true)
		} else {
			builder
		};
		let http_client =
			builder.build().map_err(|err| format!("Cannot create NeoFS HTTP client: {err}"));
		let base_url = Self::resolve_base_url(&config.endpoint);
		Self { config, account: None, http_client, base_url }
	}

	fn transport(&self) -> NeoFSResult<(&Client, &Url)> {
		let url = self.base_url.as_ref().map_err(|err| NeoFSError::InvalidArgument(err.clone()))?;
		let client = self
			.http_client
			.as_ref()
			.map_err(|err| NeoFSError::ConnectionError(err.clone()))?;
		Ok((client, url))
	}

	/// Sets the account to use for authentication
	#[must_use]
	pub fn with_account(mut self, account: Account) -> Self {
		self.account = Some(account);
		self
	}

	/// The NeoFS owner of the configured account, as an [`OwnerId`].
	///
	/// A NeoFS `user.ID` is the account's Neo N3 address (the Base58Check form of
	/// its verification-script hash), so the owner is identified by that address:
	/// the one of the attached [`Account`], otherwise `NeoFSAuth::wallet_address`.
	///
	/// # Errors
	///
	/// [`NeoFSError::AuthenticationError`] when no account is configured or the
	/// address is not a valid N3 address.
	pub fn get_owner_id(&self) -> NeoFSResult<OwnerId> {
		let address = self
			.account
			.as_ref()
			.map(Account::get_address)
			.or_else(|| self.config.auth.as_ref().map(|auth| auth.wallet_address.clone()))
			.ok_or_else(|| {
				NeoFSError::AuthenticationError(
					"No account provided: a NeoFS owner is identified by its N3 address"
						.to_string(),
				)
			})?;
		// A text that is not an address cannot name an owner; refusing it here
		// spares a request the gateway would reject.
		ScriptHash::from_address(&address).map_err(|_| {
			NeoFSError::AuthenticationError(format!("{address:?} is not a Neo N3 address"))
		})?;
		Ok(OwnerId(address))
	}

	/// Creates HTTP headers for authenticated requests
	fn create_auth_headers(&self) -> NeoFSResult<HeaderMap> {
		let mut headers = HeaderMap::new();
		headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));

		if let Some(auth) = &self.config.auth
			&& auth.private_key.is_some()
		{
			return Err(NeoFSError::UnsupportedOperation(
					"raw private-key request signing is not supported by the REST gateway client; use an Account-backed native NeoFS client for signed container, ACL, or token operations"
						.to_string(),
				));
		}

		Ok(headers)
	}

	fn request(&self, method: Method, segments: &[&str]) -> NeoFSResult<RequestBuilder> {
		let (client, base) = self.transport()?;
		let mut url = base.clone();
		if segments.iter().any(|s| matches!(s.trim(), "" | "." | "..")) {
			return Err(NeoFSError::InvalidArgument(
				"Expected a non-empty NeoFS identifier".into(),
			));
		}
		url.path_segments_mut()
			.map_err(|_| NeoFSError::InvalidArgument("Invalid NeoFS gateway URL".into()))?
			.pop_if_empty()
			.push("v1")
			.extend(segments);
		let mut request = client.request(method, url).headers(self.create_auth_headers()?);
		if self.config.timeout_sec > 0 {
			request = request.timeout(Duration::from_secs(self.config.timeout_sec));
		}
		Ok(request)
	}

	async fn send(request: RequestBuilder) -> NeoFSResult<Value> {
		let response = request.send().await.map_err(|e| {
			if e.is_timeout() {
				NeoFSError::Timeout(format!("HTTP request timed out: {}", e))
			} else {
				NeoFSError::ConnectionError(format!("HTTP request failed: {}", e))
			}
		})?;

		let status = response.status();
		if !status.is_success() {
			let status_code = status.as_u16();
			let detail = response.text().await.unwrap_or_default();
			let msg = if detail.trim().is_empty() {
				format!("HTTP error: {}", status)
			} else {
				format!("HTTP error {}: {}", status, detail.trim())
			};
			return Err(match status_code {
				401 => NeoFSError::AuthenticationError(msg),
				403 => NeoFSError::PermissionDenied(msg),
				404 => NeoFSError::NotFound(msg),
				408 | 504 => NeoFSError::Timeout(msg),
				_ => NeoFSError::UnexpectedResponse(msg),
			});
		}

		if status == reqwest::StatusCode::NO_CONTENT {
			return Ok(Value::Null);
		}

		let bytes = response.bytes().await.map_err(|e| {
			NeoFSError::ConnectionError(format!("Failed to read HTTP response body: {}", e))
		})?;
		if bytes.iter().all(|b| b.is_ascii_whitespace()) {
			return Ok(Value::Null);
		}

		let json: Value = serde_json::from_slice(&bytes).map_err(|e| {
			NeoFSError::SerializationError(format!("Failed to parse JSON response: {}", e))
		})?;

		Ok(json)
	}

	// MULTIPART UPLOAD OPERATIONS

	/// Initializes a multipart upload
	pub async fn init_multipart_upload(
		&self,
		container_id: &ContainerId,
		object: &Object,
		part_size: u64,
	) -> NeoFSResult<MultipartUpload> {
		Self::validate_upload_target(container_id, object)?;
		if part_size == 0 {
			return Err(NeoFSError::InvalidArgument("part_size must be positive".into()));
		}
		let owner_id = self.get_owner_id()?;

		// Create multipart upload request
		let request_body = json!({
			"multipartUpload": {
				"containerId": container_id.0,
				"ownerId": owner_id.0,
				"attributes": object.attributes.attributes,
				"partSize": part_size,
				"maxParts": 10000
			}
		});

		let response =
			Self::send(self.request(Method::POST, &["multipart", "init"])?.json(&request_body))
				.await?;

		let upload_id = response
			.get("uploadId")
			.and_then(|v| v.as_str())
			.filter(|s| !s.trim().is_empty())
			.ok_or_else(|| {
				NeoFSError::UnexpectedResponse("Missing uploadId in response".to_string())
			})?;

		Ok(MultipartUpload {
			id: None,
			container_id: container_id.clone(),
			owner_id,
			upload_id: upload_id.to_string(),
			attributes: object.attributes.clone(),
			part_size,
			max_parts: 10000,
		})
	}

	/// Uploads a part of a multipart upload
	pub async fn upload_part(&self, upload: &MultipartUpload, part: Part) -> NeoFSResult<()> {
		self.send_part(upload, &part).await
	}

	fn validate_part_number(upload: &MultipartUpload, number: u32) -> NeoFSResult<()> {
		if number == 0 || u64::from(number) > upload.max_parts {
			return Err(NeoFSError::InvalidArgument(format!(
				"Part number {number} is outside 1..={}",
				upload.max_parts
			)));
		}
		Ok(())
	}

	async fn send_part(&self, upload: &MultipartUpload, part: &Part) -> NeoFSResult<()> {
		Self::validate_part_number(upload, part.part_number)?;
		if upload.part_size == 0 || part.payload.len() as u64 > upload.part_size {
			return Err(NeoFSError::InvalidArgument(format!(
				"Part payload exceeds the configured part size of {} bytes",
				upload.part_size
			)));
		}
		let request_body = json!({
			"uploadId": upload.upload_id,
			"partNumber": part.part_number,
			"data": base64::engine::general_purpose::STANDARD.encode(&part.payload)
		});

		let _response = Self::send(
			self.request(Method::POST, &["multipart", &upload.upload_id, "parts"])?
				.json(&request_body),
		)
		.await?;

		Ok(())
	}

	/// Completes a multipart upload
	pub async fn complete_multipart_upload(
		&self,
		upload: &MultipartUpload,
		part_numbers: Vec<u32>,
	) -> NeoFSResult<MultipartUploadResult> {
		if part_numbers.is_empty() {
			return Err(NeoFSError::InvalidArgument("Expected at least one uploaded part".into()));
		}
		let mut seen = std::collections::HashSet::new();
		for &number in &part_numbers {
			Self::validate_part_number(upload, number)?;
			if !seen.insert(number) {
				return Err(NeoFSError::InvalidArgument(format!("Duplicate part number {number}")));
			}
		}
		let request_body = json!({
			"uploadId": upload.upload_id,
			"parts": part_numbers
		});

		let response = Self::send(
			self.request(Method::POST, &["multipart", &upload.upload_id, "complete"])?
				.json(&request_body),
		)
		.await?;

		Self::check_returned_id(&response, "containerId", &upload.container_id.0)?;
		let object_id = response
			.get("objectId")
			.and_then(|v| v.as_str())
			.filter(|s| !s.trim().is_empty())
			.ok_or_else(|| {
				NeoFSError::UnexpectedResponse("Missing objectId in response".to_string())
			})?;

		Ok(MultipartUploadResult {
			object_id: ObjectId(object_id.to_string()),
			container_id: upload.container_id.clone(),
		})
	}

	/// Aborts a multipart upload
	pub async fn abort_multipart_upload(&self, upload: &MultipartUpload) -> NeoFSResult<()> {
		let _response =
			Self::send(self.request(Method::DELETE, &["multipart", &upload.upload_id, "abort"])?)
				.await?;
		Ok(())
	}
}

#[async_trait]
impl NeoFSService for NeoFSClient {
	async fn create_container(&self, container: &Container) -> NeoFSResult<ContainerId> {
		let owner_id = self.get_owner_id()?;

		let request_body = json!({
			"container": {
				"ownerId": owner_id.0,
				"basicAcl": container.basic_acl,
				"attributes": container.attributes.attributes,
				"placementPolicy": container.placement_policy
			}
		});

		let response =
			Self::send(self.request(Method::POST, &["containers"])?.json(&request_body)).await?;

		if let Some(container_id) = response
			.get("containerId")
			.and_then(|v| v.as_str())
			.filter(|s| !s.trim().is_empty())
		{
			Ok(ContainerId(container_id.to_string()))
		} else {
			Err(NeoFSError::UnexpectedResponse("Missing containerId in response".to_string()))
		}
	}

	async fn get_container(&self, id: &ContainerId) -> NeoFSResult<Container> {
		let response = Self::send(self.request(Method::GET, &["containers", &id.0])?).await?;

		if let Some(container_data) = response.get("container") {
			Self::check_returned_id(container_data, "containerId", &id.0)?;
			let owner_id = container_data
				.get("ownerId")
				.and_then(|v| v.as_str())
				.filter(|s| !s.trim().is_empty())
				.ok_or_else(|| NeoFSError::UnexpectedResponse("Missing ownerId".to_string()))?;

			let mut container = Container::new(id.clone(), OwnerId(owner_id.to_string()));

			if let Some(acl) = container_data.get("basicAcl") {
				container.basic_acl =
					acl.as_u64().and_then(|n| u32::try_from(n).ok()).ok_or_else(|| {
						NeoFSError::UnexpectedResponse("Invalid basicAcl: expected a u32".into())
					})?;
			}
			if let Some(policy) = container_data.get("placementPolicy") {
				container.placement_policy =
					serde_json::from_value(policy.clone()).map_err(|err| {
						NeoFSError::UnexpectedResponse(format!("Invalid placementPolicy: {err}"))
					})?;
			}
			container.attributes = Self::parse_attributes(container_data)?;
			container.name = container_data
				.get("name")
				.and_then(Value::as_str)
				.or_else(|| container.attributes.get("Name").map(String::as_str))
				.unwrap_or_default()
				.into();

			Ok(container)
		} else {
			Err(NeoFSError::UnexpectedResponse("Missing container data in response".to_string()))
		}
	}

	async fn list_containers(&self) -> NeoFSResult<Vec<ContainerId>> {
		let owner_id = self.get_owner_id()?;
		let response = Self::send(
			self.request(Method::GET, &["containers"])?.query(&[("ownerId", &owner_id.0)]),
		)
		.await?;

		Self::parse_container_ids_response(&response)
	}

	async fn delete_container(&self, id: &ContainerId) -> NeoFSResult<bool> {
		let _response = Self::send(self.request(Method::DELETE, &["containers", &id.0])?).await?;
		Ok(true)
	}

	async fn put_object(
		&self,
		container_id: &ContainerId,
		object: &Object,
	) -> NeoFSResult<ObjectId> {
		Self::validate_upload_target(container_id, object)?;
		let owner_id = self.get_owner_id()?;

		let request_body = json!({
			"object": {
				"containerId": container_id.0,
				"ownerId": owner_id.0,
				"attributes": object.attributes.attributes,
				"payload": base64::engine::general_purpose::STANDARD.encode(&object.payload)
			}
		});

		let response = Self::send(
			self.request(Method::POST, &["objects", &container_id.0])?.json(&request_body),
		)
		.await?;

		Self::check_returned_id(&response, "containerId", &container_id.0)?;
		if let Some(object_id) = response
			.get("objectId")
			.and_then(|v| v.as_str())
			.filter(|s| !s.trim().is_empty())
		{
			Ok(ObjectId(object_id.to_string()))
		} else {
			Err(NeoFSError::UnexpectedResponse("Missing objectId in response".to_string()))
		}
	}

	async fn get_object(
		&self,
		container_id: &ContainerId,
		object_id: &ObjectId,
	) -> NeoFSResult<Object> {
		let response =
			Self::send(self.request(Method::GET, &["objects", &container_id.0, &object_id.0])?)
				.await?;

		if let Some(object_data) = response.get("object") {
			Self::check_returned_id(object_data, "containerId", &container_id.0)?;
			Self::check_returned_id(object_data, "objectId", &object_id.0)?;
			let owner_id = object_data
				.get("ownerId")
				.and_then(|v| v.as_str())
				.filter(|s| !s.trim().is_empty())
				.ok_or_else(|| NeoFSError::UnexpectedResponse("Missing ownerId".to_string()))?;

			let mut object = Object::new(container_id.clone(), OwnerId(owner_id.to_string()));
			object.id = Some(object_id.clone());

			let encoded = object_data.get("payload").and_then(Value::as_str).ok_or_else(|| {
				NeoFSError::UnexpectedResponse("Missing or invalid object payload".into())
			})?;
			object.payload =
				base64::engine::general_purpose::STANDARD.decode(encoded).map_err(|err| {
					NeoFSError::UnexpectedResponse(format!("Invalid base64 payload: {err}"))
				})?;
			object.attributes = Self::parse_attributes(object_data)?;

			Ok(object)
		} else {
			Err(NeoFSError::UnexpectedResponse("Missing object data in response".to_string()))
		}
	}

	async fn list_objects(&self, container_id: &ContainerId) -> NeoFSResult<Vec<ObjectId>> {
		let response =
			Self::send(self.request(Method::GET, &["objects", &container_id.0])?).await?;

		Self::parse_object_ids_response(&response)
	}

	async fn delete_object(
		&self,
		container_id: &ContainerId,
		object_id: &ObjectId,
	) -> NeoFSResult<bool> {
		let _response =
			Self::send(self.request(Method::DELETE, &["objects", &container_id.0, &object_id.0])?)
				.await?;
		Ok(true)
	}

	async fn create_bearer_token(
		&self,
		container_id: &ContainerId,
		permissions: Vec<AccessPermission>,
		expires_sec: u64,
	) -> NeoFSResult<BearerToken> {
		let _ = (container_id, permissions, expires_sec);
		Err(NeoFSError::UnsupportedOperation(
			"bearer token creation requires native NeoFS token signing; the REST gateway client does not fabricate tokens"
				.to_string(),
		))
	}

	async fn get_session_token(&self) -> NeoFSResult<SessionToken> {
		Err(NeoFSError::UnsupportedOperation(
			"session token retrieval requires a native NeoFS authentication flow; the REST gateway client does not fabricate sessions"
				.to_string(),
		))
	}

	async fn initiate_multipart_upload(
		&self,
		container_id: &ContainerId,
		object: &Object,
	) -> NeoFSResult<MultipartUpload> {
		self.init_multipart_upload(container_id, object, 1024 * 1024).await
	}

	async fn upload_part(
		&self,
		upload: &MultipartUpload,
		part_number: u32,
		data: Vec<u8>,
	) -> NeoFSResult<Part> {
		// Create the part
		let part = Part::new(part_number, data);

		// Upload the part using the internal method
		self.send_part(upload, &part).await?;

		Ok(part)
	}

	async fn complete_multipart_upload(
		&self,
		upload: &MultipartUpload,
		parts: Vec<Part>,
	) -> NeoFSResult<MultipartUploadResult> {
		// Extract part numbers from parts
		let part_numbers = parts.into_iter().map(|p| p.part_number).collect();
		self.complete_multipart_upload(upload, part_numbers).await
	}

	async fn abort_multipart_upload(&self, upload: &MultipartUpload) -> NeoFSResult<bool> {
		self.abort_multipart_upload(upload).await?;
		Ok(true)
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::{config::TestConstants, neo_protocol::AccountTrait};

	#[test]
	fn owner_id_is_the_account_address() {
		let client = NeoFSClient::new(NeoFSConfig {
			auth: Some(NeoFSAuth {
				wallet_address: "owner-demo-address".to_string(),
				private_key: None,
			}),
			..NeoFSConfig::default()
		});
		// A text that is not an address cannot name an owner.
		assert!(matches!(client.get_owner_id(), Err(NeoFSError::AuthenticationError(_))));

		let account =
			<Account as AccountTrait>::from_wif(TestConstants::DEFAULT_ACCOUNT_WIF).unwrap();
		let client = client.with_account(account);
		assert_eq!(
			client.get_owner_id().unwrap(),
			OwnerId(TestConstants::DEFAULT_ACCOUNT_ADDRESS.to_string())
		);

		assert!(matches!(
			NeoFSClient::default().get_owner_id(),
			Err(NeoFSError::AuthenticationError(_))
		));
	}

	#[test]
	fn parse_container_ids_response_rejects_missing_containers_field() {
		let response = json!({});
		let err = NeoFSClient::parse_container_ids_response(&response).unwrap_err();

		match err {
			NeoFSError::UnexpectedResponse(message) => {
				assert!(message.contains("containers"));
			},
			other => panic!("expected unexpected response error, got {other:?}"),
		}
	}

	#[test]
	fn parse_container_ids_response_rejects_missing_container_id() {
		let response = json!({ "containers": [{}] });
		let err = NeoFSClient::parse_container_ids_response(&response).unwrap_err();

		match err {
			NeoFSError::UnexpectedResponse(message) => {
				assert!(message.contains("containerId"));
			},
			other => panic!("expected unexpected response error, got {other:?}"),
		}
	}

	#[test]
	fn parse_object_ids_response_rejects_missing_objects_field() {
		let response = json!({});
		let err = NeoFSClient::parse_object_ids_response(&response).unwrap_err();

		match err {
			NeoFSError::UnexpectedResponse(message) => {
				assert!(message.contains("objects"));
			},
			other => panic!("expected unexpected response error, got {other:?}"),
		}
	}

	#[test]
	fn parse_object_ids_response_rejects_missing_object_id() {
		let response = json!({ "objects": [{}] });
		let err = NeoFSClient::parse_object_ids_response(&response).unwrap_err();

		match err {
			NeoFSError::UnexpectedResponse(message) => {
				assert!(message.contains("objectId"));
			},
			other => panic!("expected unexpected response error, got {other:?}"),
		}
	}

	#[test]
	fn resolve_base_url_rejects_invalid_and_empty_endpoints() {
		for endpoint in [
			"",
			"not-a-valid-endpoint",
			"ftp://example.com",
			"https://example.com/#fragment",
			"unknown.testnet.fs.neo.org:1234",
			"grpc.mainnet.fs.neo.org:8082.other",
		] {
			assert!(NeoFSClient::resolve_base_url(endpoint).is_err(), "{endpoint}");
			let config = NeoFSConfig::builder().endpoint(endpoint.into()).build();
			assert!(matches!(
				NeoFSClient::try_new(config.clone()),
				Err(NeoFSError::InvalidArgument(_))
			));
			assert!(matches!(
				NeoFSClient::new(config).request(Method::GET, &["objects"]),
				Err(NeoFSError::InvalidArgument(_))
			));
		}
		for (endpoint, rest) in [
			(DEFAULT_MAINNET_ENDPOINT, DEFAULT_MAINNET_REST_API),
			(DEFAULT_TESTNET_ENDPOINT, DEFAULT_TESTNET_REST_API),
			("https://rest.fs.neo.org/", "https://rest.fs.neo.org"),
		] {
			assert_eq!(NeoFSClient::resolve_base_url(endpoint).unwrap(), Url::parse(rest).unwrap());
		}
	}

	#[test]
	fn gateway_requests_preserve_prefix_query_and_identifier_boundaries() {
		let config = NeoFSConfig::builder()
			.endpoint("http://localhost:1200/Proxy%20Root/?region=a%20b".into())
			.build();
		let client = NeoFSClient::try_new(config).unwrap();
		let req = client
			.request(Method::GET, &["objects", "a/b", "x?#%"])
			.unwrap()
			.build()
			.unwrap();
		assert_eq!(
			req.url().as_str(),
			"http://localhost:1200/Proxy%20Root/v1/objects/a%2Fb/x%3F%23%25?region=a%20b"
		);
		for id in [".", "..", "", "  "] {
			assert!(client.request(Method::DELETE, &["containers", id]).is_err());
		}
	}

	#[tokio::test]
	async fn invalid_multipart_requests_fail_before_transport() {
		let client =
			NeoFSClient::new(NeoFSConfig::builder().endpoint("http://127.0.0.1:1".into()).build());
		let container = ContainerId("C".into());
		let object = Object::new(container.clone(), OwnerId("test".into()));
		let upload = MultipartUpload {
			id: None,
			container_id: container.clone(),
			owner_id: object.owner_id.clone(),
			upload_id: "U".into(),
			attributes: Default::default(),
			part_size: 3,
			max_parts: 2,
		};
		assert!(matches!(
			client.init_multipart_upload(&container, &object, 0).await,
			Err(NeoFSError::InvalidArgument(_))
		));
		assert!(matches!(
			client.put_object(&ContainerId("another".into()), &object).await,
			Err(NeoFSError::InvalidArgument(_))
		));
		for (number, size) in [(0, 1), (3, 1), (1, 4)] {
			let part = Part::new(number, vec![0; size]);
			assert!(matches!(
				client.upload_part(&upload, part).await,
				Err(NeoFSError::InvalidArgument(_))
			));
		}
		for parts in [vec![], vec![0], vec![3], vec![1, 1]] {
			assert!(matches!(
				client.complete_multipart_upload(&upload, parts).await,
				Err(NeoFSError::InvalidArgument(_))
			));
		}
		assert!(NeoFSClient::validate_part_number(&upload, 2).is_ok());
	}

	#[test]
	fn metadata_preserves_flat_and_legacy_maps() {
		for data in [
			json!({"attributes":{"Name":"doc"}}),
			json!({"attributes":{"attributes":{"Name":"doc"}}}),
		] {
			assert_eq!(NeoFSClient::parse_attributes(&data).unwrap().get("Name").unwrap(), "doc");
		}
		assert!(NeoFSClient::parse_attributes(&json!({"attributes":{"key":42}})).is_err());
		for value in ["", "  "] {
			assert!(
				NeoFSClient::parse_object_ids_response(&json!({"objects":[{"objectId":value}]}))
					.is_err()
			);
			assert!(
				NeoFSClient::parse_container_ids_response(
					&json!({"containers":[{"containerId":value}]})
				)
				.is_err()
			);
		}
	}
}
