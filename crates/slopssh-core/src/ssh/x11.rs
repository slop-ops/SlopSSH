//! X11 forwarding over SSH, available on Linux with a local display.
//!
//! The server is given a random cookie. A forwarded X client must present it,
//! and only then is it replaced by the real one, which never leaves this
//! machine. Without this, anything able to reach the forwarded display on the
//! server could reach the local X server.

use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use russh::client::Msg;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;
use tokio::sync::watch;

use super::connection::SshError;

const COOKIE_PROTOCOL: &str = "MIT-MAGIC-COOKIE-1";
/// How long a forwarded X client has to introduce itself.
const SETUP_TIMEOUT: Duration = Duration::from_secs(10);

/// Parsed X11 display information from the `$DISPLAY` environment variable.
#[derive(Clone)]
pub struct X11Display {
    /// X11 display number (e.g. `0` for `:0`).
    pub display_number: u32,
    /// X11 screen number (e.g. `0` for `:0.0`).
    pub screen_number: u32,
    /// Path to the X11 Unix domain socket.
    pub socket_path: PathBuf,
    /// The local server's cookie, if it uses one.
    cookie: Option<Vec<u8>>,
    /// What the SSH server is told the cookie is.
    proxy_cookie: [u8; 16],
    /// Set once a shell has asked the server to forward X11.
    requested: Arc<AtomicBool>,
}

impl std::fmt::Debug for X11Display {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "X11Display(:{})", self.display_number)
    }
}

impl X11Display {
    /// The local display of this session with its cookie. `None` when there is
    /// none or the platform is not supported.
    pub fn for_forwarding() -> Option<Self> {
        if !cfg!(target_os = "linux") {
            return None;
        }
        let mut display = Self::from_env().filter(|display| display.socket_path.exists())?;
        let file = std::env::var_os("XAUTHORITY")
            .map(PathBuf::from)
            .filter(|path| !path.as_os_str().is_empty())
            .or_else(|| dirs::home_dir().map(|home| home.join(".Xauthority")));
        display.cookie = file
            .and_then(|path| std::fs::read(path).ok())
            .and_then(|data| find_cookie(&data, display.display_number));
        Some(display)
    }

    /// Parses the `$DISPLAY` environment variable.
    pub fn from_env() -> Option<Self> {
        let display = std::env::var("DISPLAY").ok()?;
        Self::parse(&display)
    }

    /// Parses a local `DISPLAY` string (e.g. `:0`, `:1.0`) into display info.
    pub fn parse(display: &str) -> Option<Self> {
        let display = display.strip_prefix("unix").unwrap_or(display);
        let display = display.strip_prefix(':').unwrap_or(display);

        let (host_screen, screen) = if let Some(pos) = display.rfind('.') {
            (&display[..pos], display[pos + 1..].parse().unwrap_or(0))
        } else {
            (display, 0)
        };

        let display_number: u32 = host_screen.parse().ok()?;

        let socket_path = PathBuf::from(format!("/tmp/.X11-unix/X{}", display_number));

        Some(Self {
            display_number,
            screen_number: screen,
            socket_path,
            cookie: None,
            proxy_cookie: *uuid::Uuid::new_v4().as_bytes(),
            requested: Arc::default(),
        })
    }

    /// Returns the X11 authentication protocol name.
    pub fn auth_protocol(&self) -> &str {
        COOKIE_PROTOCOL
    }

    /// The cookie to announce to the SSH server, in hex.
    pub(crate) fn mark_requested(&self) {
        self.requested.store(true, Ordering::Release);
    }

    pub(crate) fn is_requested(&self) -> bool {
        self.requested.load(Ordering::Acquire)
    }

    pub(crate) fn request_cookie(&self) -> String {
        self.proxy_cookie
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }

    /// Connects to the local X11 Unix domain socket.
    pub async fn connect(&self) -> Result<UnixStream, SshError> {
        UnixStream::connect(&self.socket_path).await.map_err(|e| {
            SshError::ChannelError(format!(
                "Failed to connect to X11 display at {:?}: {}",
                self.socket_path, e
            ))
        })
    }

