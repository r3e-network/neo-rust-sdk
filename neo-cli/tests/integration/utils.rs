use std::{
	io::Write,
	path::PathBuf,
	process::{Command, Output},
};
use tempfile::{NamedTempFile, TempDir};

pub struct CliTest {
	/// Temporary directory for test files
	pub temp_dir: TempDir,
	/// Path to the cli binary
	pub binary_path: PathBuf,
}

impl CliTest {
	/// Create a new test environment
	pub fn new() -> Self {
		let bin_path = std::env::current_dir().unwrap();
		let temp_dir = TempDir::new().expect("Failed to create temp directory");

		Self { temp_dir, binary_path: bin_path }
	}

	/// Run a CLI command with the given arguments
	pub fn run(&self, args: &[&str]) -> Output {
		// Use the compiled binary directly rather than "cargo run" which is extremely slow due to repeated
		// cargo compilation checks (taking ~200ms per call instead of ~10ms).
		let mut cmd = Command::new(env!("CARGO_BIN_EXE_neo-cli"));
		cmd.args(args).current_dir(&self.binary_path);

		// Ensure a writable and test-isolated HOME directory.
		//
		// This prevents integration tests from touching a developer's real config and avoids
		// failures in sandboxed CI environments where $HOME may be read-only.
		cmd.env("HOME", self.temp_dir.path())
			.env("NO_PROXY", "127.0.0.1,localhost,::1")
			.env("no_proxy", "127.0.0.1,localhost,::1");
		if cfg!(target_os = "windows") {
			cmd.env("USERPROFILE", self.temp_dir.path());
		}

		cmd.output().expect("Failed to execute command")
	}

	/// Alias for run to match what's used in tests
	pub fn run_command(&self, args: &[&str]) -> Output {
		self.run(args)
	}

	/// Create a temporary file with the given content
	pub fn create_temp_file(&self, content: &str) -> PathBuf {
		let mut file = NamedTempFile::new_in(&self.temp_dir).unwrap();
		file.write_all(content.as_bytes()).unwrap();
		let path = file.into_temp_path();
		let path_buf = path.to_path_buf();
		path.keep().unwrap();
		path_buf
	}
}

/// Helper function to assert that command was successful
pub fn assert_success(output: &Output) {
	let stderr = String::from_utf8_lossy(&output.stderr);
	assert!(output.status.success(), "Command failed: {stderr}");
}

/// Helper function to assert command output contains a string
pub fn assert_output_contains(output: &Output, expected: &str) {
	let stdout = String::from_utf8_lossy(&output.stdout);
	assert!(
		stdout.contains(expected),
		"Expected output to contain '{expected}', but got:\n{stdout}"
	);
}

/// A loopback HTTP fixture for the CLI subprocess. The handler sees the raw
/// request target and body, so tests can check both routing and serialization.
pub struct LocalServer {
	pub url: String,
	pub requests: std::sync::mpsc::Receiver<(String, Vec<u8>)>,
	stop: std::sync::mpsc::Sender<()>,
	worker: Option<std::thread::JoinHandle<()>>,
}

impl LocalServer {
	pub fn rpc(
		handler: impl Fn(&str, &serde_json::Value) -> serde_json::Value + Send + 'static,
	) -> Self {
		Self::new(move |_, body| {
			let req: serde_json::Value = serde_json::from_slice(body).unwrap();
			let result = handler(req["method"].as_str().unwrap(), &req["params"]);
			serde_json::json!({"jsonrpc":"2.0","id":req["id"],"result":result}).to_string()
		})
	}
	pub fn calls(&self) -> Vec<serde_json::Value> {
		self.requests
			.try_iter()
			.map(|(_, body)| serde_json::from_slice(&body).unwrap())
			.collect()
	}

	pub fn new(reply: impl Fn(&str, &[u8]) -> String + Send + 'static) -> Self {
		Self::raw(move |path, body| {
			let response = reply(path, body);
			format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}",response.len()).into_bytes()
		})
	}
	pub fn raw(reply: impl Fn(&str, &[u8]) -> Vec<u8> + Send + 'static) -> Self {
		use std::{
			io::{BufRead, BufReader, Read},
			net::TcpListener,
			sync::mpsc,
			time::Duration,
		};
		let listener = TcpListener::bind("127.0.0.1:0").unwrap();
		let url = format!("http://{}", listener.local_addr().unwrap());
		listener.set_nonblocking(true).unwrap();
		let (sender, requests) = mpsc::channel();
		let (stop, done) = mpsc::channel();
		let worker = std::thread::spawn(move || {
			loop {
				let (mut stream, _) = match listener.accept() {
					Ok(connection) => connection,
					Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
						if done.recv_timeout(Duration::from_millis(5)).is_ok() {
							break;
						}
						continue;
					},
					Err(e) => panic!("{e}"),
				};
				stream.set_nonblocking(false).unwrap();
				stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
				let mut reader = BufReader::new(&stream);
				let mut line = String::new();
				if reader.read_line(&mut line).unwrap() == 0 {
					continue;
				}
				let target = line.split_whitespace().nth(1).unwrap().to_string();
				let mut size = 0;
				loop {
					line.clear();
					if reader.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
						break;
					}
					if let Some((key, value)) = line.split_once(':')
						&& key.eq_ignore_ascii_case("content-length")
					{
						size = value.trim().parse().unwrap();
					}
				}
				let mut body = vec![0; size];
				reader.read_exact(&mut body).unwrap();
				let response = reply(&target, &body);
				sender.send((target, body)).unwrap();
				let _ = stream.write_all(&response);
			}
		});
		Self { url, requests, stop, worker: Some(worker) }
	}
	pub fn take(&self) -> (String, Vec<u8>) {
		self.requests
			.try_recv()
			.expect("no request reached the configured local endpoint")
	}
}
impl Drop for LocalServer {
	fn drop(&mut self) {
		let _ = self.stop.send(());
		if let Some(worker) = self.worker.take() {
			let result = worker.join();
			if !std::thread::panicking() {
				result.unwrap();
			}
		}
	}
}
