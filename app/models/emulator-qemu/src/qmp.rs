use serde_json::{Value, json};
use std::io;
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;
use thiserror::Error;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader, ReadBuf};
use tokio::time::{Instant, sleep, timeout};

#[derive(Debug, Clone)]
pub enum QmpEndpoint {
    #[cfg(unix)]
    Unix(std::path::PathBuf),
    #[cfg(not(unix))]
    Tcp(std::net::SocketAddr),
}

#[derive(Debug, Error)]
pub enum QmpError {
    #[error("QMP I/O error: {0}")]
    Io(#[from] io::Error),
    #[error("QMP sent invalid JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("QMP connection closed unexpectedly")]
    Closed,
    #[error("QMP timed out after {0:?}")]
    Timeout(Duration),
    #[error("QMP protocol error: {0}")]
    Protocol(String),
    #[error("QMP command failed ({class}): {description}")]
    Command { class: String, description: String },
    #[error("invalid QMP endpoint: {0}")]
    InvalidEndpoint(String),
}

impl QmpEndpoint {
    /// Returns the argument for QEMU's `-qmp` option.
    pub fn qemu_spec(&self) -> Result<String, QmpError> {
        match self {
            #[cfg(unix)]
            Self::Unix(path) => {
                let text = path.to_str().ok_or_else(|| {
                    QmpError::InvalidEndpoint("QMP socket path is not valid UTF-8".to_owned())
                })?;
                if text.contains(',') {
                    return Err(QmpError::InvalidEndpoint(
                        "QMP socket path must not contain a comma".to_owned(),
                    ));
                }
                if text.len() > 100 {
                    return Err(QmpError::InvalidEndpoint(format!(
                        "QMP socket path is too long for a Unix socket ({} bytes): {text}",
                        text.len()
                    )));
                }
                Ok(format!("unix:{text},server=on,wait=off"))
            }
            #[cfg(not(unix))]
            Self::Tcp(address) => Ok(format!("tcp:{address},server=on,wait=off")),
        }
    }

    #[must_use]
    pub fn describe(&self) -> String {
        match self {
            #[cfg(unix)]
            Self::Unix(path) => path.display().to_string(),
            #[cfg(not(unix))]
            Self::Tcp(address) => address.to_string(),
        }
    }

    pub fn cleanup(&self) {
        #[cfg(unix)]
        {
            let Self::Unix(path) = self;
            let _ = std::fs::remove_file(path);
        }
        #[cfg(not(unix))]
        {
            let Self::Tcp(_) = self;
        }
    }
}

enum QmpSocket {
    #[cfg(unix)]
    Unix(tokio::net::UnixStream),
    #[cfg(not(unix))]
    Tcp(tokio::net::TcpStream),
}

impl AsyncRead for QmpSocket {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        match self.get_mut() {
            #[cfg(unix)]
            Self::Unix(stream) => Pin::new(stream).poll_read(cx, buf),
            #[cfg(not(unix))]
            Self::Tcp(stream) => Pin::new(stream).poll_read(cx, buf),
        }
    }
}

impl AsyncWrite for QmpSocket {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        match self.get_mut() {
            #[cfg(unix)]
            Self::Unix(stream) => Pin::new(stream).poll_write(cx, buf),
            #[cfg(not(unix))]
            Self::Tcp(stream) => Pin::new(stream).poll_write(cx, buf),
        }
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            #[cfg(unix)]
            Self::Unix(stream) => Pin::new(stream).poll_flush(cx),
            #[cfg(not(unix))]
            Self::Tcp(stream) => Pin::new(stream).poll_flush(cx),
        }
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            #[cfg(unix)]
            Self::Unix(stream) => Pin::new(stream).poll_shutdown(cx),
            #[cfg(not(unix))]
            Self::Tcp(stream) => Pin::new(stream).poll_shutdown(cx),
        }
    }
}

