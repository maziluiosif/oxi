//! Minimal RFC 6455 WebSocket client over localhost TCP for Chrome DevTools Protocol (CDP).
//!
//! CDP runs over plain `ws://127.0.0.1:<port>/...` so no TLS layer is needed. Keeping this
//! self-contained on top of `tokio::net::TcpStream` avoids adding external WebSocket crates and
//! keeps cross-platform builds (macOS, Linux, Windows) and `cargo audit` clean.

use base64::Engine as _;
use rand::Rng as _;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};

/// Cap a single incoming WebSocket message (32 MiB accommodates full-page PNG screenshots).
const MAX_MESSAGE_BYTES: usize = 32 * 1024 * 1024;
/// Cap HTTP upgrade response header size.
const MAX_HANDSHAKE_BYTES: usize = 16 * 1024;

pub(crate) struct WsReader {
    stream: OwnedReadHalf,
    buf: Vec<u8>,
}

pub(crate) struct WsWriter {
    stream: OwnedWriteHalf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum WsIncoming {
    Text(String),
    Ping(Vec<u8>),
    Close,
}

/// Connect to a `ws://host:port/path` endpoint and complete the RFC 6455 HTTP upgrade handshake.
pub(crate) async fn connect(ws_url: &str) -> Result<(WsReader, WsWriter), String> {
    let parsed = url::Url::parse(ws_url).map_err(|e| format!("invalid websocket URL: {e}"))?;
    if parsed.scheme() != "ws" {
        return Err(format!(
            "unsupported websocket scheme `{}`; expected `ws`",
            parsed.scheme()
        ));
    }
    let host = parsed
        .host_str()
        .ok_or_else(|| "websocket URL missing host".to_string())?;
    let port = parsed.port().unwrap_or(80);
    let mut path = parsed.path().to_string();
    if path.is_empty() {
        path.push('/');
    }
    if let Some(q) = parsed.query() {
        path.push('?');
        path.push_str(q);
    }

    let addr = format!("{host}:{port}");
    let mut stream = TcpStream::connect(&addr)
        .await
        .map_err(|e| format!("failed to connect to CDP at {addr}: {e}"))?;
    let _ = stream.set_nodelay(true);

    let mut key_bytes = [0u8; 16];
    rand::rng().fill_bytes(&mut key_bytes);
    let key = base64::engine::general_purpose::STANDARD.encode(key_bytes);

    let request = format!(
        "GET {path} HTTP/1.1\r\n\
         Host: {host}:{port}\r\n\
         Upgrade: websocket\r\n\
         Connection: Upgrade\r\n\
         Sec-WebSocket-Key: {key}\r\n\
         Sec-WebSocket-Version: 13\r\n\r\n"
    );
    stream
        .write_all(request.as_bytes())
        .await
        .map_err(|e| format!("failed to write websocket handshake: {e}"))?;
    stream
        .flush()
        .await
        .map_err(|e| format!("failed to flush websocket handshake: {e}"))?;

    let mut response = Vec::with_capacity(512);
    let mut chunk = [0u8; 512];
    let header_end = loop {
        let n = stream
            .read(&mut chunk)
            .await
            .map_err(|e| format!("failed reading websocket handshake: {e}"))?;
        if n == 0 {
            return Err("CDP closed connection during websocket handshake".to_string());
        }
        response.extend_from_slice(&chunk[..n]);
        if let Some(pos) = find_header_end(&response) {
            break pos;
        }
        if response.len() > MAX_HANDSHAKE_BYTES {
            return Err("websocket handshake response too large".to_string());
        }
    };

    let header_text = String::from_utf8_lossy(&response[..header_end]);
    let status_line = header_text.lines().next().unwrap_or_default();
    if !status_line.contains(" 101 ") {
        return Err(format!(
            "CDP websocket upgrade rejected: {}",
            status_line.trim()
        ));
    }

    let leftover = response[header_end + 4..].to_vec();
    let (read_half, write_half) = stream.into_split();
    Ok((
        WsReader {
            stream: read_half,
            buf: leftover,
        },
        WsWriter { stream: write_half },
    ))
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

impl WsWriter {
    pub(crate) async fn send_text(&mut self, text: &str) -> Result<(), String> {
        self.send_frame(0x1, text.as_bytes()).await
    }

    pub(crate) async fn send_pong(&mut self, payload: &[u8]) -> Result<(), String> {
        self.send_frame(0xA, payload).await
    }

    pub(crate) async fn send_close(&mut self) -> Result<(), String> {
        self.send_frame(0x8, &[]).await
    }

    async fn send_frame(&mut self, opcode: u8, payload: &[u8]) -> Result<(), String> {
        let mut mask = [0u8; 4];
        rand::rng().fill_bytes(&mut mask);

        let len = payload.len();
        let mut frame = Vec::with_capacity(len + 14);
        frame.push(0x80 | (opcode & 0x0F));
        if len <= 125 {
            frame.push(0x80 | (len as u8));
        } else if len <= 65_535 {
            frame.push(0x80 | 126);
            frame.extend_from_slice(&(len as u16).to_be_bytes());
        } else {
            frame.push(0x80 | 127);
            frame.extend_from_slice(&(len as u64).to_be_bytes());
        }
        frame.extend_from_slice(&mask);
        for (i, b) in payload.iter().enumerate() {
            frame.push(b ^ mask[i & 3]);
        }

        self.stream
            .write_all(&frame)
            .await
            .map_err(|e| format!("websocket write failed: {e}"))?;
        self.stream
            .flush()
            .await
            .map_err(|e| format!("websocket flush failed: {e}"))?;
        Ok(())
    }
}

impl WsReader {
    /// Read the next complete text message, ping, or close frame (handles fragmented messages).
    pub(crate) async fn next_message(&mut self) -> Result<WsIncoming, String> {
        let mut fragmented: Option<Vec<u8>> = None;

        loop {
            let (fin, opcode, payload) = self.read_frame().await?;
            match opcode {
                0x8 => return Ok(WsIncoming::Close),
                0x9 => return Ok(WsIncoming::Ping(payload)),
                0xA => {
                    // Pong: ignore and keep reading.
                    continue;
                }
                0x1 | 0x2 => {
                    if fin {
                        let text = String::from_utf8(payload)
                            .map_err(|e| format!("invalid UTF-8 in websocket frame: {e}"))?;
                        return Ok(WsIncoming::Text(text));
                    }
                    fragmented = Some(payload);
                }
                0x0 => {
                    let Some(acc) = fragmented.as_mut() else {
                        return Err("unexpected websocket continuation frame".to_string());
                    };
                    if acc.len().saturating_add(payload.len()) > MAX_MESSAGE_BYTES {
                        return Err("websocket message exceeded size limit".to_string());
                    }
                    acc.extend_from_slice(&payload);
                    if fin {
                        let bytes = fragmented.take().unwrap_or_default();
                        let text = String::from_utf8(bytes)
                            .map_err(|e| format!("invalid UTF-8 in fragmented frame: {e}"))?;
                        return Ok(WsIncoming::Text(text));
                    }
                }
                other => {
                    return Err(format!("unsupported websocket opcode 0x{other:x}"));
                }
            }
        }
    }

    async fn read_frame(&mut self) -> Result<(bool, u8, Vec<u8>), String> {
        let header = self.read_exact_bytes(2).await?;
        let fin = (header[0] & 0x80) != 0;
        let opcode = header[0] & 0x0F;
        let masked = (header[1] & 0x80) != 0;
        let len7 = (header[1] & 0x7F) as u64;

        let payload_len: usize = match len7 {
            0..=125 => len7 as usize,
            126 => {
                let ext = self.read_exact_bytes(2).await?;
                u16::from_be_bytes([ext[0], ext[1]]) as usize
            }
            127 => {
                let ext = self.read_exact_bytes(8).await?;
                let raw = u64::from_be_bytes([
                    ext[0], ext[1], ext[2], ext[3], ext[4], ext[5], ext[6], ext[7],
                ]);
                usize::try_from(raw).map_err(|_| "websocket frame length overflow".to_string())?
            }
            _ => unreachable!(),
        };

        if payload_len > MAX_MESSAGE_BYTES {
            return Err(format!(
                "websocket frame too large ({payload_len} bytes > {MAX_MESSAGE_BYTES})"
            ));
        }

        let mask = if masked {
            let m = self.read_exact_bytes(4).await?;
            Some([m[0], m[1], m[2], m[3]])
        } else {
            None
        };

        let mut payload = self.read_exact_bytes(payload_len).await?;
        if let Some(m) = mask {
            for (i, b) in payload.iter_mut().enumerate() {
                *b ^= m[i & 3];
            }
        }
        Ok((fin, opcode, payload))
    }

    async fn read_exact_bytes(&mut self, n: usize) -> Result<Vec<u8>, String> {
        if n == 0 {
            return Ok(Vec::new());
        }
        let mut out = Vec::with_capacity(n);
        if !self.buf.is_empty() {
            let take = n.min(self.buf.len());
            out.extend_from_slice(&self.buf[..take]);
            self.buf.drain(..take);
        }
        if out.len() < n {
            let start = out.len();
            out.resize(n, 0);
            self.stream
                .read_exact(&mut out[start..])
                .await
                .map_err(|e| format!("websocket read failed: {e}"))?;
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

    fn encode_server_frame(fin: bool, opcode: u8, payload: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        out.push(if fin { 0x80 } else { 0x00 } | (opcode & 0x0F));
        let len = payload.len();
        if len <= 125 {
            out.push(len as u8);
        } else if len <= 65_535 {
            out.push(126);
            out.extend_from_slice(&(len as u16).to_be_bytes());
        } else {
            out.push(127);
            out.extend_from_slice(&(len as u64).to_be_bytes());
        }
        out.extend_from_slice(payload);
        out
    }

    #[tokio::test]
    async fn roundtrips_text_fragmented_and_large_frames() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut req = vec![0u8; 1024];
            let n = sock.read(&mut req).await.unwrap();
            let req_str = String::from_utf8_lossy(&req[..n]);
            assert!(req_str.starts_with("GET /devtools/page/1 HTTP/1.1\r\n"));
            let resp = "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\r\n";
            sock.write_all(resp.as_bytes()).await.unwrap();

            // Read one masked client frame and verify unmasking.
            let mut hdr = [0u8; 2];
            sock.read_exact(&mut hdr).await.unwrap();
            assert_eq!(hdr[0], 0x81);
            assert_eq!(hdr[1] & 0x80, 0x80);
            let len = (hdr[1] & 0x7F) as usize;
            let mut mask = [0u8; 4];
            sock.read_exact(&mut mask).await.unwrap();
            let mut body = vec![0u8; len];
            sock.read_exact(&mut body).await.unwrap();
            for (i, b) in body.iter_mut().enumerate() {
                *b ^= mask[i & 3];
            }
            assert_eq!(String::from_utf8(body).unwrap(), r#"{"id":1}"#);

            // Send a fragmented message followed by a >65KB message and a close frame.
            sock.write_all(&encode_server_frame(false, 0x1, b"hello "))
                .await
                .unwrap();
            sock.write_all(&encode_server_frame(true, 0x0, b"world"))
                .await
                .unwrap();
            let big = "x".repeat(70_000);
            sock.write_all(&encode_server_frame(true, 0x1, big.as_bytes()))
                .await
                .unwrap();
            sock.write_all(&encode_server_frame(true, 0x8, &[]))
                .await
                .unwrap();
        });

        let url = format!("ws://{addr}/devtools/page/1");
        let (mut reader, mut writer) = connect(&url).await.unwrap();
        writer.send_text(r#"{"id":1}"#).await.unwrap();

        assert_eq!(
            reader.next_message().await.unwrap(),
            WsIncoming::Text("hello world".to_string())
        );
        let big_msg = reader.next_message().await.unwrap();
        assert_eq!(big_msg, WsIncoming::Text("x".repeat(70_000)));
        assert_eq!(reader.next_message().await.unwrap(), WsIncoming::Close);

        server.await.unwrap();
    }

    #[tokio::test]
    async fn rejects_non_ws_scheme() {
        let err = connect("https://127.0.0.1:9222/json").await.err().unwrap();
        assert!(err.contains("unsupported websocket scheme"));
    }
}
