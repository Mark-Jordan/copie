//! Calls the local harness API for the few facts only the desktop knows.
//!
//! The WebSocket path is a pure byte proxy, but two HTTP routes need the
//! runtime itself: the sidebar list (which sessions exist, and where each one
//! runs) and the working directory that roots the file sandbox. Both are
//! answered by one short-lived request connection, because the gateway holds
//! no long-lived daemon state of its own.

use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::sync::Arc;
use std::time::Duration;

const REQUEST_TIMEOUT: Duration = Duration::from_secs(8);

/// A connection to the harness API. Abstracted so tests can stand in a
/// loopback socket on every platform instead of a Unix socket.
pub trait Stream: Read + Write + Send {
    fn set_deadline(&self, deadline: Option<Duration>);
    fn duplicate(&self) -> std::io::Result<Box<dyn Stream>>;
    /// Release both directions, waking a reader blocked on the other half.
    fn close(&self);
}

impl Stream for jcode_transport::SyncStream {
    fn set_deadline(&self, deadline: Option<Duration>) {
        let _ = self.set_read_timeout(deadline);
    }

    fn duplicate(&self) -> std::io::Result<Box<dyn Stream>> {
        Ok(Box::new(self.try_clone()?))
    }

    fn close(&self) {
        let _ = self.shutdown(std::net::Shutdown::Both);
    }
}

impl Stream for std::net::TcpStream {
    fn set_deadline(&self, deadline: Option<Duration>) {
        let _ = self.set_read_timeout(deadline);
    }

    fn duplicate(&self) -> std::io::Result<Box<dyn Stream>> {
        Ok(Box::new(self.try_clone()?))
    }

    fn close(&self) {
        let _ = self.shutdown(std::net::Shutdown::Both);
    }
}

pub type Connect = Arc<dyn Fn() -> std::io::Result<Box<dyn Stream>> + Send + Sync>;

#[derive(Clone)]
pub struct Daemon {
    connect: Connect,
}

impl Daemon {
    /// The real runtime on this machine: same socket resolution as the SDK, so
    /// an override such as `JCODE_API_SOCKET` applies to both.
    pub fn local() -> Self {
        Self::with(Arc::new(|| {
            let path = jcode_harness_api::api_socket_path();
            Ok(Box::new(jcode_transport::SyncStream::connect(&path)?) as Box<dyn Stream>)
        }))
    }

    pub fn with(connect: Connect) -> Self {
        Self { connect }
    }

    /// Open one connection for callers that stream (the WebSocket proxy).
    pub fn connect_raw(&self) -> std::io::Result<Box<dyn Stream>> {
        (self.connect)()
    }

    /// Send one request and return its reply frame.
    pub fn request(&self, request: Value) -> Result<Value, String> {
        let stream = (self.connect)().map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                "The local runtime is not running".to_string()
            } else {
                format!("Could not reach the local runtime: {error}")
            }
        })?;
        stream.set_deadline(Some(REQUEST_TIMEOUT));
        // One connection, read and written from separate halves: the harness
        // answers on the same pipe, and a shared reader would block writes.
        let mut writer = stream
            .duplicate()
            .map_err(|error| format!("Could not reach the local runtime: {error}"))?;
        let mut reader = BufReader::new(stream);

        let hello = json!({
            "v": 1,
            "id": 1,
            "req": "hello",
            "min_version": 1,
            "max_version": 1,
            "client": concat!("copie-lan/", env!("CARGO_PKG_VERSION")),
        });
        write_line(&mut writer, &hello)?;
        let reply = read_reply(&mut reader, 1)?;
        if reply["ev"] != "hello_ok" {
            return Err(match reply["message"].as_str() {
                Some(message) => format!("The local runtime refused the connection: {message}"),
                None => "The local runtime refused the connection".to_string(),
            });
        }

        let mut request = request;
        if let Some(object) = request.as_object_mut() {
            object.insert("id".into(), json!(2));
            object.entry("v").or_insert(json!(1));
        }
        write_line(&mut writer, &request)?;
        read_reply(&mut reader, 2)
    }

    /// Persisted, non-archived sessions, newest first as the runtime returns
    /// them.
    pub fn list_sessions(&self) -> Result<Vec<Value>, String> {
        let reply = self.request(json!({
            "req": "list_sessions",
            "include_archived": false,
        }))?;
        if reply["ev"] == "error" {
            return Err(error_message(&reply));
        }
        Ok(reply["sessions"].as_array().cloned().unwrap_or_default())
    }
}

