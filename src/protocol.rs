use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use ipnet::IpNet;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use subtle::ConstantTimeEq;
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::TcpStream,
};

pub struct Access {
    pub auth: Option<String>,
    pub private: Vec<IpNet>,
    pub domains: bool,
}

#[derive(Debug, Clone)]
pub struct Target {
    pub host: String,
    pub port: u16,
}
impl Target {
    pub fn allowed(&self, access: &Access) -> bool {
        if self.port == 0 {
            return false;
        }
        if let Ok(ip) = self.host.parse::<IpAddr>() {
            let ip = ip.to_canonical();
            let reserved = match ip {
                IpAddr::V4(a) => {
                    a.is_private()
                        || a.is_loopback()
                        || a.is_link_local()
                        || a.is_multicast()
                        || a.octets()[0] == 0
                        || a.octets()[0] >= 240
                        || u32::from(a) >> 22 == 0x191
                }
                IpAddr::V6(a) => a.segments()[0] >> 13 != 1 || a.segments()[0] == 0x2002,
            };
            return !reserved || access.private.iter().any(|net| net.contains(&ip));
        }
        access.domains
            && self.host.len() <= 253
            && self.host.bytes().any(|b| b.is_ascii_alphabetic())
            && self.host.split('.').all(|s| {
                (1..=63).contains(&s.len())
                    && !s.starts_with('-')
                    && !s.ends_with('-')
                    && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            })
            && !self.host.to_ascii_lowercase().ends_with("localhost")
    }
    pub fn request(&self) -> Vec<u8> {
        let mut data = vec![5, 1, 0];
        match self.host.parse() {
            Ok(IpAddr::V4(ip)) => {
                data.push(1);
                data.extend(ip.octets())
            }
            Ok(IpAddr::V6(ip)) => {
                data.push(4);
                data.extend(ip.octets())
            }
            Err(_) => {
                data.extend([3, self.host.len() as u8]);
                data.extend(self.host.as_bytes())
            }
        }
        data.extend(self.port.to_be_bytes());
        data
    }
}
pub fn equal(a: &[u8], b: &[u8]) -> bool {
    a.ct_eq(b).into()
}
async fn bytes(s: &mut (impl AsyncRead + Unpin), n: usize) -> Result<Vec<u8>> {
    let mut v = vec![0; n];
    s.read_exact(&mut v).await?;
    Ok(v)
}
async fn sized(s: &mut (impl AsyncRead + Unpin)) -> Result<Vec<u8>> {
    let n = s.read_u8().await? as usize;
    ensure!(n > 0, "empty field");
    bytes(s, n).await
}
async fn address(s: &mut (impl AsyncRead + Unpin), kind: u8) -> Result<Target> {
    let host = match kind {
        1 => Ipv4Addr::from(s.read_u32().await?).to_string(),
        4 => Ipv6Addr::from(s.read_u128().await?).to_string(),
        3 => String::from_utf8(sized(s).await?)?,
        _ => anyhow::bail!("unknown address type"),
    };
    Ok(Target {
        host,
        port: s.read_u16().await?,
    })
}
pub async fn reply(s: &mut (impl AsyncWrite + Unpin), http: bool, code: u8) -> Result<()> {
    if http {
        let status = match code {
            0 => "200 Connection Established",
            2 => "403 Forbidden",
            _ => "502 Bad Gateway",
        };
        s.write_all(format!("HTTP/1.1 {status}\r\n\r\n").as_bytes())
            .await?;
    } else {
        s.write_all(&[5, code, 0, 1, 0, 0, 0, 0, 0, 0]).await?
    }
    Ok(())
}
pub struct Request {
    pub target: Target,
    pub http: bool,
    pub pending: Vec<u8>,
}
pub async fn handshake(
    s: &mut (impl AsyncRead + AsyncWrite + Unpin),
    auth: Option<&str>,
) -> Result<Request> {
    let first = s.read_u8().await?;
    if first == 5 {
        let methods = sized(s).await?;
        let method = if auth.is_some() { 2 } else { 0 };
        if !methods.contains(&method) {
            s.write_all(&[5, 255]).await?;
            anyhow::bail!("authentication method unavailable")
        }
        s.write_all(&[5, method]).await?;
        if let Some(expected) = auth {
            ensure!(s.read_u8().await? == 1, "invalid auth version");
            let mut user = sized(s).await?;
            ensure!(!user.contains(&b':'), "invalid username");
            user.push(b':');
            user.extend(sized(s).await?);
            let ok = equal(&user, expected.as_bytes());
            s.write_all(&[1, (!ok) as u8]).await?;
            ensure!(ok, "access denied")
        }
        let h = bytes(s, 4).await?;
        if h[..3] != [5, 1, 0] {
            reply(s, false, 7).await?;
            anyhow::bail!("CONNECT required")
        }
        return Ok(Request {
            target: address(s, h[3]).await?,
            http: false,
            pending: Vec::new(),
        });
    }
    ensure!(first == b'C', "unknown protocol");
    let mut buf = vec![0; 8192];
    buf[0] = first;
    let mut n = 1;
    let end = loop {
        let inc = s.read(&mut buf[n..]).await?;
        ensure!(inc > 0, "missing header terminator");
        let start = n.saturating_sub(3);
        n += inc;
        if let Some(i) = buf[start..n].windows(4).position(|w| w == b"\r\n\r\n") {
            break start + i + 4;
        }
    };
    let mut headers = [httparse::EMPTY_HEADER; 48];
    let mut req = httparse::Request::new(&mut headers);
    ensure!(
        req.parse(&buf[..end])?.is_complete()
            && req.method == Some("CONNECT")
            && req.version == Some(1),
        "invalid CONNECT"
    );
    let target: axum::http::uri::Authority = req.path.unwrap().parse()?;
    ensure!(!target.as_str().contains('@'), "userinfo forbidden");
    let mut credential = None;
    let mut host = false;
    for h in req.headers.iter() {
        match h.name.to_ascii_lowercase().as_str() {
            "proxy-authorization" => ensure!(
                credential.replace(h.value).is_none(),
                "duplicate authentication"
            ),
            "host" => {
                ensure!(
                    !host && h.value.eq_ignore_ascii_case(target.as_str().as_bytes()),
                    "conflicting Host"
                );
                host = true;
            }
            "content-length" | "transfer-encoding" => anyhow::bail!("request body forbidden"),
            _ => (),
        }
    }
    ensure!(host, "Host missing");
    if let Some(secret) = auth {
        let expected = format!("Basic {}", STANDARD.encode(secret));
        if !equal(credential.unwrap_or_default(), expected.as_bytes()) {
            s.write_all(b"HTTP/1.1 407 Proxy Authentication Required\r\nProxy-Authenticate: Basic realm=\"wirepivot\"\r\nConnection: close\r\n\r\n").await?;
            anyhow::bail!("access denied")
        }
    }
    Ok(Request {
        http: true,
        target: Target {
            host: target.host().trim_matches(['[', ']']).into(),
            port: target.port_u16().context("missing port")?,
        },
        pending: buf[end..n].to_vec(),
    })
}

pub async fn connect(
    endpoint: &str,
    auth: Option<&str>,
    target: &Target,
) -> Result<(TcpStream, u8)> {
    let mut s = TcpStream::connect(endpoint).await?;
    s.set_nodelay(true)?;
    let method = if auth.is_some() { 2 } else { 0 };
    s.write_all(&[5, 1, method]).await?;
    ensure!(
        bytes(&mut s, 2).await? == [5, method],
        "upstream refused authentication method"
    );
    if let Some(secret) = auth {
        let (user, pass) = secret.split_once(':').context("bad credentials")?;
        let mut login = vec![1, user.len() as u8];
        login.extend(user.as_bytes());
        login.push(pass.len() as u8);
        login.extend(pass.as_bytes());
        s.write_all(&login).await?;
        ensure!(
            bytes(&mut s, 2).await? == [1, 0],
            "upstream rejected credentials"
        )
    }
    s.write_all(&target.request()).await?;
    let h = bytes(&mut s, 4).await?;
    ensure!(h[0] == 5 && h[2] == 0 && h[1] <= 8, "bad upstream response");
    address(&mut s, h[3]).await?;
    Ok((s, h[1]))
}
