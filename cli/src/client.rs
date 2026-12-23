//! A blocking client for the BeastQuest control socket (docs/CONTROL-PROTOCOL.md).

use grimlite_bot::home_path::HomeDisplay;
use grimlite_bot::control::protocol::PROTOCOL_VERSION;
use grimlite_bot::control::{LAST_ERROR_NAME, SOCKET_NAME, SOCKET_PATH_MAX, TOKEN_NAME, default_control_dir};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

#[cfg(unix)]
use std::os::fd::AsRawFd;
#[cfg(unix)]
use std::os::unix::net::UnixStream;

/// Extra time a reply may take past the request's own timeout (the server answers a timeout
/// itself; this only guards against a server that went silent).
const REPLY_MARGIN: Duration = Duration::from_secs(5);

/// Why a call didn't produce an answer. Each maps to one exit code (see `main`).
#[derive(Debug)]
pub enum ClientError {
    /// No app listening: not running, or AI Control is off.
    NotRunning(String),
    /// Connected, but the connection failed or the server said `bye`.
    Connection(String),
    /// The server answered the request with an error.
    Command { code: String, message: String },
}

impl std::fmt::Display for ClientError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotRunning(why) => write!(
                f,
                "BeastQuest isn't running, or AI Control is off (Settings > AI Control). ({why})"
            ),
            Self::Connection(why) => write!(f, "lost the connection to BeastQuest: {why}"),
            Self::Command { code, message } => write!(f, "{code}: {message}"),
        }
    }
}