    /// Reads a forwarded client's connection setup and returns the one to send
    /// on. Fails unless the client presented the announced cookie.
    async fn accept_setup(&self, client: &mut (impl AsyncRead + Unpin)) -> io::Result<Vec<u8>> {
        let refused = || io::Error::from(io::ErrorKind::PermissionDenied);
        let mut header = [0; 12];
        client.read_exact(&mut header).await?;
        let big_endian = match header[0] {
            b'B' => true,
            b'l' => false,
            _ => return Err(refused()),
        };
        let number = |bytes: [u8; 2]| {
            usize::from(if big_endian {
                u16::from_be_bytes(bytes)
            } else {
                u16::from_le_bytes(bytes)
            })
        };
        let name_length = number([header[6], header[7]]);
        let data_length = number([header[8], header[9]]);
        if name_length > 256 || data_length > 256 {
            return Err(refused());
        }
        let padded = |length: usize| length.next_multiple_of(4);
        let mut rest = vec![0; padded(name_length) + padded(data_length)];
        client.read_exact(&mut rest).await?;
        let name = &rest[..name_length];
        let data = &rest[padded(name_length)..][..data_length];
        if name != COOKIE_PROTOCOL.as_bytes() || data != self.proxy_cookie {
            return Err(refused());
        }

        let (name, data): (&[u8], &[u8]) = match &self.cookie {
            Some(cookie) => (COOKIE_PROTOCOL.as_bytes(), cookie),
            None => (&[], &[]),
        };
        let mut setup = header.to_vec();
        for (at, length) in [(6, name.len()), (8, data.len())] {
            let length = length as u16;
            setup[at..at + 2].copy_from_slice(&if big_endian {
                length.to_be_bytes()
            } else {
                length.to_le_bytes()
            });
        }
        for part in [name, data] {
            setup.extend_from_slice(part);
            setup.resize(padded(setup.len()), 0);
        }
        Ok(setup)
    }
}

/// Finds the local cookie for a display in the contents of an Xauthority file.
fn find_cookie(mut data: &[u8], display: u32) -> Option<Vec<u8>> {
    const LOCAL: u16 = 256;
    const WILD: u16 = 0xffff;
    fn take<'a>(data: &mut &'a [u8], length: usize) -> Option<&'a [u8]> {
        let (taken, rest) = data.split_at_checked(length)?;
        *data = rest;
        Some(taken)
    }
    fn number(data: &mut &[u8]) -> Option<u16> {
        Some(u16::from_be_bytes(take(data, 2)?.try_into().ok()?))
    }
    fn counted<'a>(data: &mut &'a [u8]) -> Option<&'a [u8]> {
        let length = number(data)?;
        take(data, length.into())
    }
    let display = display.to_string();
    loop {
        let family = number(&mut data)?;
        let _address = counted(&mut data)?;
        let number = counted(&mut data)?;
        let name = counted(&mut data)?;
        let cookie = counted(&mut data)?;
        if (family == LOCAL || family == WILD)
            && (number.is_empty() || number == display.as_bytes())
            && name == COOKIE_PROTOCOL.as_bytes()
        {
            return Some(cookie.to_vec());
        }
    }
}

/// Forwards data between an SSH X11 channel and the local X11 display.
pub struct X11Forwarder;

