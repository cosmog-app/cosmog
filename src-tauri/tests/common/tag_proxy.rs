// MinIO behind a proxy that answers every tag read with a scripted error, like a key without
// `s3:GetObjectTagging`. Everything else passes through unchanged.

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

pub const DENIED: (&str, &str) = ("403 Forbidden", "AccessDenied");
#[allow(dead_code)]
pub const UNSUPPORTED: (&str, &str) = ("501 Not Implemented", "NotImplemented");

/// Returns the endpoint to use in place of `upstream` (`http://host:port`).
pub async fn start(upstream: &str, answer: (&'static str, &'static str)) -> String {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    let upstream = upstream.trim_start_matches("http://").to_string();
    tokio::spawn(async move {
        while let Ok((client, _)) = l.accept().await {
            tokio::spawn(serve(client, upstream.clone(), answer));
        }
    });
    format!("http://127.0.0.1:{port}")
}

async fn serve(mut client: TcpStream, upstream: String, (status, code): (&'static str, &'static str)) {
    let mut buf = Vec::new();
    let mut b = [0u8; 8192];
    let head = loop {
        let n = client.read(&mut b).await.unwrap_or(0);
        if n == 0 {
            return;
        }
        buf.extend_from_slice(&b[..n]);
        if let Some(at) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break at;
        }
    };
    let line = String::from_utf8_lossy(&buf[..head]).lines().next().unwrap_or_default().to_string();
    if line.starts_with("GET ") && line.contains("tagging") {
        let body = format!("<Error><Code>{code}</Code><Message>no</Message></Error>");
        let _ = client.write_all(format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes()).await;
        return;
    }
    let mut server = TcpStream::connect(upstream).await.unwrap();
    // One request per connection, so that each one passes the check above.
    server.write_all(&buf[..head]).await.unwrap();
    server.write_all(b"\r\nConnection: close").await.unwrap();
    server.write_all(&buf[head..]).await.unwrap();
    let _ = tokio::io::copy_bidirectional(&mut client, &mut server).await;
}