/// The control folder is a real folder of this user that no one else can write to. A folder
/// that is not there yet is left to the connection to report.
#[cfg(unix)]
fn check_control_dir(dir: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::MetadataExt;
    let m = match std::fs::symlink_metadata(dir) {
        Ok(m) => m,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    // SAFETY: geteuid has no preconditions and cannot fail.
    if !m.is_dir() || m.uid() != unsafe { libc::geteuid() } || m.mode() & 0o022 != 0 {
        return Err(std::io::Error::other(format!("{} is not a private folder of this user", dir.shown())));
    }
    Ok(())
}

/// Reads the key from a plain file of this user, never through a link.
#[cfg(unix)]
fn read_key(path: &Path) -> std::io::Result<String> {
    use std::io::Read;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let m = file.metadata()?;
    // SAFETY: geteuid has no preconditions and cannot fail.
    if !m.is_file() || m.uid() != unsafe { libc::geteuid() } || m.nlink() != 1 {
        return Err(std::io::Error::other("it is not a plain file of this user"));
    }
    let mut key = String::new();
    file.take(4096).read_to_string(&mut key)?;
    Ok(key)
}

#[cfg(all(unix, not(target_os = "linux")))]
fn peer_uid(stream: &UnixStream) -> Option<libc::uid_t> {
    let mut uid: libc::uid_t = 0;
    let mut gid: libc::gid_t = 0;
    // SAFETY: getpeereid only writes the two out-parameters.
    let rc = unsafe { libc::getpeereid(stream.as_raw_fd(), &mut uid, &mut gid) };
    (rc == 0).then_some(uid)
}

#[cfg(target_os = "linux")]
fn peer_uid(stream: &UnixStream) -> Option<libc::uid_t> {
    // SAFETY: getsockopt writes at most `len` bytes into a zeroed ucred.
    let mut cred: libc::ucred = unsafe { std::mem::zeroed() };
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    let rc = unsafe {
        libc::getsockopt(stream.as_raw_fd(), libc::SOL_SOCKET, libc::SO_PEERCRED, (&mut cred as *mut libc::ucred).cast(), &mut len)
    };
    (rc == 0).then_some(cred.uid)
}

pub struct Client {
    #[cfg(unix)]
    reader: BufReader<UnixStream>,
    #[cfg(unix)]
    writer: UnixStream,
    next_id: u64,
    /// What the server said about this connection in its `hello`.
    pub hello: Value,
    /// Frames that arrived while waiting for an answer (events, stop), oldest first.
    pub side_frames: Vec<Value>,
}

pub fn control_dir() -> PathBuf {
    default_control_dir()
}

impl Client {
    /// Connects to the running app and says hello with the token it wrote. A connection
    /// through the socket path is always an agent; the app decides that, not the client.
    #[cfg(unix)]
    pub fn connect(client: &str) -> Result<Self, ClientError> {
        let dir = control_dir();
        let socket = dir.join(SOCKET_NAME);
        let len = socket.as_os_str().len();
        if len > SOCKET_PATH_MAX {
            return Err(ClientError::NotRunning(format!(
                "the control socket path is too long ({len} bytes; the system limit is {SOCKET_PATH_MAX}): {}",
                socket.shown()
            )));
        }
        // The key goes only to a socket in a folder that is ours alone, run by this user.
        check_control_dir(&dir).map_err(|why| ClientError::NotRunning(why.to_string()))?;
        let stream = match UnixStream::connect(&socket) {
            Ok(s) => s,
            Err(e) => {
                // The app leaves the reason it could not start here; say it in full.
                if let Ok(why) = std::fs::read_to_string(dir.join(LAST_ERROR_NAME)) {
                    let why = why.trim();
                    if !why.is_empty() {
                        return Err(ClientError::NotRunning(format!("AI Control could not start: {why}")));
                    }
                }
                return Err(match e.kind() {
                    ErrorKind::NotFound | ErrorKind::ConnectionRefused => {
                        ClientError::NotRunning(format!("no socket at {}", socket.shown()))
                    }
                    _ => ClientError::NotRunning(format!("{}: {e}", socket.shown())),
                });
            }
        };
        // SAFETY: geteuid has no preconditions and cannot fail.
        if peer_uid(&stream) != Some(unsafe { libc::geteuid() }) {
            return Err(ClientError::NotRunning("the control socket is run by another user".into()));
        }
        let token = read_key(&dir.join(TOKEN_NAME))
            .map_err(|e| ClientError::NotRunning(format!("can't read the key file: {e}")))?;
        let writer = stream
            .try_clone()
            .map_err(|e| ClientError::Connection(e.to_string()))?;
        let mut me = Self {
            reader: BufReader::new(stream),
            writer,
            next_id: 1,
            hello: Value::Null,
            side_frames: Vec::new(),
        };
        me.send(&json!({
            "t": "hello",
            "protocol": PROTOCOL_VERSION,
            "client": client,
            "role": "agent",
            "token": token.trim(),
        }))?;
        let reply = me.read_frame(Some(Duration::from_secs(10)))?;
        match reply["t"].as_str() {
            Some("hello") => {
                me.hello = reply;
                Ok(me)
            }
            Some("bye") => Err(bye_error(&reply)),
            _ => Err(ClientError::Connection(format!("unexpected first frame: {reply}"))),
        }
    }

    #[cfg(not(unix))]
    pub fn connect(_client: &str) -> Result<Self, ClientError> {
        Err(ClientError::NotRunning(
            "the control server is only on macOS and Linux".into(),
        ))
    }

    /// Sends one request and waits for its answer. Events and other frames that arrive
    /// meanwhile go to `side_frames`.
    pub fn call(
        &mut self,
        op: &str,
        params: Value,
        tab: Option<u64>,
        timeout_ms: Option<u64>,
    ) -> Result<Value, ClientError> {
        let id = self.next_id;
        self.next_id += 1;
        let mut req = json!({"t": "req", "id": id, "op": op, "params": params});
        if let Some(tab) = tab {
            req["tab"] = json!(tab);
        }
        if let Some(ms) = timeout_ms {
            req["timeout_ms"] = json!(ms);
        }
        self.send(&req)?;
        let wait = Duration::from_millis(timeout_ms.unwrap_or_else(|| default_timeout(op)))
            + REPLY_MARGIN;
        loop {
            let frame = self.read_frame(Some(wait))?;
            match frame["t"].as_str() {
                Some("res") if frame["id"].as_u64() == Some(id) => {
                    return if frame["ok"].as_bool() == Some(true) {
                        Ok(frame["value"].clone())
                    } else {
                        Err(ClientError::Command {
                            code: frame["error"]["code"].as_str().unwrap_or("internal").into(),
                            message: frame["error"]["message"]
                                .as_str()
                                .unwrap_or("no message")
                                .into(),
                        })
                    };
                }
                Some("bye") => return Err(bye_error(&frame)),
                Some("ping") => self.send(&json!({"t": "pong", "id": frame["id"]}))?,
                _ => self.side_frames.push(frame),
            }
        }
    }

    /// The next frame, waiting at most `wait` (forever when `None`). `Ok(None)` style end of
    /// stream is an error: the server closed the connection.
    #[cfg(unix)]
    pub fn read_frame(&mut self, wait: Option<Duration>) -> Result<Value, ClientError> {
        self.reader
            .get_ref()
            .set_read_timeout(wait)
            .map_err(|e| ClientError::Connection(e.to_string()))?;
        let mut line = String::new();
        loop {
            line.clear();
            match self.reader.read_line(&mut line) {
                Ok(0) => return Err(ClientError::Connection("BeastQuest closed the connection".into())),
                Ok(_) => {}
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                    return Err(ClientError::Connection("BeastQuest did not answer in time".into()));
                }
                Err(e) => return Err(ClientError::Connection(e.to_string())),
            }
            let text = line.trim_end();
            if text.is_empty() {
                continue;
            }
            return serde_json::from_str(text)
                .map_err(|e| ClientError::Connection(format!("bad frame from BeastQuest: {e}")));
        }
    }

    #[cfg(not(unix))]
    pub fn read_frame(&mut self, _wait: Option<Duration>) -> Result<Value, ClientError> {
        Err(ClientError::Connection("unsupported platform".into()))
    }

    #[cfg(unix)]
    fn send(&mut self, frame: &Value) -> Result<(), ClientError> {
        let mut line = frame.to_string();
        line.push('\n');
        self.writer
            .write_all(line.as_bytes())
            .and_then(|()| self.writer.flush())
            .map_err(|e| ClientError::Connection(e.to_string()))
    }

    #[cfg(not(unix))]
    fn send(&mut self, _frame: &Value) -> Result<(), ClientError> {
        Err(ClientError::Connection("unsupported platform".into()))
    }

    /// Says goodbye (best effort).
    pub fn close(mut self) {
        let _ = self.send(&json!({"t": "bye", "code": "done", "message": "client finished"}));
    }
}

