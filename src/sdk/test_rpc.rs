use serde_json::{Value, json};
use tokio::{
	io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
	net::{TcpListener, TcpStream},
};

// Route each HTTP response by request ID and method. Tests can hold a
// response until the other calls in a concurrent batch arrive.
pub(super) struct Request {
	stream: TcpStream,
	pub(super) body: Value,
}

impl Request {
	pub(super) async fn read(listener: &TcpListener) -> Self {
		let (stream, _) = listener.accept().await.unwrap();
		let mut reader = BufReader::new(stream);
		let mut length = None;
		loop {
			let mut line = String::new();
			assert_ne!(reader.read_line(&mut line).await.unwrap(), 0);
			if line == "\r\n" {
				break;
			}
			if let Some((header, value)) = line.split_once(':')
				&& header.eq_ignore_ascii_case("Content-Length")
			{
				length = Some(value.trim().parse::<usize>().unwrap());
			}
		}
		let mut bytes = vec![0; length.unwrap()];
		reader.read_exact(&mut bytes).await.unwrap();
		Self { stream: reader.into_inner(), body: serde_json::from_slice(&bytes).unwrap() }
	}

	pub(super) async fn respond(self, result: Value) {
		let body = json!({"jsonrpc":"2.0","id":self.body["id"],"result":result}).to_string();
		self.respond_raw("200 OK", &body).await;
	}

	pub(super) async fn respond_raw(mut self, status: &str, body: &str) {
		let response = format!(
			"HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
			body.len()
		);
		self.stream.write_all(response.as_bytes()).await.unwrap();
	}
}
