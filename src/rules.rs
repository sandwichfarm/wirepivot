//! Rule matching and per-pool probe targets. Policies are validated with these
//! parsers, so a live pool can compile its rules without failing.
use crate::{
    config::{self, Rule},
    protocol::Target,
};
use anyhow::{Context, Result, ensure};
use axum::http::Uri;
use ipnet::IpNet;
use std::net::IpAddr;

#[derive(Debug)]
enum Host {
    // An exact name.
    Name(String),
    // Subdomains of a name, from *.example.com. The name itself does not match.
    Suffix(String),
    Net(IpNet),
}
fn host(text: &str) -> Result<Host> {
    if let Ok(net) = text.parse::<IpNet>() {
        return Ok(Host::Net(net.trunc()));
    }
    if let Ok(ip) = text.parse::<IpAddr>() {
        return Ok(Host::Net(IpNet::from(ip)));
    }
    let name = text.to_ascii_lowercase();
    let (rest, suffix) = match name.strip_prefix("*.") {
        Some(rest) => (rest.to_owned(), true),
        None => (name, false),
    };
    ensure!(
        rest.len() <= 253
            && rest.split('.').all(|s| {
                (1..=63).contains(&s.len())
                    && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            }),
        "invalid host pattern"
    );
    Ok(if suffix {
        Host::Suffix(format!(".{rest}"))
    } else {
        Host::Name(rest)
    })
}
fn ports(text: &str) -> Result<(u16, u16)> {
    let (a, b) = text.split_once('-').unwrap_or((text, text));
    let (a, b): (u16, u16) = (a.trim().parse()?, b.trim().parse()?);
    ensure!(a > 0 && a <= b, "invalid port range");
    Ok((a, b))
}
#[derive(Debug)]
pub struct Matcher {
    hosts: Vec<Host>,
    ports: Vec<(u16, u16)>,
    clients: Vec<IpNet>,
}
impl Matcher {
    pub fn new(rule: &Rule) -> Result<Self> {
        ensure!(
            rule.countries
                .iter()
                .all(|c| c.len() == 2 && c.bytes().all(|b| b.is_ascii_lowercase())),
            "use lower-case two-letter country codes"
        );
        Ok(Self {
            hosts: rule.hosts.iter().map(|h| host(h)).collect::<Result<_>>()?,
            ports: rule.ports.iter().map(|p| ports(p)).collect::<Result<_>>()?,
            clients: config::networks(&rule.clients)?,
        })
    }
    // Every condition that is set must match. A destination matches any one pattern.
    pub fn matches(&self, target: &Target, client: Option<IpAddr>) -> bool {
        let ip = target
            .host
            .parse::<IpAddr>()
            .ok()
            .map(|ip| ip.to_canonical());
        let name = target.host.to_ascii_lowercase();
        let name = name.trim_end_matches('.');
        let host = self.hosts.is_empty()
            || self.hosts.iter().any(|h| match (h, ip) {
                (Host::Net(net), Some(ip)) => net.contains(&ip),
                (Host::Name(n), None) => n == name,
                (Host::Suffix(s), None) => name.ends_with(s.as_str()),
                _ => false,
            });
        let port = self.ports.is_empty()
            || self
                .ports
                .iter()
                .any(|&(a, b)| (a..=b).contains(&target.port));
        let client = self.clients.is_empty()
            || client.is_some_and(|c| self.clients.iter().any(|n| n.contains(&c.to_canonical())));
        host && port && client
    }
}
// How a pool checks its exits when the gateway's HTTPS probes cannot reach them.
#[derive(Clone, Debug)]
pub enum Probe {
    Https(Uri),
    // Passes when the exit opens a connection to this host and port.
    Connect(Target),
}
pub fn probe(text: &str) -> Result<Probe> {
    if text.starts_with("https://") {
        return Ok(Probe::Https(config::probe(text)?));
    }
    let a: axum::http::uri::Authority = text.parse()?;
    let port = a.port_u16().context("a connect check needs a port")?;
    let host = a.host().trim_matches(['[', ']']).to_owned();
    ensure!(
        port > 0 && !text.contains('@') && !host.is_empty() && host.len() <= 253,
        "invalid connect check"
    );
    Ok(Probe::Connect(Target { host, port }))
}