fn bye_error(frame: &Value) -> ClientError {
    let code = frame["code"].as_str().unwrap_or("bye");
    let message = frame["message"].as_str().unwrap_or("");
    match code {
        "server_stopping" => ClientError::NotRunning(format!("{code}: {message}")),
        _ => ClientError::Connection(format!("{code}: {message}")),
    }
}

fn default_timeout(op: &str) -> u64 {
    grimlite_bot::control::catalogue::find(op)
        .map_or(grimlite_bot::control::protocol::DEFAULT_TIMEOUT_MS, |c| c.default_timeout_ms)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};

    #[test]
    fn the_key_is_read_only_from_a_private_folder_and_a_plain_file() {
        let dir = std::env::temp_dir().join(format!("bq-cli-key-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        check_control_dir(&dir).unwrap();
        let key = dir.join("key");
        std::fs::write(&key, "k").unwrap();
        assert_eq!(read_key(&key).unwrap(), "k");
        let link = dir.join("link");
        symlink(&key, &link).unwrap();
        assert!(read_key(&link).is_err(), "a linked key file");
        let second = dir.join("second");
        std::fs::hard_link(&key, &second).unwrap();
        assert!(read_key(&key).is_err(), "a key file with a second name");
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o777)).unwrap();
        assert!(check_control_dir(&dir).is_err(), "a folder others can write to");
        let linked = dir.with_extension("link");
        symlink(&dir, &linked).unwrap();
        assert!(check_control_dir(&linked).is_err(), "a linked folder");
        let (a, _b) = UnixStream::pair().unwrap();
        // SAFETY: geteuid has no preconditions and cannot fail.
        assert_eq!(peer_uid(&a), Some(unsafe { libc::geteuid() }));
        std::fs::remove_file(&linked).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
