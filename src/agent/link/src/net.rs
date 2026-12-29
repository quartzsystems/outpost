// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Connections to the server: through a proxy where one is set, with TLS
//! verified as the operating system would.

use std::{
    env, io,
    net::SocketAddr,
    pin::Pin,
    sync::{Arc, OnceLock},
    task::{Context, Poll},
    time::Duration,
};

use rustls_platform_verifier::BuilderVerifierExt;
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf},
    net::{TcpStream, lookup_host},
    task::JoinSet,
    time::{sleep, timeout},
};
use tokio_rustls::{
    TlsConnector,
    client::TlsStream,
    rustls::{self, ClientConfig, pki_types::ServerName},
};

use crate::Error;

/// For one address of a server; it may have several.
const CONNECT_LIMIT: Duration = Duration::from_secs(10);
/// Before the next address is tried beside one that has not answered. Without
/// it, a network whose IPv6 leads nowhere makes every connection wait.
const NEXT_AFTER: Duration = Duration::from_millis(250);
/// For the proxy's answer, and for the TLS handshake.
const STEP_LIMIT: Duration = Duration::from_secs(20);

/// Where a server is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Address {
    pub secure: bool,
    /// A name or an IP address, without brackets.
    pub host: String,
    pub port: u16,
    /// As the server knows itself, and as agents sign it: with the port
    /// unless that is the scheme's own.
    pub authority: String,
}

impl Address {
    /// Reads a server URL. It must be `https://`; a debug build also takes
    /// `http://` for this machine, to try things out.
    pub fn parse(url: &str) -> Result<Self, Error> {
        let bad = |why: &str| Error::Address(format!("'{url}' {why}"));
        let lower = url.trim().to_ascii_lowercase();
        let secure = lower.starts_with("https://");
        let authority = signing::host_of(&lower).ok_or_else(|| bad("is not a server address"))?;
        let (host, port) = split(&authority).ok_or_else(|| bad("is not a server address"))?;
        let local = ["localhost", "127.0.0.1", "::1"].contains(&host);
        if !(secure || cfg!(debug_assertions) && local) {
            return Err(bad("does not begin with https://"));
        }
        Ok(Self {
            secure,
            host: host.to_owned(),
            port: port.unwrap_or(if secure { 443 } else { 80 }),
            authority: authority.clone(),
        })
    }

    fn unreachable(&self, reason: impl ToString) -> Error {
        Error::Unreachable {
            host: self.authority.clone(),
            reason: reason.to_string(),
        }
    }

    pub(crate) fn protocol(&self, reason: impl ToString) -> Error {
        Error::Protocol {
            host: self.authority.clone(),
            reason: reason.to_string(),
        }
    }

    pub(crate) fn timed_out(&self) -> Error {
        Error::TimedOut {
            host: self.authority.clone(),
        }
    }
}

/// `host`, `host:port`, `[v6]` or `[v6]:port`.
fn split(authority: &str) -> Option<(&str, Option<u16>)> {
    let (host, port) = match authority.strip_prefix('[') {
        Some(rest) => {
            let (host, rest) = rest.split_once(']')?;
            match rest.strip_prefix(':') {
                Some(port) => (host, Some(port)),
                None if rest.is_empty() => (host, None),
                None => return None,
            }
        }
        None => match authority.split_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (authority, None),
        },
    };
    let port = port.map(str::parse).transpose().ok()?;
    (!host.is_empty()).then_some((host, port))
}

/// A connection to the server, encrypted unless it is a debug build's.
pub enum Stream {
    Tls(Box<TlsStream<TcpStream>>),
    Plain(TcpStream),
}

/// ring, like the rest of Outpost: it builds everywhere without more tools.
#[allow(deprecated)] // It lacks post-quantum key exchange, which is why.
fn provider() -> rustls::crypto::CryptoProvider {
    rustls::crypto::ring::default_provider()
}

/// Verifies as the operating system does, with the certificates it trusts.
/// There is no way around it.
fn tls() -> Result<Arc<ClientConfig>, rustls::Error> {
    static CONFIG: OnceLock<Arc<ClientConfig>> = OnceLock::new();
    if let Some(config) = CONFIG.get() {
        return Ok(config.clone());
    }
    let provider = Arc::new(provider());
    let config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()?
        .with_platform_verifier()?
        .with_no_client_auth();
    Ok(CONFIG.get_or_init(|| Arc::new(config)).clone())
}

async fn tcp(host: &str, port: u16) -> io::Result<TcpStream> {
    let addresses = timeout(CONNECT_LIMIT, lookup_host((host, port)))
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "looking up the name took too long"))?
        .map_err(|e| io::Error::new(e.kind(), format!("looking up the name failed: {e}")))?;
    let stream = first_of(addresses).await?;
    stream.set_nodelay(true)?;
    Ok(stream)
}

