use super::utils::LocalServer;
use crate::integration::utils::{CliTest, assert_output_contains, assert_success};
use serde_json::Value;
use std::fs;

/// Test the NeoFS endpoints list command
#[test]
fn test_fs_endpoints_list() {
	let cli = CliTest::new();

	// Test mainnet endpoints list
	let output = cli.run(&["fs", "endpoints", "list", "--network", "mainnet"]);

	assert_success(&output);
	assert_output_contains(&output, "NeoFS endpoints for mainnet network:");

	// Test testnet endpoints list
	let output = cli.run(&["fs", "endpoints", "list", "--network", "testnet"]);

	assert_success(&output);
	assert_output_contains(&output, "NeoFS endpoints for testnet network:");
}

#[test]
fn endpoint_changes_are_shared_by_both_commands_and_isolated_from_home() {
	let cli = CliTest::new();
	let profile = cli.temp_dir.path().join("sub/selected.json");
	let run = |args: &[&str]| {
		let mut full = vec!["--config", profile.to_str().unwrap()];
		full.extend_from_slice(args);
		cli.run(&full)
	};
	let server = LocalServer::new(|_, _| {
		r#"{"network":"Lab","version":"1.23.4","nodes":23,"epoch":78,"status":"Online"}"#.into()
	});
	let url = format!("{}/testnet/Relay/?zone=west", server.url);
	assert_success(&run(&[
		"fs",
		"endpoints",
		"add",
		"--name",
		"Local",
		"--type",
		"rest",
		"--network",
		"private",
		"--url",
		&url,
	]));
	assert_success(&run(&["fs", "endpoints", "set-default", "--name", "Local"]));
	let saved = fs::read(&profile).unwrap();
	let output = run(&["neo-fs", "config", "get"]);
	assert_success(&output);
	assert_output_contains(&output, "Default Endpoint: Local");
	for cmd in ["neo-fs", "fs"] {
		let output = run(&[cmd, "status"]);
		assert_success(&output);
		assert_output_contains(&output, "Network: Lab");
		assert_output_contains(&output, "Version: 1.23.4");
		assert_eq!(server.take().0, "/testnet/Relay/status?zone=west");
	}
	for args in [
		vec!["fs", "endpoints", "remove", "--name", "Local"],
		vec!["fs", "endpoints", "add", "--name", "local", "--url", &url],
		vec!["fs", "endpoints", "add", "--name", "Other", "--url", "file:///bad"],
		vec!["neo-fs", "config", "set-endpoint", "--url", "ws://bad"],
	] {
		assert!(!run(&args).status.success(), "{args:?}");
		assert_eq!(fs::read(&profile).unwrap(), saved);
	}
	let test = run(&["fs", "endpoints", "test", "--network", "private", "--type", "rest"]);
	assert_success(&test);
	assert_output_contains(&test, "HTTP 200");
	assert_eq!(server.take().0, "/testnet/Relay/?zone=west");
	assert_success(&run(&[
		"neo-fs",
		"config",
		"set-endpoint",
		"--url",
		&server.url,
		"--type",
		"rest",
		"--env",
		"private",
	]));
	assert_success(&run(&["fs", "endpoints", "remove", "--name", "Local"]));
	let list = run(&["fs", "endpoints", "list", "--network", "private"]);
	assert_success(&list);
	assert_output_contains(&list, "private-rest");
	assert_output_contains(&list, "(default)");
	assert!(!String::from_utf8_lossy(&list.stdout).contains("Local"));
	assert!(!cli.temp_dir.path().join(".neo-cli").exists());
}

