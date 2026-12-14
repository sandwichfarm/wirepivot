//! Mullvad's relay list and device registration, relayed for the admin console.
//! Mullvad's API sends no CORS headers, so the browser cannot call it directly.
//! An account number lives only in the request that carries it. It is never
//! stored, logged or returned, and Mullvad's error text is never forwarded.
use anyhow::{Context, Result, ensure};
use axum::http::{StatusCode, Uri};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::{
    net::{IpAddr, Ipv4Addr},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    time::timeout,
};
use tokio_rustls::{TlsConnector, rustls::pki_types::ServerName};

const LIMIT: usize = 4 << 20;
const HEAD: usize = 64 << 10;
pub const DEFAULT_API: &str = "https://api.mullvad.net";

pub struct Mullvad {
    host: String,
    port: u16,
    authority: String,
    tls: TlsConnector,
}
pub struct Reply {
    pub status: u16,
    pub body: Value,
}
type Outcome = std::result::Result<Value, StatusCode>;

impl Mullvad {
    /// An empty address turns the integration off.
    pub fn new(base: &str, tls: TlsConnector) -> Result<Option<Self>> {
        if base.is_empty() {
            return Ok(None);
        }
        let uri: Uri = base.parse()?;
        let authority = uri.authority().context("missing host")?;
        ensure!(
            uri.scheme_str() == Some("https")
                && matches!(uri.path(), "" | "/")
                && uri.query().is_none()
                && !authority.as_str().contains('@'),
            "use an https:// origin for the Mullvad API"
        );
        Ok(Some(Self {
            host: authority.host().trim_matches(['[', ']']).to_owned(),
            port: authority.port_u16().unwrap_or(443),
            authority: authority.to_string(),
            tls,
        }))
    }
    pub async fn call(
        &self,
        method: &str,
        path: &str,
        bearer: Option<&str>,
        body: Option<Value>,
    ) -> Result<Reply> {
        timeout(
            Duration::from_secs(20),
            self.exchange(method, path, bearer, body),
        )
        .await?
    }
    async fn exchange(
        &self,
        method: &str,
        path: &str,
        bearer: Option<&str>,
        body: Option<Value>,
    ) -> Result<Reply> {
        let tcp = TcpStream::connect((self.host.as_str(), self.port)).await?;
        let mut conn = self
            .tls
            .connect(ServerName::try_from(self.host.clone())?, tcp)
            .await?;
        let payload = body.map(|b| b.to_string()).unwrap_or_default();
        let mut head = format!(
            "{method} /{path} HTTP/1.1\r\nHost: {}\r\nAccept: application/json\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n",
            self.authority,
            payload.len()
        );
        if let Some(token) = bearer {
            head += &format!("Authorization: Bearer {token}\r\n");
        }
        conn.write_all((head + "\r\n" + &payload).as_bytes())
            .await?;
        let mut buf = Vec::new();
        loop {
            if let Some((status, length, at)) = parse_head(&buf)? {
                let mut data = buf.split_off(at);
                if data.len() < length {
                    let mut rest = vec![0; length - data.len()];
                    conn.read_exact(&mut rest).await?;
                    data.extend(rest);
                }
                data.truncate(length);
                let body = if data.is_empty() {
                    Value::Null
                } else {
                    serde_json::from_slice(&data)?
                };
                return Ok(Reply { status, body });
            }
            let mut chunk = [0; 16384];
            let n = conn.read(&mut chunk).await?;
            ensure!(n > 0, "connection closed early");
            buf.extend_from_slice(&chunk[..n]);
        }
    }
    async fn token(&self, account: &str) -> std::result::Result<String, StatusCode> {
        let r = self
            .call(
                "POST",
                "auth/v1/token",
                None,
                Some(json!({ "account_number": account })),
            )
            .await
            .map_err(|_| StatusCode::BAD_GATEWAY)?;
        ensure_ok(&r)?;
        r.body["access_token"]
            .as_str()
            .filter(|t| !t.is_empty() && t.bytes().all(|b| b.is_ascii_graphic()))
            .map(str::to_owned)
            .ok_or(StatusCode::BAD_GATEWAY)
    }
    async fn get(&self, path: &str, token: Option<&str>) -> Outcome {
        let r = self
            .call("GET", path, token, None)
            .await
            .map_err(|_| StatusCode::BAD_GATEWAY)?;
        ensure_ok(&r)?;
        Ok(r.body)
    }
    /// Active and inactive WireGuard relays, reduced to what the console filters on.
    pub async fn relays(&self) -> Outcome {
        let list = self.get("www/relays/wireguard/", None).await?;
        let list = list.as_array().ok_or(StatusCode::BAD_GATEWAY)?;
        Ok(list.iter().filter_map(relay).collect())
    }
    /// Check an account number and report how many devices it has room for.
    pub async fn account(&self, account: &str) -> Outcome {
        let account = number(account)?;
        let token = self.token(account).await?;
        let me = self.get("accounts/v1/accounts/me", Some(&token)).await?;
        let devices = self.get("accounts/v1/devices", Some(&token)).await?;
        let devices = devices.as_array().ok_or(StatusCode::BAD_GATEWAY)?;
        Ok(json!({
            "expiry": me["expiry"].as_str().unwrap_or_default(),
            "max_devices": me["max_devices"].as_u64().unwrap_or(5),
            "devices": devices.iter().filter_map(|d| d["name"].as_str()).collect::<Vec<_>>(),
        }))
    }
    /// Register a fresh key as a new device on the account. The private key
    /// never leaves the gateway. Returns the device ID, name and tunnel address.
    pub async fn register(
        &self,
        account: &str,
    ) -> std::result::Result<(Device, Registration), StatusCode> {
        let account = number(account)?;
        let token = self.token(account).await?;
        let (secret, public) = keypair();
        let r = self
            .call(
                "POST",
                "accounts/v1/devices",
                Some(&token),
                Some(json!({ "pubkey": public, "hijack_dns": false })),
            )
            .await
            .map_err(|_| StatusCode::BAD_GATEWAY)?;
        ensure_ok(&r)?;
        let field = |name: &str| r.body[name].as_str().unwrap_or_default().to_owned();
        let (id, v4, v6) = (field("id"), field("ipv4_address"), field("ipv6_address"));
        let simple = |c: char| c.is_ascii_alphanumeric() || c == '-';
        if id.is_empty() || !id.chars().all(simple) || !network(&v4, false) || !network(&v6, true) {
            return Err(StatusCode::BAD_GATEWAY);
        }
        let device = Device {
            key: secret,
            address: format!("{v4},{v6}"),
        };
        let name = field("name");
        Ok((device, Registration { id, name, token }))
    }
    /// Best effort: free the slot of a device whose exits were not added.
    pub async fn remove(&self, device: &Registration) {
        let path = format!("accounts/v1/devices/{}", device.id);
        let _ = self.call("DELETE", &path, Some(&device.token), None).await;
    }
}