/// The first of them that answers. They are tried in their order, each one
/// when the one before has failed or taken a moment.
async fn first_of(addresses: impl Iterator<Item = SocketAddr>) -> io::Result<TcpStream> {
    let mut last = io::Error::new(io::ErrorKind::NotFound, "the name has no address");
    let mut addresses = addresses.peekable();
    // Those left when one has answered are given up with this.
    let mut trying = JoinSet::new();
    loop {
        if let Some(address) = addresses.next() {
            trying.spawn(timeout(CONNECT_LIMIT, TcpStream::connect(address)));
        }
        let more = addresses.peek().is_some();
        let answer = tokio::select! {
            answer = trying.join_next() => answer,
            () = sleep(NEXT_AFTER), if more => continue,
        };
        match answer {
            Some(Ok(Ok(Ok(stream)))) => return Ok(stream),
            Some(Ok(Ok(Err(e)))) => last = e,
            Some(Ok(Err(_))) => last = io::Error::new(io::ErrorKind::TimedOut, "no answer"),
            Some(Err(e)) => last = io::Error::other(e),
            None => return Err(last),
        }
    }
}

/// Connects to the server.
pub async fn connect(to: &Address) -> Result<Stream, Error> {
    let stream = match proxy_for(to, |name| env::var(name).ok())? {
        Some(proxy) => tunnel(to, &proxy).await?,
        None => tcp(&to.host, to.port)
            .await
            .map_err(|e| to.unreachable(e))?,
    };
    if !to.secure {
        return Ok(Stream::Plain(stream));
    }
    let tls_error = |reason: String| Error::Tls {
        host: to.authority.clone(),
        reason,
    };
    let config = tls().map_err(|e| tls_error(e.to_string()))?;
    let name = ServerName::try_from(to.host.clone()).map_err(|e| tls_error(e.to_string()))?;
    let stream = timeout(STEP_LIMIT, TlsConnector::from(config).connect(name, stream))
        .await
        .map_err(|_| to.timed_out())?
        .map_err(|e| tls_error(e.to_string()))?;
    Ok(Stream::Tls(Box::new(stream)))
}

/// The proxy from `HTTPS_PROXY`, unless `NO_PROXY` names the server.
fn proxy_for(
    to: &Address,
    var: impl Fn(&str) -> Option<String>,
) -> Result<Option<(String, u16)>, Error> {
    let get = |name: &str| {
        var(name)
            .or_else(|| var(&name.to_ascii_lowercase()))
            .filter(|v| !v.trim().is_empty())
    };
    let Some(proxy) = get("HTTPS_PROXY").filter(|_| to.secure) else {
        return Ok(None);
    };
    let skip = get("NO_PROXY").unwrap_or_default().to_ascii_lowercase();
    let skipped = skip.split(',').map(str::trim).any(|entry| {
        let entry = entry.trim_start_matches("*.").trim_start_matches('.');
        entry == "*"
            || !entry.is_empty()
                && (to.host == entry
                    || to
                        .host
                        .strip_suffix(entry)
                        .is_some_and(|sub| sub.ends_with('.')))
    });
    if skipped {
        return Ok(None);
    }
    // Its value may hold a password: it is not repeated.
    let bad = || {
        Error::Address("HTTPS_PROXY must be http://HOST:PORT, without a name or password".into())
    };
    let rest = proxy.trim().trim_end_matches('/');
    let rest = match rest.split_once("://") {
        Some(("http", rest)) => rest,
        Some(_) => return Err(bad()),
        None => rest,
    };
    if rest.contains(['@', '/']) {
        return Err(bad());
    }
    let (host, port) = split(rest).ok_or_else(bad)?;
    Ok(Some((host.to_owned(), port.unwrap_or(80))))
}

/// Asks a proxy for a connection to the server.
async fn tunnel(to: &Address, (host, port): &(String, u16)) -> Result<TcpStream, Error> {
    let fail = |reason: String| to.unreachable(format!("the proxy {host}:{port}: {reason}"));
    let mut stream = tcp(host, *port).await.map_err(|e| fail(e.to_string()))?;
    let target = if to.host.contains(':') {
        format!("[{}]:{}", to.host, to.port)
    } else {
        format!("{}:{}", to.host, to.port)
    };
    let ask = async {
        let request = format!("CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n\r\n");
        stream.write_all(request.as_bytes()).await?;
        // Byte by byte: what follows the empty line is the server's.
        let mut head = Vec::new();
        while !head.ends_with(b"\r\n\r\n") {
            if head.len() > 8192 {
                return Err(io::Error::other("its answer is too long"));
            }
            head.push(stream.read_u8().await?);
        }
        Ok(head)
    };
    let head = timeout(STEP_LIMIT, ask)
        .await
        .map_err(|_| fail("no answer".into()))?
        .map_err(|e| fail(e.to_string()))?;
    let head = String::from_utf8_lossy(&head);
    let status = head.split_whitespace().nth(1).unwrap_or_default();
    if !status.starts_with('2') {
        return Err(fail(format!("it answered {status}")));
    }
    Ok(stream)
}