#[test]
fn endpoints_can_be_repaired_without_rpc_or_working_default() {
	let cli = CliTest::new();
	let profile=cli.create_temp_file(r#"{"networks":[],"default_network":"typo","neofs":{"default_endpoint":"missing","endpoints":[{"name":"private-rest","url":"http://localhost:123","network":"private","endpoint_type":"rest","tag":7}]}}"#);
	let path = profile.to_str().unwrap();
	for cmd in ["neo-fs", "fs"] {
		let result = cli.run(&["--config", path, cmd, "status"]);
		assert!(!result.status.success());
		assert!(String::from_utf8_lossy(&result.stderr).contains("missing"));
	}
	let server = LocalServer::new(|_, _| "{}".into());
	assert_success(&cli.run(&[
		"--config",
		path,
		"neo-fs",
		"config",
		"set-endpoint",
		"--url",
		&server.url,
		"--env",
		"private",
		"--type",
		"rest",
	]));
	let settings: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
	assert_eq!(settings["neofs"]["endpoints"][0]["tag"], 7);
	assert_eq!(settings["neofs"]["default_endpoint"], "private-rest");
	let result = cli.run(&["--config", path, "fs", "status"]);
	assert!(!result.status.success());
	assert!(String::from_utf8_lossy(&result.stderr).contains("invalid JSON"));
	assert_eq!(server.take().0, "/status");
}

#[test]
fn fs_object_download_distinguishes_empty_missing_and_corrupt_payloads() {
	let cli = CliTest::new();
	let server = LocalServer::new(|path, _| {
		match path {
			"/Proxy/v1/objects/A%2FB/valid?zone=west" => {
				r#"{"object":{"ownerId":"user","payload":"AAH/","attributes":{"Name":"sample"}}}"#
			},
			"/Proxy/v1/objects/A%2FB/wrong?zone=west" => {
				r#"{"object":{"ownerId":"user","objectId":"other","payload":"QQ=="}}"#
			},
			"/Proxy/v1/objects/A%2FB/empty?zone=west" => {
				r#"{"object":{"ownerId":"user","payload":""}}"#
			},
			"/Proxy/v1/objects/A%2FB/corrupt?zone=west" => {
				r#"{"object":{"ownerId":"user","payload":"??"}}"#
			},
			_ => r#"{"object":{"ownerId":"user"}}"#,
		}
		.into()
	});
	let url = format!("{}/Proxy/?zone=west", server.url);
	let path = cli.temp_dir.path().join("new/download.bin");
	let get = |id: &str| {
		cli.run(&[
			"fs",
			"--endpoint",
			&url,
			"object",
			"get",
			"--container",
			"A/B",
			"--id",
			id,
			"--output",
			path.to_str().unwrap(),
		])
	};
	let result = get("valid");
	assert_success(&result);
	assert_output_contains(&result, "Name: sample");
	for id in ["corrupt", "missing", "wrong"] {
		assert!(!get(id).status.success());
		assert_eq!(fs::read(&path).unwrap(), [0, 1, 255]);
	}
	assert_success(&get("empty"));
	assert_eq!(fs::metadata(&path).unwrap().len(), 0);
}

#[test]
fn object_apis_preserve_gateway_paths_metadata_and_prefixes() {
	let cli = CliTest::new();
	let server = LocalServer::new(|path, _| {
		match path {
			"/testnet/v1/objects/C" => r#"{"objectId":"uploaded"}"#,
			"/testnet/upload/C" => r#"{"objectId":"stored","containerId":"C"}"#,
			_ => "[]",
		}
		.into()
	});
	let url = format!("{}/testnet/", server.url);
	let file = cli.create_temp_file("sample");
	let path = file.to_str().unwrap();
	let output = cli.run(&[
		"fs",
		"--endpoint",
		&url,
		"object",
		"put",
		"--container",
		"C",
		"--file",
		path,
		"--owner",
		"NM7Aky765FG8NhhwtxjXRx7jEL1cnw7PBP",
	]);
	assert_success(&output);
	assert_output_contains(&output, "uploaded");
	let (target, data) = server.take();
	assert_eq!(target, "/testnet/v1/objects/C");
	let body: Value = serde_json::from_slice(&data).unwrap();
	assert_eq!(body["object"]["payload"], "c2FtcGxl");
	assert_eq!(
		body["object"]["attributes"]["FileName"],
		file.file_name().unwrap().to_str().unwrap()
	);
	let output = cli.run(&[
		"neo-fs",
		"--endpoint",
		&url,
		"object",
		"put",
		"--container",
		"C",
		"--file",
		path,
	]);
	assert_success(&output);
	assert_output_contains(&output, "stored");
	let (target, data) = server.take();
	assert_eq!(target, "/testnet/upload/C");
	assert!(String::from_utf8_lossy(&data).contains("\r\n\r\nsample\r\n"));
	let output = cli.run(&[
		"neo-fs",
		"--endpoint",
		&url,
		"object",
		"list",
		"--container",
		"C",
		"--prefix",
		"a&x=1 #",
	]);
	assert_success(&output);
	assert_eq!(server.take().0, "/testnet/containers/C/objects?prefix=a%26x%3D1+%23");
}

#[test]
fn probes_report_tcp_reachability_and_acl_requires_signed_backend() {
	let cli = CliTest::new();
	let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
	for url in [
		listener.local_addr().unwrap().to_string(),
		format!("http://{}/proxy", listener.local_addr().unwrap()),
	] {
		let output = cli.run(&["fs", "endpoints", "test", "--type", "grpc", "--endpoint", &url]);
		assert_success(&output);
		assert_output_contains(&output, "TCP only");
	}
	let output = cli.run(&["neo-fs", "acl", "get", "--container", "C"]);
	assert!(!output.status.success());
	assert!(
		String::from_utf8_lossy(&output.stderr)
			.contains("requires NeoFS native signed API support")
	);
}

#[test]
fn fs_container_read_reports_invalid_acl_instead_of_truncating_it() {
	let cli = CliTest::new();
	let server = LocalServer::new(|path, _| {
		if path == "/v1/containers/good" {
			r#"{"container":{"ownerId":"user","basicAcl":255,"attributes":{"Name":"test"}}}"#.into()
		} else {
			r#"{"container":{"ownerId":"user","basicAcl":4294967296}}"#.into()
		}
	});
	let run =
		|id: &str| cli.run(&["fs", "--endpoint", &server.url, "container", "get", "--id", id]);
	let result = run("good");
	assert_success(&result);
	assert_output_contains(&result, "Basic ACL: 0xff");
	let result = run("bad");
	assert!(!result.status.success());
	assert!(String::from_utf8_lossy(&result.stderr).contains("Invalid basicAcl"));
}

#[test]
fn http_gateway_streams_binary_data_and_discards_truncated_responses() {
	use sha2::{Digest, Sha256};
	let cli = CliTest::new();
	let data: Vec<u8> = (0..=255).cycle().take(1024 * 1024 + 7).collect();
	let file = cli.temp_dir.path().join("binary.dat");
	fs::write(&file, &data).unwrap();
	let expected = data.clone();
	let server = LocalServer::raw(move |path, _| {
		let (status, body, extra) = match path {
			"/upload/C" => ("200 OK", br#"{"objectId":"stored","containerId":"C"}"#.as_slice(), 0),
			"/get/C/folder/full" => ("200 OK", expected.as_slice(), 0),
			"/get/C/partial" => ("206 Partial Content", b"prefix".as_slice(), 0),
			"/get/C/empty" => ("204 No Content", b"".as_slice(), 0),
			_ => ("200 OK", b"broken".as_slice(), 512),
		};
		let mut response = format!(
			"HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
			body.len() + extra
		)
		.into_bytes();
		response.extend_from_slice(body);
		response
	});
	let result = cli.run(&[
		"neo-fs",
		"--endpoint",
		&server.url,
		"object",
		"put",
		"--container",
		"C",
		"--file",
		file.to_str().unwrap(),
	]);
	assert_success(&result);
	assert_output_contains(&result, &format!("sha256:{}", hex::encode(Sha256::digest(&data))));
	let (path, bytes) = server.take();
	assert_eq!(path, "/upload/C");
	let start = bytes.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
	assert_eq!(&bytes[start..start + data.len()], data);
	assert!(bytes[start + data.len()..].starts_with(b"\r\n--neo-cli-"));
	let output = cli.temp_dir.path().join("nested/out.bin");
	let download = |id: &str| {
		cli.run(&[
			"neo-fs",
			"--endpoint",
			&server.url,
			"object",
			"get",
			"--container",
			"C",
			"--object",
			id,
			"--output",
			output.to_str().unwrap(),
		])
	};
	assert_success(&download("folder/full"));
	assert_eq!(fs::read(&output).unwrap(), data);
	for id in ["broken", "partial", "empty"] {
		assert!(!download(id).status.success());
		assert_eq!(fs::read(&output).unwrap(), data);
		assert_eq!(fs::read_dir(output.parent().unwrap()).unwrap().count(), 1);
	}
}

#[test]
fn owner_queries_use_explicit_addresses_and_display_unicode_safely() {
	let cli = CliTest::new();
	let server = LocalServer::new(|path, _| {
		if path == "/containers" {
			r#"[{"id":"CID","name":"Example","owner":"1234567890123456789甲乙","created_at":"today","basic_acl":0,"placement_policy":"REP 1"}]"#.into()
		} else {
			r#"{"containers":[{"containerId":"CID"}]}"#.into()
		}
	});
	let owner = "NM7Aky765FG8NhhwtxjXRx7jEL1cnw7PBP";
	let result = cli.run(&["fs", "--endpoint", &server.url, "container", "list", "--owner", owner]);
	assert_success(&result);
	assert_output_contains(&result, "CID");
	assert_eq!(server.take().0, format!("/v1/containers?ownerId={owner}"));
	let result = cli.run(&["neo-fs", "--endpoint", &server.url, "container", "list"]);
	assert_success(&result);
	assert_output_contains(&result, "1234567890123456789甲");
	assert_eq!(server.take().0, "/containers");
	for args in [
		vec!["list", "--owner", "invalid"],
		vec!["create", "--name", "test"],
		vec!["delete", "--id", "CID"],
	] {
		let mut full = vec!["fs", "--endpoint", &server.url, "container"];
		full.extend(args);
		let output = cli.run(&full);
		assert!(!output.status.success());
		assert!(!String::from_utf8_lossy(&output.stderr).contains("panicked"));
	}
	assert!(server.requests.try_recv().is_err());
}