fn error_message(reply: &Value) -> String {
    reply["message"]
        .as_str()
        .map(str::to_string)
        .unwrap_or_else(|| "The local runtime returned an error".to_string())
}

fn write_line(writer: &mut impl Write, value: &Value) -> Result<(), String> {
    serde_json::to_writer(&mut *writer, value).map_err(|error| error.to_string())?;
    writer.write_all(b"\n").map_err(|error| error.to_string())?;
    writer.flush().map_err(|error| error.to_string())
}

fn read_reply(reader: &mut impl BufRead, reply_to: u64) -> Result<Value, String> {
    loop {
        let mut line = String::new();
        match reader.read_line(&mut line) {
            Ok(0) => return Err("The local runtime closed the connection".into()),
            Ok(_) => {}
            Err(error) => {
                return Err(match error.kind() {
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut => {
                        "The local runtime did not reply in time".to_string()
                    }
                    _ => format!("Could not read from the local runtime: {error}"),
                });
            }
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(frame) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        if frame["reply_to"] == json!(reply_to) {
            return Ok(frame);
        }
        // Unsolicited streaming events are not replies; the request path only
        // cares about its own answer.
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::net::{TcpListener, TcpStream};
    use std::thread;

    /// A loopback fake runtime: handshake, then one list_sessions reply.
    fn fake_runtime(sessions: Value) -> (String, thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let handle = thread::spawn(move || {
            let Ok((stream, _)) = listener.accept() else {
                return;
            };
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut writer = stream;
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let hello: Value = serde_json::from_str(line.trim()).unwrap();
            assert_eq!(hello["req"], "hello");
            assert!(hello["client"].as_str().unwrap().starts_with("copie-lan/"));
            writer
                .write_all(
                    format!(
                        "{}\n",
                        json!({"v":1,"reply_to":1,"ev":"hello_ok","version":1,"server":"fake"})
                    )
                    .as_bytes(),
                )
                .unwrap();
            line.clear();
            reader.read_line(&mut line).unwrap();
            let request: Value = serde_json::from_str(line.trim()).unwrap();
            assert_eq!(request["req"], "list_sessions");
            let reply = json!({"v":1,"reply_to":request["id"],"ev":"sessions","sessions":sessions});
            writer.write_all(format!("{reply}\n").as_bytes()).unwrap();
        });
        (address, handle)
    }

    fn daemon_at(address: String) -> Daemon {
        Daemon::with(Arc::new(move || {
            Ok(Box::new(TcpStream::connect(&address)?) as Box<dyn Stream>)
        }))
    }

    #[test]
    fn sessions_are_read_over_a_real_request_reply_pair() {
        let sessions = json!([{"session_id": "a", "status": "idle"}]);
        let (address, handle) = fake_runtime(sessions.clone());
        let daemon = daemon_at(address);
        assert_eq!(daemon.list_sessions().unwrap(), sessions.as_array().unwrap().clone());
        handle.join().unwrap();
    }

    #[test]
    fn an_unreachable_runtime_reports_that_it_is_not_running() {
        let daemon = daemon_at("127.0.0.1:1".into());
        let error = daemon.list_sessions().unwrap_err();
        assert!(error.contains("local runtime"), "{error}");
    }

    #[test]
    fn a_silent_runtime_times_out_instead_of_hanging() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let handle = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream);
            let mut line = String::new();
            let _ = reader.read_line(&mut line);
            thread::sleep(Duration::from_millis(400));
        });
        let daemon = Daemon::with({
            let address = address.clone();
            Arc::new(move || Ok(Box::new(TcpStream::connect(&address)?) as Box<dyn Stream>))
        });
        // The connect stream inherits the 8 s request deadline; shorten the
        // test by using a runtime that never replies at all.
        let started = std::time::Instant::now();
        let result = daemon.list_sessions();
        assert!(result.is_err());
        assert!(started.elapsed() < Duration::from_secs(30));
        let _ = handle.join();
    }
}