async fn open_socket(endpoint: &QmpEndpoint) -> Result<QmpSocket, QmpError> {
    match endpoint {
        #[cfg(unix)]
        QmpEndpoint::Unix(path) => tokio::net::UnixStream::connect(path)
            .await
            .map(QmpSocket::Unix)
            .map_err(QmpError::Io),
        #[cfg(not(unix))]
        QmpEndpoint::Tcp(address) => tokio::net::TcpStream::connect(address)
            .await
            .map(QmpSocket::Tcp)
            .map_err(QmpError::Io),
    }
}

pub struct QmpClient {
    reader: BufReader<tokio::io::ReadHalf<QmpSocket>>,
    writer: tokio::io::WriteHalf<QmpSocket>,
    next_id: u64,
}

impl QmpClient {
    /// Connect and negotiate QMP capabilities, retrying until `connect_timeout`.
    pub async fn connect(
        endpoint: &QmpEndpoint,
        connect_timeout: Duration,
    ) -> Result<Self, QmpError> {
        let deadline = Instant::now() + connect_timeout;
        loop {
            let error = match open_socket(endpoint).await {
                Ok(socket) => {
                    let (reader, writer) = tokio::io::split(socket);
                    let mut client = Self {
                        reader: BufReader::new(reader),
                        writer,
                        next_id: 1,
                    };
                    match client.handshake(connect_timeout).await {
                        Ok(()) => return Ok(client),
                        Err(err) => err,
                    }
                }
                Err(err) => err,
            };

            if Instant::now() >= deadline {
                return Err(error);
            }
            sleep(Duration::from_millis(50)).await;
        }
    }

    async fn handshake(&mut self, read_timeout: Duration) -> Result<(), QmpError> {
        for _ in 0..16 {
            let value = self.read_json(read_timeout).await?;
            if value.get("QMP").is_some() {
                self.execute("qmp_capabilities", None, read_timeout).await?;
                return Ok(());
            }
            if value.get("event").is_some() {
                continue;
            }
            return Err(QmpError::Protocol(format!(
                "expected QMP greeting, received: {value}"
            )));
        }
        Err(QmpError::Protocol(
            "too many events before QMP greeting".to_owned(),
        ))
    }

    pub async fn execute(
        &mut self,
        command: &str,
        arguments: Option<Value>,
        read_timeout: Duration,
    ) -> Result<Value, QmpError> {
        let id = format!("bd-{}", self.next_id);
        self.next_id += 1;

        let mut request = json!({ "execute": command, "id": id });
        if let Some(arguments) = arguments {
            request["arguments"] = arguments;
        }
        let mut line = serde_json::to_string(&request)?;
        line.push('\n');
        self.writer.write_all(line.as_bytes()).await?;
        self.writer.flush().await?;

        loop {
            let value = self.read_json(read_timeout).await?;
            if value.get("event").is_some() {
                continue;
            }
            if let Some(response_id) = value.get("id")
                && response_id.as_str() != Some(id.as_str())
            {
                continue;
            }
            if let Some(error) = value.get("error") {
                let class = error
                    .get("class")
                    .and_then(Value::as_str)
                    .unwrap_or("Unknown")
                    .to_owned();
                let description = error
                    .get("desc")
                    .and_then(Value::as_str)
                    .unwrap_or("no description")
                    .to_owned();
                return Err(QmpError::Command { class, description });
            }
            return Ok(value.get("return").cloned().unwrap_or(Value::Null));
        }
    }

    async fn read_json(&mut self, read_timeout: Duration) -> Result<Value, QmpError> {
        let mut line = String::new();
        let bytes = timeout(read_timeout, self.reader.read_line(&mut line))
            .await
            .map_err(|_| QmpError::Timeout(read_timeout))??;
        if bytes == 0 {
            return Err(QmpError::Closed);
        }
        serde_json::from_str(line.trim()).map_err(QmpError::Json)
    }

    pub async fn query_status(&mut self, read_timeout: Duration) -> Result<String, QmpError> {
        let value = self.execute("query-status", None, read_timeout).await?;
        Ok(value
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_owned())
    }