impl X11Forwarder {
    /// Spawns a bidirectional forwarding task between the SSH channel and the X display.
    pub(crate) fn spawn_forward(
        channel: russh::Channel<Msg>,
        display: Arc<X11Display>,
        mut connection: watch::Receiver<()>,
    ) {
        // Dropping the stream closes the channel.
        let mut stream = channel.into_stream();
        let forward = async move {
            let setup =
                tokio::time::timeout(SETUP_TIMEOUT, display.accept_setup(&mut stream)).await;
            let Ok(Ok(setup)) = setup else {
                tracing::warn!("Refused a forwarded X11 client without the session cookie");
                return;
            };
            let Ok(mut socket) = display.connect().await else {
                return;
            };
            if socket.write_all(&setup).await.is_ok() {
                super::port_forward::pipe(&mut socket, &mut stream).await;
            }
        };
        tokio::spawn(async move {
            tokio::select! {
                _ = connection.changed() => {}
                () = forward => {}
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_x11_display_parse_local() {
        let display = X11Display::parse(":0").unwrap();
        assert_eq!(display.display_number, 0);
        assert_eq!(display.screen_number, 0);
        assert_eq!(display.socket_path, PathBuf::from("/tmp/.X11-unix/X0"));
    }

    #[test]
    fn test_x11_display_parse_with_screen() {
        let display = X11Display::parse(":1.0").unwrap();
        assert_eq!(display.display_number, 1);
        assert_eq!(display.screen_number, 0);
    }

    #[test]
    fn test_x11_display_parse_high_number() {
        let display = X11Display::parse(":10.2").unwrap();
        assert_eq!(display.display_number, 10);
        assert_eq!(display.screen_number, 2);
        assert_eq!(display.socket_path, PathBuf::from("/tmp/.X11-unix/X10"));
    }

    #[test]
    fn test_x11_display_parse_invalid() {
        assert!(X11Display::parse("invalid").is_none());
        assert!(X11Display::parse("").is_none());
        assert!(X11Display::parse(":abc").is_none());
    }

    #[test]
    fn test_x11_display_auth_protocol() {
        let display = X11Display::parse(":0").unwrap();
        assert_eq!(display.auth_protocol(), "MIT-MAGIC-COOKIE-1");
    }

    fn setup(order: u8, name: &[u8], data: &[u8]) -> Vec<u8> {
        let number = |n: usize| {
            if order == b'B' {
                (n as u16).to_be_bytes()
            } else {
                (n as u16).to_le_bytes()
            }
        };
        let mut bytes = vec![order, 0];
        bytes.extend(number(11));
        bytes.extend(number(0));
        bytes.extend(number(name.len()));
        bytes.extend(number(data.len()));
        bytes.extend([0, 0]);
        for part in [name, data] {
            bytes.extend_from_slice(part);
            bytes.resize(bytes.len().next_multiple_of(4), 0);
        }
        bytes
    }

    #[tokio::test]
    async fn only_the_announced_cookie_is_exchanged_for_the_real_one() {
        let mut display = X11Display::parse("unix:0").unwrap();
        display.cookie = Some(b"real-cookie".to_vec());
        let name = COOKIE_PROTOCOL.as_bytes();
        for order in *b"Bl" {
            let offered = setup(order, name, &display.proxy_cookie);
            let sent = display.accept_setup(&mut offered.as_slice()).await.unwrap();
            assert_eq!(sent, setup(order, name, b"real-cookie"));
        }
        for (name, data) in [(name, &[0; 16][..]), (&b""[..], &b""[..])] {
            let offered = setup(b'l', name, data);
            assert!(display.accept_setup(&mut offered.as_slice()).await.is_err());
        }
        display.cookie = None;
        let offered = setup(b'l', name, &display.proxy_cookie);
        let sent = display.accept_setup(&mut offered.as_slice()).await.unwrap();
        assert_eq!(sent, setup(b'l', b"", b""));
    }

    #[test]
    fn reads_the_cookie_of_the_right_display_from_xauthority() {
        let entry = |family: u16, number: &str, cookie: &[u8]| {
            let mut bytes = family.to_be_bytes().to_vec();
            for part in [
                b"host".as_slice(),
                number.as_bytes(),
                COOKIE_PROTOCOL.as_bytes(),
                cookie,
            ] {
                bytes.extend((part.len() as u16).to_be_bytes());
                bytes.extend_from_slice(part);
            }
            bytes
        };
        let file = [entry(256, "0", b"zero"), entry(256, "1", b"one")].concat();
        assert_eq!(find_cookie(&file, 1).as_deref(), Some(&b"one"[..]));
        assert_eq!(find_cookie(&file, 2), None);
        assert_eq!(find_cookie(&file[..file.len() - 1], 1), None);
    }
}
