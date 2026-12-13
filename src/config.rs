use anyhow::{Context, Result, ensure};
use axum::http::Uri;
use ipnet::IpNet;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs::OpenOptions,
    io::Read,
    net::SocketAddr,
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
};

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    pub listen: SocketAddr,
    pub drain_seconds: Option<u64>,
    pub client_auth: Option<PathBuf>,
    #[serde(default)]
    pub clients: Vec<String>,
    #[serde(default)]
    pub allow_anonymous: bool,
    #[serde(default)]
    pub allow_private: Vec<String>,
    #[serde(default)]
    pub allow_domains: bool,
    pub wireproxy: Option<PathBuf>,
    pub probe_urls: Vec<String>,
    pub probe_ca: Option<PathBuf>,
    #[serde(default)]
    pub exits: Vec<Exit>,
    #[serde(default)]
    pub policy: Mode,
    #[serde(default)]
    pub tuning: Tuning,
    pub admin: Option<Admin>,
}
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Admin {
    pub listen: SocketAddr,
    pub token_file: PathBuf,
    pub state_file: PathBuf,
    #[serde(default = "enabled")]
    pub web_exits: bool,
}
fn enabled() -> bool {
    true
}
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Exit {
    pub id: String,
    pub socks: String,
    pub wg_config: Option<PathBuf>,
    pub auth_file: Option<PathBuf>,
    #[serde(default)]
    pub city: String,
    #[serde(default)]
    pub country: String,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    #[default]
    RoundRobin,
    Failover,
    Random,
    RandomTime,
}
#[derive(Clone, Serialize, Deserialize, PartialEq, Debug)]
#[serde(default, deny_unknown_fields)]
pub struct Tuning {
    pub min: u64,
    pub max: u64,
    pub interval: u64,
    pub timeout: u64,
    pub passes: u64,
    pub hold: u64,
    pub total: u64,
    pub limit: u64,
    pub budget: u64,
    pub idle: u64,
}
impl Default for Tuning {
    fn default() -> Self {
        Self {
            min: 15,
            max: 45,
            interval: 5,
            timeout: 2,
            passes: 2,
            hold: 10,
            total: 4096,
            limit: 1024,
            budget: 4,
            idle: 300,
        }
    }
}
#[derive(Clone, Serialize, Deserialize, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Policy {
    pub revision: u64,
    pub policy: Mode,
    pub tuning: Tuning,
    pub order: Vec<String>,
    pub disabled: Vec<String>,
}
impl Policy {
    pub fn validate(&self, ids: &[String]) -> Result<()> {
        let t = &self.tuning;
        ensure!(self.revision > 0, "invalid revision");
        ensure!(
            self.order.len() == ids.len() && ids.iter().all(|i| self.order.contains(i)),
            "invalid exit order"
        );
        ensure!(
            self.disabled.iter().all(|i| ids.contains(i))
                && (ids.is_empty() || ids.iter().any(|i| !self.disabled.contains(i))),
            "invalid disabled exits"
        );
        ensure!(
            t.min > 0 && t.min <= t.max && t.max <= 86400,
            "invalid rotation range"
        );
        ensure!(
            t.timeout > 0
                && t.timeout < t.interval
                && t.interval <= 300
                && (1..=20).contains(&t.passes)
                && t.hold <= 3600,
            "invalid health thresholds"
        );
        ensure!(
            t.limit > 0
                && t.limit <= t.total
                && t.total <= 1_000_000
                && (1..=120).contains(&t.budget)
                && (1..=86400).contains(&t.idle),
            "invalid limits"
        );
        Ok(())
    }
}
pub fn read(path: &Path, private: bool) -> Result<String> {
    read_limit(path, private, 65536)
}
pub(crate) fn read_limit(path: &Path, private: bool, limit: usize) -> Result<String> {
    let f = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let meta = f.metadata()?;
    ensure!(
        meta.is_file() && (!private || meta.permissions().mode() & 0o077 == 0),
        "expected a regular file, secrets must be owner-only"
    );
    let mut s = String::new();
    f.take(limit as u64 + 1).read_to_string(&mut s)?;
    ensure!(s.len() <= limit, "file too large");
    Ok(s)
}
pub fn auth(path: &Path) -> Result<String> {
    let auth = read(path, true)?.trim_end().to_owned();
    let (user, pw) = auth.split_once(':').context("expected user:password")?;
    ensure!(
        !user.is_empty()
            && user.len() <= 255
            && (12..=255).contains(&pw.len())
            && auth.bytes().all(|b| b.is_ascii_graphic()),
        "invalid credentials"
    );
    Ok(auth)
}
pub fn networks(list: &[String]) -> Result<Vec<IpNet>> {
    list.iter()
        .map(|s| s.parse().context("invalid CIDR"))
        .collect()
}
pub fn probe(s: &str) -> Result<Uri> {
    let uri: Uri = s.parse()?;
    ensure!(
        uri.scheme_str() == Some("https")
            && uri.host().is_some_and(|host| host.len() <= 253)
            && uri.path_and_query().is_some()
            && !uri.authority().unwrap().as_str().contains('@')
            && uri.port_u16() != Some(0),
        "invalid HTTPS probe"
    );
    Ok(uri)
}
pub fn validate_wg(path: &Path) -> Result<String> {
    ensure!(
        path.is_absolute()
            && path
                .to_str()
                .context("non-UTF8 path")?
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"/-._".contains(&b)),
        "use an absolute, simple WireGuard path"
    );
    let data = read(path, true)?;
    let (mut section, mut key, mut dns, mut full, mut peers) = ("", None, false, false, 0);
    for raw in data.lines() {
        let line = raw.split('#').next().unwrap().trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') {
            ensure!(
                matches!(line, "[Interface]" | "[Peer]"),
                "unsupported WireGuard section"
            );
            section = line;
            if section == "[Peer]" {
                peers += 1
            }
            continue;
        }
        let (k, v) = line.split_once('=').context("invalid WireGuard entry")?;
        let v = v.trim();
        ensure!(
            !v.is_empty() && !v.contains('$'),
            "missing value or environment expansion"
        );
        match (section, k.trim()) {
            ("[Interface]", "PrivateKey") => {
                ensure!(key.replace(v.to_owned()).is_none(), "duplicate private key");
            }
            ("[Interface]", "DNS") => {
                dns = v
                    .split(',')
                    .all(|addr| addr.trim().parse::<std::net::IpAddr>().is_ok())
            }
            ("[Interface]", "Address" | "MTU" | "ListenPort")
            | ("[Peer]", "PublicKey" | "Endpoint" | "PresharedKey" | "PersistentKeepalive") => (),
            ("[Peer]", "AllowedIPs") => {
                full = v
                    .split(',')
                    .any(|ip| matches!(ip.trim(), "0.0.0.0/0" | "::/0"))
            }
            _ => anyhow::bail!("unsupported WireGuard setting"),
        }
    }
    ensure!(
        dns && full && peers == 1,
        "require tunnel DNS, a default route and one peer per managed exit"
    );
    key.context("private key missing")
}
impl Settings {
    pub fn load(path: &Path) -> Result<Self> {
        let cfg: Self = toml::from_str(&read(path, false)?)
            .map_err(|e| anyhow::anyhow!("invalid configuration: {}", e.message()))?;
        Ok(cfg)
    }
    pub fn validate(&self) -> Result<Policy> {
        ensure!(
            self.drain_seconds.unwrap_or(30) <= 86400,
            "invalid shutdown grace period"
        );
        ensure!(
            self.exits.len() <= 128
                && self.listen.port() != 0
                && (!self.exits.is_empty() || self.admin.as_ref().is_some_and(|a| a.web_exits)),
            "expected a listener and up to 128 exits, at least one unless admin exit editing is enabled"
        );
        ensure!(
            self.client_auth.is_some() || self.listen.ip().is_loopback() && self.allow_anonymous,
            "authentication required"
        );
        ensure!(
            self.listen.ip().is_loopback() || !self.clients.is_empty(),
            "set permitted client networks"
        );
        networks(&self.clients)?;
        networks(&self.allow_private)?;
        ensure!(
            (1..=8).contains(&self.probe_urls.len()),
            "provide 1–8 HTTPS probes"
        );
        for url in &self.probe_urls {
            probe(url)?;
        }
        let mut addresses = HashSet::from([self.listen.to_string()]);
        let mut keys = HashSet::new();
        let mut ids = Vec::new();
        if let Some(admin) = &self.admin {
            ensure!(
                admin.listen.ip().is_loopback()
                    && admin.listen.port() != 0
                    && addresses.insert(admin.listen.to_string())
                    && admin.state_file.is_absolute(),
                "invalid admin configuration"
            );
        }
        for e in &self.exits {
            ensure!(
                (1..=48).contains(&e.id.len())
                    && e.id
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
                    && !ids.contains(&e.id),
                "bad or duplicate exit id"
            );
            ids.push(e.id.clone());
            let a: axum::http::uri::Authority = e.socks.parse()?;
            ensure!(
                a.port_u16().unwrap_or(0) > 0
                    && !a.host().is_empty()
                    && !e.socks.contains('@')
                    && addresses.insert(e.socks.to_ascii_lowercase()),
                "bad or duplicate SOCKS address"
            );
            if let Some(path) = &e.wg_config {
                ensure!(
                    e.auth_file.is_none()
                        && e.socks.parse::<SocketAddr>()?.ip().is_loopback()
                        && self.wireproxy.as_ref().is_some_and(|p| p.is_absolute()),
                    "managed exits require loopback and an absolute wireproxy path"
                );
                ensure!(
                    keys.insert(validate_wg(path)?),
                    "duplicate WireGuard identity"
                );
            } else {
                ensure!(
                    e.auth_file.is_some()
                        || e.socks
                            .parse::<SocketAddr>()
                            .is_ok_and(|s| s.ip().is_loopback()),
                    "remote upstream requires credentials"
                );
            }
        }
        let base = Policy {
            revision: 1,
            policy: self.policy,
            tuning: self.tuning.clone(),
            order: ids.clone(),
            disabled: vec![],
        };
        base.validate(&ids)?;
        Ok(base)
    }
}