macro_rules! on_stream {
    ($self:ident, $s:ident => $call:expr) => {
        match $self.get_mut() {
            Stream::Tls(s) => {
                let $s = Pin::new(s.as_mut());
                $call
            }
            Stream::Plain(s) => {
                let $s = Pin::new(s);
                $call
            }
        }
    };
}

impl AsyncRead for Stream {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        on_stream!(self, s => s.poll_read(cx, buf))
    }
}

impl AsyncWrite for Stream {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        on_stream!(self, s => s.poll_write(cx, buf))
    }
    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        on_stream!(self, s => s.poll_flush(cx))
    }
    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        on_stream!(self, s => s.poll_shutdown(cx))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[tokio::test]
    async fn an_address_that_leads_nowhere_costs_a_moment_only() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let good = listener.local_addr().unwrap();
        // Set aside for documentation: nobody answers, or it cannot be reached.
        let nowhere: SocketAddr = "192.0.2.1:443".parse().unwrap();
        // Windows takes two seconds to find out that nobody listens there.
        let gone = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let refused = gone.local_addr().unwrap();
        drop(gone);
        let began = std::time::Instant::now();
        let stream = first_of([nowhere, refused, good].into_iter())
            .await
            .unwrap();
        assert_eq!(stream.peer_addr().unwrap(), good);
        assert!(began.elapsed() < Duration::from_millis(1500));
        assert!(first_of([refused].into_iter()).await.is_err());
        assert!(first_of(std::iter::empty()).await.is_err());
    }

    #[test]
    fn addresses_are_read() {
        let a = Address::parse("https://Outpost.example.com/").unwrap();
        assert_eq!((a.host.as_str(), a.port), ("outpost.example.com", 443));
        assert_eq!(a.authority, "outpost.example.com");
        let a = Address::parse("https://outpost.example.com:8443").unwrap();
        assert_eq!(
            (a.port, a.authority.as_str()),
            (8443, "outpost.example.com:8443")
        );
        let a = Address::parse("https://[::1]:8443").unwrap();
        assert_eq!((a.host.as_str(), a.port), ("::1", 8443));
        assert!(Address::parse("http://127.0.0.1:8090").is_ok());
        for bad in [
            "http://outpost.example.com",
            "outpost.example.com",
            "ftp://x",
            "https://",
            "https://a:b",
            "https://user@host",
        ] {
            assert!(Address::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_proxy_comes_from_the_environment() {
        let to = Address::parse("https://outpost.example.com").unwrap();
        let proxy = |https: &str, no: &str| {
            proxy_for(&to, |name| match name {
                "HTTPS_PROXY" => Some(https.to_owned()),
                "no_proxy" => Some(no.to_owned()),
                _ => None,
            })
        };
        let some = |h: &str, p| Some((h.to_owned(), p));
        assert_eq!(
            proxy("http://proxy:3128/", "").unwrap(),
            some("proxy", 3128)
        );
        assert_eq!(
            proxy("proxy:3128", "other.com").unwrap(),
            some("proxy", 3128)
        );
        assert_eq!(proxy("", "").unwrap(), None);
        for no in [
            "*",
            "outpost.example.com",
            "a.com, .example.com",
            "*.example.com",
        ] {
            assert_eq!(proxy("http://proxy:3128", no).unwrap(), None, "{no}");
        }
        assert_eq!(
            proxy("http://proxy:1", "ample.com").unwrap(),
            some("proxy", 1)
        );
        let error = proxy("http://sam:hunter2@proxy:3128", "").unwrap_err();
        assert!(!error.to_string().contains("hunter2"));
        assert!(proxy("socks5://proxy:1080", "").is_err());
    }

    #[tokio::test]
    async fn a_certificate_the_system_does_not_trust_is_refused() {
        let cert = rcgen::generate_simple_self_signed(["localhost".to_owned()]).unwrap();
        let config = rustls::ServerConfig::builder_with_provider(Arc::new(provider()))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(
                vec![cert.cert.der().clone()],
                rustls::pki_types::PrivatePkcs8KeyDer::from(cert.signing_key.serialize_der())
                    .into(),
            )
            .unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let _ = tokio_rustls::TlsAcceptor::from(Arc::new(config))
                .accept(stream)
                .await;
        });
        let to = Address::parse(&format!("https://localhost:{port}")).unwrap();
        assert!(matches!(connect(&to).await, Err(Error::Tls { .. })));
    }
}