    /// Ask QEMU to exit. A closed socket after `quit` is treated as success.
    pub async fn quit(&mut self, read_timeout: Duration) -> Result<(), QmpError> {
        match self.execute("quit", None, read_timeout).await {
            Ok(_) | Err(QmpError::Closed) => Ok(()),
            Err(err) => Err(err),
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    fn socket_path() -> PathBuf {
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!("bd-qmp-{}-{id}.sock", std::process::id()))
    }

    #[tokio::test]
    async fn handshake_query_and_quit_against_fake_server() {
        let path = socket_path();
        let _ = std::fs::remove_file(&path);
        let listener = tokio::net::UnixListener::bind(&path).expect("bind test socket");

        let server = tokio::spawn(async move {
            let (socket, _) = listener.accept().await.expect("accept");
            let mut socket = socket;
            socket
                .write_all(b"{\"QMP\":{\"version\":{},\"capabilities\":[]}}\n")
                .await
                .expect("greeting");
            let mut reader = BufReader::new(socket);
            let mut line = String::new();
            loop {
                line.clear();
                if reader.read_line(&mut line).await.expect("read") == 0 {
                    break;
                }
                let request: Value = serde_json::from_str(line.trim()).expect("request json");
                let command = request["execute"].as_str().expect("command");
                let id = request["id"].clone();
                let response = match command {
                    "query-status" => json!({"return": {"status": "running"}, "id": id}),
                    "qmp_capabilities" | "quit" => json!({"return": {}, "id": id}),
                    _ => {
                        json!({"error": {"class": "CommandNotFound", "desc": "unknown"}, "id": id})
                    }
                };
                let mut out = serde_json::to_string(&response).expect("response json");
                out.push('\n');
                reader
                    .get_mut()
                    .write_all(out.as_bytes())
                    .await
                    .expect("write response");
                if command == "quit" {
                    break;
                }
            }
        });

        let mut client =
            QmpClient::connect(&QmpEndpoint::Unix(path.clone()), Duration::from_secs(2))
                .await
                .expect("connect");
        assert_eq!(
            client
                .query_status(Duration::from_secs(2))
                .await
                .expect("status"),
            "running"
        );
        client.quit(Duration::from_secs(2)).await.expect("quit");
        server.await.expect("server");
        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    async fn reports_qmp_command_errors() {
        let path = socket_path();
        let _ = std::fs::remove_file(&path);
        let listener = tokio::net::UnixListener::bind(&path).expect("bind test socket");

        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.expect("accept");
            socket
                .write_all(b"{\"QMP\":{\"version\":{},\"capabilities\":[]}}\n")
                .await
                .expect("greeting");
            let mut reader = BufReader::new(socket);
            let mut line = String::new();
            for index in 0..2 {
                line.clear();
                assert!(reader.read_line(&mut line).await.expect("read") > 0);
                let request: Value = serde_json::from_str(line.trim()).expect("json");
                let command = request["execute"].as_str().expect("command");
                let id = request["id"].clone();
                let response = if index == 0 {
                    json!({"return": {}, "id": id})
                } else {
                    json!({"error": {"class": "GenericError", "desc": "nope"}, "id": id})
                };
                let mut out = serde_json::to_string(&response).expect("json");
                out.push('\n');
                reader
                    .get_mut()
                    .write_all(out.as_bytes())
                    .await
                    .expect("write");
                if command == "explode" {
                    break;
                }
            }
        });

        let mut client =
            QmpClient::connect(&QmpEndpoint::Unix(path.clone()), Duration::from_secs(2))
                .await
                .expect("connect");
        let error = client
            .execute("explode", None, Duration::from_secs(2))
            .await
            .expect_err("must fail");
        assert!(matches!(error, QmpError::Command { .. }));
        server.await.expect("server");
        let _ = std::fs::remove_file(path);
    }
}