pub struct Registration {
    id: String,
    pub name: String,
    token: String,
}

/// The WireGuard identity an exit uses on Mullvad.
pub struct Device {
    pub key: String,
    pub address: String,
}
impl Device {
    /// Read the identity from a Mullvad profile. Mullvad tunnels resolve through 10.64.0.1.
    pub fn from_profile(profile: &str) -> Option<Self> {
        let (mut section, mut key, mut address, mut dns) = ("", None, None, false);
        for raw in profile.lines() {
            let line = raw.split('#').next().unwrap().trim();
            if line.starts_with('[') {
                section = line;
            } else if let Some((k, v)) = line.split_once('=')
                && section == "[Interface]"
            {
                let v = v.trim().to_owned();
                match k.trim() {
                    "PrivateKey" => key = Some(v),
                    "Address" => address = Some(v),
                    "DNS" => dns |= v.split(',').any(|a| a.trim() == "10.64.0.1"),
                    _ => (),
                }
            }
        }
        Some(Self {
            key: key.filter(|_| dns)?,
            address: address?,
        })
    }
    /// A key the user already has on a Mullvad device, typed into the console.
    /// Both values go into a profile, so only a real key and a comma-separated
    /// list of networks, at least one of them IPv4, are accepted.
    pub fn given(key: &str, address: &str) -> Option<Self> {
        let parts: Vec<_> = address.split(',').map(str::trim).collect();
        let valid = parts.iter().all(|p| network(p, false) || network(p, true));
        (ensure_key(key).is_ok() && valid && parts.iter().any(|p| network(p, false))).then(|| {
            Self {
                key: key.to_owned(),
                address: parts.join(","),
            }
        })
    }
    pub fn profile(&self, pubkey: &str, ipv4: &str) -> Result<String> {
        ensure_key(pubkey)?;
        let ip: Ipv4Addr = ipv4.parse()?;
        Ok(format!(
            "# Mullvad\n[Interface]\nPrivateKey = {}\nAddress = {}\nDNS = 10.64.0.1\n[Peer]\nPublicKey = {pubkey}\nAllowedIPs = 0.0.0.0/0,::/0\nEndpoint = {ip}:51820\n",
            self.key, self.address
        ))
    }
}

