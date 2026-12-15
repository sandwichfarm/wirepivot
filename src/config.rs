use crate::rules;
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
    #[serde(default)]
    pub pools: Vec<PoolDef>,
    #[serde(default)]
    pub rules: Vec<Rule>,
    #[serde(default)]
    pub default_route: Route,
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
    /// Mullvad API origin for the console's relay browser. Empty turns it off.
    #[serde(default = "mullvad_api")]
    pub mullvad_api: String,
}
fn enabled() -> bool {
    true
}
fn mullvad_api() -> String {
    crate::mullvad::DEFAULT_API.to_owned()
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
    #[serde(default)]
    pub isolate: Isolate,
}
// Send each group of streams to an external SOCKS5 exit with its own made-up
// username and password. Tor keeps streams with different credentials on
// different circuits, so this separates clients, sites or connections there.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Isolate {
    #[default]
    Off,
    Client,
    Host,
    Connection,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    #[default]
    RoundRobin,
    Failover,
    // Earlier releases had a shared random window. It loads as plain random with
    // the schedule off, so an upgrade never starts closing sessions on its own.
    #[serde(alias = "random_time")]
    Random,
}
#[derive(Clone, Serialize, Deserialize, PartialEq, Debug)]
#[serde(default, deny_unknown_fields)]
pub struct Tuning {
    // Random only: close each session after a random lifetime between min and max.
    pub schedule: bool,
    #[serde(deserialize_with = "duration")]
    pub min: u64,
    #[serde(deserialize_with = "duration")]
    pub max: u64,
    pub interval: u64,
    pub timeout: u64,
    pub passes: u64,
    pub failures: u64,
    // Probe latency in milliseconds above which a ready exit counts as degraded. 0 is off.
    pub slow: u64,
    // Treat degraded exits as failed: failover moves off them and the warm pool replaces them.
    pub degraded: bool,
    // Most exits kept running at once. 0 keeps every exit warm.
    pub warm: u64,
    // Accepted from older state files. Failover no longer returns on its own.
    #[serde(skip_serializing)]
    pub hold: u64,
    pub total: u64,
    pub limit: u64,
    pub budget: u64,
    pub idle: u64,
    // Experimental. When an exit's tunnel is replaced by one with another WireGuard
    // identity, run both: the old one takes new sessions until the new one is ready,
    // then drains. Left out of state files while off, so older releases still load them.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub handover: bool,
    // How a strategy chooses among eligible exits. Left out of state files while
    // at their defaults, so older releases still load them.
    #[serde(skip_serializing_if = "unset")]
    pub select: Select,
    #[serde(skip_serializing_if = "unset")]
    pub spread: Level,
    #[serde(skip_serializing_if = "unset")]
    pub speed: Speed,
}
pub(crate) fn unset<T: Default + PartialEq>(value: &T) -> bool {
    *value == T::default()
}
// What a strategy prefers among the exits it may use.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Select {
    // The configured order, as before.
    #[default]
    Order,
    // An exit in another place than the last one.
    Spread,
    // Faster exits, by periodic download tests.
    Speed,
}
// How far apart two exits must be to count as diverse, finest first.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    City,
    #[default]
    Country,
    Continent,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Prefer {
    // More new connections to faster exits, in proportion to their speed.
    #[default]
    Weighted,
    // Every new connection to the fastest usable exit.
    Fastest,
}
pub const SPEED_URL: &str = "https://speed.cloudflare.com/__down?bytes=10000000";
// The periodic download test behind speed selection.
#[derive(Clone, Serialize, Deserialize, PartialEq, Debug)]
#[serde(default, deny_unknown_fields)]
pub struct Speed {
    pub url: String,
    // Seconds between tests of one exit.
    #[serde(deserialize_with = "duration")]
    pub every: u64,
    // Most megabytes read per test.
    pub size: u64,
    pub prefer: Prefer,
    // Mbps below which an exit is used only when nothing faster is usable. 0 is off.
    pub floor: u64,
}
impl Default for Speed {
    fn default() -> Self {
        Self {
            url: SPEED_URL.to_owned(),
            every: 1800,
            size: 10,
            prefer: Prefer::Weighted,
            floor: 0,
        }
    }
}
impl Default for Tuning {
    fn default() -> Self {
        Self {
            schedule: false,
            min: 600,
            max: 2700,
            interval: 5,
            timeout: 2,
            passes: 2,
            failures: 2,
            slow: 0,
            degraded: false,
            warm: 0,
            hold: 0,
            total: 4096,
            limit: 1024,
            budget: 4,
            idle: 300,
            handover: false,
            select: Select::Order,
            spread: Level::Country,
            speed: Speed::default(),
        }
    }
}
// Where a rule, or the default route, sends a connection.
#[derive(Clone, Serialize, Deserialize, Debug, PartialEq, Default)]
#[serde(rename_all = "snake_case")]
pub enum Route {
    // In a rule: skip later rules and use the default route. As the default
    // route: every exit, which is only valid while there are no pools.
    #[default]
    Default,
    Block,
    Pool(String),
    Exit(String),
}
// A pool's own rotation and health settings. Connection limits stay gateway-wide.
#[derive(Clone, Serialize, Deserialize, PartialEq, Debug)]
#[serde(default, deny_unknown_fields)]
pub struct Rotation {
    pub schedule: bool,
    #[serde(deserialize_with = "duration")]
    pub min: u64,
    #[serde(deserialize_with = "duration")]
    pub max: u64,
    pub warm: u64,
    pub interval: u64,
    pub timeout: u64,
    pub passes: u64,
    pub failures: u64,
    pub slow: u64,
    // Connect time limit in seconds for this pool's streams. 0 uses the
    // gateway's budget. Overlay networks such as Tor and I2P need longer.
    #[serde(skip_serializing_if = "unset")]
    pub budget: u64,
    #[serde(skip_serializing_if = "unset")]
    pub select: Select,
    #[serde(skip_serializing_if = "unset")]
    pub spread: Level,
    #[serde(skip_serializing_if = "unset")]
    pub speed: Speed,
}
impl Default for Rotation {
    fn default() -> Self {
        Self::from(&Tuning::default())
    }
}
impl From<&Tuning> for Rotation {
    fn from(t: &Tuning) -> Self {
        Self {
            schedule: t.schedule,
            min: t.min,
            max: t.max,
            warm: t.warm,
            interval: t.interval,
            timeout: t.timeout,
            passes: t.passes,
            failures: t.failures,
            slow: t.slow,
            budget: 0,
            select: t.select,
            spread: t.spread,
            speed: t.speed.clone(),
        }
    }
}
impl Rotation {
    // The gateway's tuning with this pool's settings in place.
    pub fn apply(&self, base: &Tuning) -> Tuning {
        Tuning {
            schedule: self.schedule,
            min: self.min,
            max: self.max,
            warm: self.warm,
            interval: self.interval,
            timeout: self.timeout,
            passes: self.passes,
            failures: self.failures,
            slow: self.slow,
            select: self.select,
            spread: self.spread,
            speed: self.speed.clone(),
            budget: if self.budget > 0 {
                self.budget
            } else {
                base.budget
            },
            ..base.clone()
        }
    }
}
// A named group of exits with its own rotation. Each exit is in one pool.
#[derive(Clone, Serialize, Deserialize, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct PoolDef {
    pub name: String,
    #[serde(default)]
    pub policy: Mode,
    #[serde(default)]
    pub rotation: Rotation,
    // HTTPS URLs or host:port connect checks. Empty uses the gateway's probes.
    #[serde(default)]
    pub probes: Vec<String>,
    // Members in priority order.
    #[serde(default)]
    pub exits: Vec<String>,
}
#[derive(Clone, Serialize, Deserialize, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    pub name: String,
    #[serde(default)]
    pub off: bool,
    // Names, *.suffixes, IP addresses or CIDRs. Empty matches any destination.
    #[serde(default)]
    pub hosts: Vec<String>,
    // Ports or ranges such as 9100-9199. Empty matches any port.
    #[serde(default)]
    pub ports: Vec<String>,
    // Client networks. Empty matches any client.
    #[serde(default)]
    pub clients: Vec<String>,
    // Narrow a pool to exits in these countries.
    #[serde(default)]
    pub countries: Vec<String>,
    pub to: Route,
    // Use the default route when the target has no usable exit. Off refuses.
    #[serde(default)]
    pub fallback: bool,
}
// Send some destinations to one new exit: put it in its own pool and add a rule
// for those hosts, in the same revision. Used for proxies to networks with their
// own names, such as .onion, so the exit never joins general rotation.
#[derive(Clone, Deserialize, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Dedicate {
    pub pool: String,
    pub hosts: Vec<String>,
    #[serde(default)]
    pub probes: Vec<String>,
    #[serde(default)]
    pub rotation: Option<Rotation>,
}
// The pool that keeps every other exit when the first pool is a dedicated one.
pub const MAIN_POOL: &str = "Main";
impl Dedicate {
    pub fn apply(self, policy: &mut Policy, id: &str) -> Result<()> {
        ensure!(
            (1..=16).contains(&self.hosts.len()) && self.pool != MAIN_POOL,
            "invalid dedicated route"
        );
        if policy.pools.is_empty() {
            // Keep today's routing for everything else in a pool of its own.
            policy.pools.push(PoolDef {
                name: MAIN_POOL.to_owned(),
                policy: policy.policy,
                rotation: Rotation::from(&policy.tuning),
                probes: vec![],
                exits: policy.order.iter().filter(|e| *e != id).cloned().collect(),
            });
            policy.default_route = Route::Pool(MAIN_POOL.to_owned());
        }
        if let Some(pool) = policy.pools.iter_mut().find(|p| p.name == self.pool) {
            pool.exits.push(id.to_owned());
        } else {
            let rotation = self
                .rotation
                .unwrap_or_else(|| Rotation::from(&policy.tuning));
            policy.pools.push(PoolDef {
                name: self.pool.clone(),
                policy: Mode::Failover,
                rotation,
                probes: self.probes,
                exits: vec![id.to_owned()],
            });
        }
        let to = Route::Pool(self.pool.clone());
        if !policy
            .rules
            .iter()
            .any(|r| r.to == to && r.hosts == self.hosts)
        {
            // First, so a broader rule further down never takes these names.
            policy.rules.insert(
                0,
                Rule {
                    name: self.pool,
                    off: false,
                    hosts: self.hosts,
                    ports: vec![],
                    clients: vec![],
                    countries: vec![],
                    to,
                    fallback: false,
                },
            );
        }
        Ok(())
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
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pools: Vec<PoolDef>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rules: Vec<Rule>,
    #[serde(default)]
    pub default_route: Route,
}
fn tuning(t: &Tuning) -> Result<()> {
    ensure!(
        t.min > 0 && t.min <= t.max && t.max <= 604_800,
        "invalid rotation range"
    );
    ensure!(
        t.timeout > 0
            && t.timeout < t.interval
            && t.interval <= 300
            && (1..=20).contains(&t.passes)
            && (1..=20).contains(&t.failures)
            && t.slow <= 60_000,
        "invalid health thresholds"
    );
    ensure!(
        t.limit > 0
            && t.limit <= t.total
            && t.total <= 1_000_000
            && (1..=120).contains(&t.budget)
            && (1..=86400).contains(&t.idle)
            && t.warm <= 128,
        "invalid limits"
    );
    let speed = &t.speed;
    ensure!(
        (60..=604_800).contains(&speed.every)
            && (1..=1000).contains(&speed.size)
            && speed.floor <= 100_000
            && speed.url.len() <= 2048,
        "invalid speed test settings"
    );
    probe(&speed.url).context("invalid speed test URL")?;
    Ok(())
}
pub(crate) fn label(s: &str, max: usize) -> bool {
    (1..=max).contains(&s.len()) && s.trim() == s && !s.chars().any(char::is_control)
}
impl Policy {
    pub fn validate(&self, ids: &[String]) -> Result<()> {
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
        tuning(&self.tuning)?;
        ensure!(self.pools.len() <= 32, "too many pools");
        let mut names = HashSet::new();
        let mut members = HashSet::new();
        for pool in &self.pools {
            ensure!(
                label(&pool.name, 32) && names.insert(pool.name.as_str()),
                "bad or duplicate pool name"
            );
            ensure!(
                pool.exits
                    .iter()
                    .all(|id| ids.contains(id) && members.insert(id.as_str())),
                "an exit must be in exactly one pool"
            );
            ensure!(pool.probes.len() <= 8, "too many pool probes");
            for probe in &pool.probes {
                rules::probe(probe)?;
            }
            tuning(&pool.rotation.apply(&self.tuning))?;
        }
        ensure!(
            self.pools.is_empty() || members.len() == ids.len(),
            "an exit must be in exactly one pool"
        );
        let target = |to: &Route| match to {
            Route::Pool(name) => names.contains(name.as_str()),
            Route::Exit(id) => ids.contains(id),
            Route::Default | Route::Block => true,
        };
        ensure!(
            match &self.default_route {
                Route::Default => self.pools.is_empty(),
                Route::Block => !self.pools.is_empty(),
                Route::Pool(_) => target(&self.default_route),
                Route::Exit(_) => false,
            },
            "invalid default route"
        );
        ensure!(self.rules.len() <= 64, "too many rules");
        for rule in &self.rules {
            ensure!(label(&rule.name, 64), "invalid rule name");
            ensure!(
                rule.hosts.len() <= 64
                    && rule.ports.len() <= 16
                    && rule.clients.len() <= 16
                    && rule.countries.len() <= 64,
                "too many rule patterns"
            );
            rules::Matcher::new(rule)?;
            ensure!(target(&rule.to), "rule target does not exist");
            ensure!(
                rule.countries.is_empty() || matches!(rule.to, Route::Pool(_)),
                "only a pool can be narrowed by country"
            );
            ensure!(
                !rule.fallback || matches!(rule.to, Route::Pool(_) | Route::Exit(_)),
                "only a pool or an exit can fall back"
            );
        }
        Ok(())
    }
}
// Parse 45s, 10m, 1h30m, 2h or 1d. A bare number is seconds.
pub fn parse_duration(text: &str) -> Option<u64> {
    let text = text.trim();
    if let Ok(n) = text.parse() {
        return Some(n);
    }
    let (mut total, mut digits, mut last) = (0u64, String::new(), u64::MAX);
    for c in text.chars() {
        if c.is_ascii_digit() {
            digits.push(c);
            continue;
        }
        let unit = match c {
            'd' => 86400,
            'h' => 3600,
            'm' => 60,
            's' => 1,
            _ => return None,
        };
        // Units must be given largest first, once each.
        if digits.is_empty() || unit >= last {
            return None;
        }
        last = unit;
        total = total.checked_add(digits.parse::<u64>().ok()?.checked_mul(unit)?)?;
        digits.clear();
    }
    (digits.is_empty() && last != u64::MAX).then_some(total)
}
fn duration<'de, D: serde::Deserializer<'de>>(d: D) -> Result<u64, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Value {
        Seconds(u64),
        Text(String),
    }
    match Value::deserialize(d)? {
        Value::Seconds(n) => Ok(n),
        Value::Text(s) => parse_duration(&s).ok_or_else(|| {
            serde::de::Error::custom("expected a duration such as 45s, 10m or 1h30m")
        }),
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
// CIDRs, or single addresses.
pub fn networks(list: &[String]) -> Result<Vec<IpNet>> {
    list.iter()
        .map(|s| {
            s.parse()
                .or_else(|_| s.parse::<std::net::IpAddr>().map(IpNet::from))
                .context("invalid CIDR")
        })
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
    let mut peer = String::new();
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
            ("[Peer]", "PublicKey") => peer = v.to_owned(),
            ("[Interface]", "Address" | "MTU" | "ListenPort")
            | ("[Peer]", "Endpoint" | "PresharedKey" | "PersistentKeepalive") => (),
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
    // Providers such as Mullvad reuse one device key for every server. Only the
    // same key towards the same peer is a duplicate tunnel.
    let key = key.context("private key missing")?;
    Ok(format!("{key}\0{peer}"))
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
            ensure!(
                e.isolate == Isolate::Off || (e.wg_config.is_none() && e.auth_file.is_none()),
                "isolation needs an external exit without credentials"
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
            }
        }
        let base = Policy {
            revision: 1,
            policy: self.policy,
            tuning: self.tuning.clone(),
            order: ids.clone(),
            disabled: vec![],
            pools: self.pools.clone(),
            rules: self.rules.clone(),
            default_route: self.default_route.clone(),
        };
        base.validate(&ids)?;
        Ok(base)
    }
}
