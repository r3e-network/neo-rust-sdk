//! Minimal shared HTTP/1.1 TCP responder for monitoring endpoints (`/healthz`, `/metrics`).

use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

const IO_TIMEOUT: Duration = Duration::from_secs(5);

pub(super) async fn serve_http<F>(
	port: u16,
	label: &'static str,
	read_limit: usize,
	route: F,
) -> Result<(), Box<dyn std::error::Error>>
where
	F: Fn(&str) -> (&'static str, String, &'static str) + Send + Sync + Copy + 'static,
{
	let listener = TcpListener::bind(("0.0.0.0", port)).await?;
	tracing::info!(port, "{label} listening");

	tokio::spawn(async move {
		loop {
			match listener.accept().await {
				Ok((stream, _peer)) => {
					tokio::spawn(async move {
						if let Err(e) = handle_connection(stream, read_limit, route).await {
							tracing::debug!(error = %e, endpoint = label, "Monitoring connection error");
						}
					});
				},
				Err(e) => tracing::warn!(error = %e, endpoint = label, "Monitoring accept error"),
			}
		}
	});

	Ok(())
}

async fn handle_connection<F>(
	mut stream: TcpStream,
	read_limit: usize,
	route: F,
) -> Result<(), Box<dyn std::error::Error>>
where
	F: Fn(&str) -> (&'static str, String, &'static str),
{
	let mut buf = [0u8; 8192];
	let cap = read_limit.min(buf.len());
	let n = tokio::time::timeout(IO_TIMEOUT, stream.read(&mut buf[..cap])).await??;
	let request = String::from_utf8_lossy(&buf[..n]);

	let (status, body, content_type) = route(&request);
	let header = format!(
		"HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {len}\r\nConnection: close\r\n\r\n",
		len = body.len(),
	);
	tokio::time::timeout(IO_TIMEOUT, stream.write_all(header.as_bytes())).await??;
	tokio::time::timeout(IO_TIMEOUT, stream.write_all(body.as_bytes())).await??;
	tokio::time::timeout(IO_TIMEOUT, stream.flush()).await??;
	Ok(())
}