pub fn keypair() -> (String, String) {
    use aws_lc_rs::{
        agreement::{PrivateKey, X25519},
        encoding::{AsBigEndian, Curve25519SeedBin},
    };
    let key = PrivateKey::generate(&X25519).unwrap();
    let seed: Curve25519SeedBin = key.as_be_bytes().unwrap();
    let public = key.compute_public_key().unwrap();
    (
        STANDARD.encode(seed.as_ref()),
        STANDARD.encode(public.as_ref()),
    )
}

fn parse_head(buf: &[u8]) -> Result<Option<(u16, usize, usize)>> {
    let mut headers = [httparse::EMPTY_HEADER; 64];
    let mut res = httparse::Response::new(&mut headers);
    let httparse::Status::Complete(at) = res.parse(buf)? else {
        ensure!(buf.len() < HEAD, "response header too large");
        return Ok(None);
    };
    ensure!(
        !res.headers
            .iter()
            .any(|h| h.name.eq_ignore_ascii_case("transfer-encoding")),
        "unexpected transfer encoding"
    );
    let length: usize = res
        .headers
        .iter()
        .find(|h| h.name.eq_ignore_ascii_case("content-length"))
        .context("missing content length")
        .and_then(|h| Ok(std::str::from_utf8(h.value)?.trim().parse()?))?;
    ensure!(length <= LIMIT, "response too large");
    Ok(Some((res.code.unwrap(), length, at)))
}

fn ensure_ok(r: &Reply) -> std::result::Result<(), StatusCode> {
    if (200..300).contains(&r.status) {
        return Ok(());
    }
    Err(match (r.status, r.body["code"].as_str()) {
        // 422 already means refused exits on this API.
        (_, Some("INVALID_ACCOUNT")) => StatusCode::PRECONDITION_FAILED,
        // 409 already means a revision conflict on this API.
        (_, Some("MAX_DEVICES_REACHED")) => StatusCode::INSUFFICIENT_STORAGE,
        (429, _) => StatusCode::TOO_MANY_REQUESTS,
        _ => StatusCode::BAD_GATEWAY,
    })
}

/// Mullvad account numbers are 16 digits. Spaces are for display only.
pub fn number(account: &str) -> std::result::Result<&str, StatusCode> {
    if account.len() == 16 && account.bytes().all(|b| b.is_ascii_digit()) {
        Ok(account)
    } else {
        Err(StatusCode::BAD_REQUEST)
    }
}

pub fn ensure_key(key: &str) -> Result<()> {
    ensure!(
        key.len() == 44 && STANDARD.decode(key)?.len() == 32,
        "invalid WireGuard key"
    );
    Ok(())
}

pub fn network(text: &str, v6: bool) -> bool {
    text.parse::<ipnet::IpNet>()
        .is_ok_and(|n| matches!(n.addr(), IpAddr::V6(_)) == v6)
}

pub fn relay(r: &Value) -> Option<Value> {
    let text = |name: &str| r[name].as_str().unwrap_or_default();
    let hostname = text("hostname");
    let ok = r["type"] == "wireguard"
        && (1..=48).contains(&hostname.len())
        && hostname
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && ensure_key(text("pubkey")).is_ok()
        && text("ipv4_addr_in").parse::<Ipv4Addr>().is_ok();
    ok.then(|| {
        json!({
            "hostname": hostname,
            "country_code": text("country_code"),
            "country_name": text("country_name"),
            "city_code": text("city_code"),
            "city_name": text("city_name"),
            "provider": text("provider"),
            "owned": r["owned"] == true,
            "active": r["active"] == true,
            "daita": r["daita"] == true,
            "speed": r["network_port_speed"].as_u64().unwrap_or(0),
            "ipv4": text("ipv4_addr_in"),
            "pubkey": text("pubkey"),
        })
    })
}
