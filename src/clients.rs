//! Who connects through the gateway. The proxy has one shared credential, so a
//! client is known only by its address. Counters live in memory and start again
//! with the process. Labels are saved with the admin state.
use crate::pool::now;
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    net::IpAddr,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

// Idle clients beyond this many are forgotten, least recently seen first.
pub const KEEP: usize = 512;
pub const MAX_LABELS: usize = 256;

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Label {
    pub address: IpAddr,
    pub name: String,
}
pub fn check(labels: &[Label]) -> Result<()> {
    let mut addresses = HashSet::new();
    let mut names = HashSet::new();
    ensure!(labels.len() <= MAX_LABELS, "too many client labels");
    for l in labels {
        ensure!(
            crate::config::label(&l.name, 32)
                && l.address == l.address.to_canonical()
                && addresses.insert(l.address)
                && names.insert(l.name.as_str()),
            "bad or duplicate client label"
        );
    }
    Ok(())
}
// Set, rename or (with an empty name) remove one client's label.
pub fn relabel(mut labels: Vec<Label>, address: IpAddr, name: &str) -> Result<Vec<Label>> {
    let address = address.to_canonical();
    labels.retain(|l| l.address != address);
    if !name.is_empty() {
        labels.push(Label {
            address,
            name: name.to_owned(),
        });
    }
    check(&labels)?;
    Ok(labels)
}

struct Seen {
    sessions: u64,
    connections: u64,
    blocked: u64,
    first: u64,
    last: u64,
    // The rule that routed the latest connection. Empty means the default route.
    route: String,
    bytes: Arc<AtomicU64>,
}
#[derive(Serialize, Debug, PartialEq)]
pub struct Client {
    pub address: IpAddr,
    pub name: String,
    pub sessions: u64,
    pub connections: u64,
    pub blocked: u64,
    pub bytes: u64,
    pub first: u64,
    pub last: u64,
    pub route: String,
}
#[derive(Default)]
pub struct Clients(Mutex<HashMap<IpAddr, Seen>>);
// One open connection. It stays counted until it is dropped.
pub struct Visit<'a> {
    clients: &'a Clients,
    address: IpAddr,
    pub bytes: Arc<AtomicU64>,
}
impl Clients {
    pub fn visit(&self, address: IpAddr, route: String) -> Visit<'_> {
        let address = address.to_canonical();
        let mut map = self.0.lock().unwrap();
        if !map.contains_key(&address) && map.len() >= KEEP {
            let idle = map
                .iter()
                .filter(|(_, s)| s.sessions == 0)
                .min_by_key(|(_, s)| s.last)
                .map(|(a, _)| *a);
            idle.map(|a| map.remove(&a));
        }
        let t = now();
        let seen = map.entry(address).or_insert_with(|| Seen {
            sessions: 0,
            connections: 0,
            blocked: 0,
            first: t,
            last: t,
            route: String::new(),
            bytes: Arc::default(),
        });
        seen.sessions += 1;
        seen.connections += 1;
        seen.last = t;
        seen.route = route;
        Visit {
            clients: self,
            address,
            bytes: seen.bytes.clone(),
        }
    }
    // Seen clients and labelled ones, open sessions first, then the most recent.
    pub fn list(&self, labels: &[Label]) -> Vec<Client> {
        let map = self.0.lock().unwrap();
        let name = |a: &IpAddr| {
            labels
                .iter()
                .find(|l| l.address == *a)
                .map_or_else(String::new, |l| l.name.clone())
        };
        let mut out: Vec<Client> = map
            .iter()
            .map(|(a, s)| Client {
                address: *a,
                name: name(a),
                sessions: s.sessions,
                connections: s.connections,
                blocked: s.blocked,
                bytes: s.bytes.load(Ordering::Relaxed),
                first: s.first,
                last: s.last,
                route: s.route.clone(),
            })
            .collect();
        out.extend(
            labels
                .iter()
                .filter(|l| !map.contains_key(&l.address))
                .map(|l| Client {
                    address: l.address,
                    name: l.name.clone(),
                    sessions: 0,
                    connections: 0,
                    blocked: 0,
                    bytes: 0,
                    first: 0,
                    last: 0,
                    route: String::new(),
                }),
        );
        out.sort_by(|a, b| {
            (b.sessions > 0, b.last, &a.name, a.address).cmp(&(
                a.sessions > 0,
                a.last,
                &b.name,
                b.address,
            ))
        });
        out
    }
}
impl Visit<'_> {
    // A rule blocked the connection.
    pub fn block(&self) {
        let mut map = self.clients.0.lock().unwrap();
        map.get_mut(&self.address).unwrap().blocked += 1;
    }
}
impl Drop for Visit<'_> {
    fn drop(&mut self) {
        let mut map = self.clients.0.lock().unwrap();
        let seen = map.get_mut(&self.address).unwrap();
        seen.sessions -= 1;
        seen.last = now();
    }
}
