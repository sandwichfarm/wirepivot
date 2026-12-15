//! An inventory is prepared and checked in isolation before it replaces a live pool.
use crate::{
    clients::{self, Label},
    config::{self, Dedicate, Exit, Isolate, Policy, Route, Settings},
    gateway::Gateway,
    pool::{Pool, Worker},
    protocol::Access,
    worker::{self, Backend, Runtime},
};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    io::Write,
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};
use tempfile::NamedTempFile;

const MAX_STATE: usize = 16 * 1024 * 1024;
const FIRST_PORT: u16 = 12001;

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Definition {
    pub id: String,
    pub city: String,
    pub country: String,
    pub socks: String,
    pub managed: bool,
    // Left out while off, so older releases still load the file.
    #[serde(default, skip_serializing_if = "config::unset")]
    pub isolate: Isolate,
    // Profile contents or username:password. Never serialize this type to the API.
    #[serde(default)]
    pub secret: String,
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Edit {
    Add {
        exit: Definition,
        // Give the new exit its own pool and a rule for these hosts.
        #[serde(default)]
        route: Option<Box<Dedicate>>,
    },
    Edit {
        exit: Definition,
        #[serde(default)]
        clear_credentials: bool,
    },
    Remove {
        id: String,
    },
    // Several uploaded profiles, added in one revision or not at all.
    Import {
        exits: Vec<Definition>,
    },
}

impl Edit {
    // The dedicated route of an added exit, with the exit's ID.
    pub fn dedicate(&mut self) -> Option<(Dedicate, String)> {
        match self {
            Self::Add { exit, route } => route.take().map(|r| (*r, exit.id.clone())),
            _ => None,
        }
    }
    pub fn apply(self, mut entries: Vec<Definition>) -> Result<Vec<Definition>> {
        match self {
            Self::Add { exit, .. } => entries.push(exit),
            Self::Edit {
                mut exit,
                clear_credentials,
            } => {
                let old = entries
                    .iter_mut()
                    .find(|e| e.id == exit.id)
                    .ok_or_else(|| anyhow::anyhow!("unknown exit"))?;
                ensure!(old.managed == exit.managed, "cannot change exit type");
                if clear_credentials {
                    ensure!(
                        !exit.managed && exit.secret.is_empty(),
                        "invalid credential removal"
                    );
                } else if exit.secret.is_empty() {
                    ensure!(
                        exit.managed || old.secret.is_empty() || old.socks == exit.socks,
                        "re-enter credentials for a new address"
                    );
                    exit.secret = std::mem::take(&mut old.secret);
                }
                *old = exit;
            }
            Self::Import { exits } => {
                ensure!(!exits.is_empty(), "nothing to import");
                entries.extend(exits)
            }
            Self::Remove { id } => {
                let count = entries.len();
                entries.retain(|e| e.id != id);
                ensure!(entries.len() < count, "unknown exit");
            }
        }
        Ok(entries)
    }
}

/// Give managed exits without a SOCKS address a free loopback port.
pub fn assign_ports(entries: &mut [Definition], cfg: &Settings) {
    let taken: HashSet<u16> = cfg
        .exits
        .iter()
        .map(|e| e.socks.as_str())
        .chain(entries.iter().map(|e| e.socks.as_str()))
        .filter_map(|s| s.parse::<std::net::SocketAddr>().ok())
        .chain(std::iter::once(cfg.listen))
        .chain(cfg.admin.as_ref().map(|a| a.listen))
        .map(|a| a.port())
        .collect();
    let mut ports = (FIRST_PORT..=u16::MAX)
        .filter(|p| !taken.contains(p) && std::net::TcpListener::bind(("127.0.0.1", *p)).is_ok());
    for e in entries
        .iter_mut()
        .filter(|e| e.managed && e.socks.is_empty())
    {
        // Ports only increase, so one never repeats within a batch.
        if let Some(port) = ports.next() {
            e.socks = format!("127.0.0.1:{port}");
        }
    }
}

#[derive(Serialize, Deserialize)]
pub struct Saved {
    #[serde(flatten)]
    pub policy: Policy,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub client_endpoint: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub web_exits: Vec<Definition>,
    // Left out while empty, so older releases still load the file.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub client_labels: Vec<Label>,
}
impl Saved {
    pub fn load(file: &Path) -> Result<Option<Self>> {
        if !file.try_exists()? {
            return Ok(None);
        }
        let saved: Self = serde_json::from_str(&config::read_limit(file, true, MAX_STATE)?)
            .map_err(|_| anyhow::anyhow!("invalid admin state"))?;
        saved.policy.validate(&saved.policy.order)?;
        ensure!(
            crate::endpoint::valid(&saved.client_endpoint),
            "invalid client endpoint"
        );
        clients::check(&saved.client_labels)?;
        Ok(Some(saved))
    }
    pub fn persist(&self, file: &Path) -> Result<()> {
        let bytes = serde_json::to_vec(self)?;
        ensure!(bytes.len() <= MAX_STATE, "state too large");
        let mut tmp = NamedTempFile::new_in(file.parent().unwrap())?;
        tmp.write_all(&bytes)?;
        tmp.as_file().sync_all()?;
        tmp.persist(file)?;
        Ok(())
    }
}

pub struct Inventory {
    pub service: Arc<Gateway>,
    pub web: Vec<Definition>,
    pub client_endpoint: Mutex<String>,
    pub client_labels: Mutex<Vec<Label>>,
}
// Changes that take effect when a prepared inventory goes live.
pub struct Plan {
    pub policy: Policy,
    workers: Option<Vec<Worker>>,
    start: Vec<Arc<Backend>>,
    retire: Vec<Arc<Backend>>,
    runtime: Arc<Runtime>,
}
impl Plan {
    // Swap the exit list in one step. Surviving exits keep their live state,
    // and new workers for a WireGuard identity wait for the old one to stop.
    pub fn activate(self, service: &Gateway) {
        let handover = self.policy.tuning.handover;
        if let Some(mut workers) = self.workers {
            let mut p = service.pool.lock().unwrap();
            let before: Vec<_> = p.workers.iter().filter_map(|w| w.standby.clone()).collect();
            for w in &mut workers {
                if let Some(i) = w.backend.as_ref().and_then(|b| p.find(b)) {
                    let (city, country) =
                        (std::mem::take(&mut w.city), std::mem::take(&mut w.country));
                    *w = Worker {
                        city,
                        country,
                        ..p.workers[i].clone()
                    };
                } else if let Some(j) = p.workers.iter().position(|o| o.id == w.id && o.managed)
                    && handover
                    && p.routable(j)
                {
                    // Handover: a replaced tunnel keeps serving new sessions until its
                    // successor is ready. One with the same identity cannot overlap.
                    let standby = p.standby(j).or(p.workers[j].backend.as_ref()).cloned();
                    let identity = |b: Option<&Arc<Backend>>| b.and_then(|b| b.identity.clone());
                    if identity(standby.as_ref()) != identity(w.backend.as_ref()) {
                        standby.iter().for_each(|b| b.hold());
                        w.standby = standby;
                    }
                }
            }
            // A standby no exit still uses, after a removal or a second edit, drains now.
            before
                .iter()
                .filter(|b| {
                    !workers
                        .iter()
                        .any(|w| w.standby.as_ref().is_some_and(|s| Arc::ptr_eq(s, b)))
                })
                .for_each(|b| b.release());
            p.reconfigure(workers, self.policy);
        }
        // A WireGuard identity or worker port may belong to any draining worker,
        // including one removed by an earlier edit, so new workers wait for all of them.
        let mut retiring = service.retiring.lock().unwrap();
        retiring.retain(|b| !b.is_stopped());
        for b in self.retire {
            b.retire();
            retiring.push(b)
        }
        for b in self.start {
            let pool = service.pool.clone();
            let (runtime, failed) = (self.runtime.clone(), service.failed.clone());
            // With handover, wait only for a draining worker this one would fight
            // over a WireGuard identity or a SOCKS port. Without it, wait for all.
            let after = retiring
                .iter()
                .filter(|o| {
                    b.managed()
                        && o.managed()
                        && (!handover || o.identity == b.identity || o.endpoint == b.endpoint)
                })
                .cloned()
                .collect();
            tokio::spawn(b.run(pool, after, runtime, failed));
        }
    }
}
impl Inventory {
    pub fn saved(&self, policy: Policy) -> Saved {
        Saved {
            policy,
            web_exits: self.web.clone(),
            client_endpoint: self.client_endpoint.lock().unwrap().clone(),
            client_labels: self.client_labels.lock().unwrap().clone(),
        }
    }

    pub async fn prepare(
        mut cfg: Settings,
        saved: Option<Saved>,
        previous: Option<&Inventory>,
    ) -> Result<(Arc<Self>, Plan)> {
        let (policy, web, client_endpoint, client_labels) = match saved {
            Some(data) => (
                Some(data.policy),
                data.web_exits,
                data.client_endpoint,
                data.client_labels,
            ),
            None => (None, Vec::new(), String::new(), Vec::new()),
        };
        let mut files = HashMap::new();
        if cfg.admin.as_ref().is_some_and(|a| a.web_exits) {
            ensure!(cfg.exits.len() + web.len() <= 128, "too many exits");
            for entry in &web {
                ensure!(
                    entry.city.len() <= 128
                        && entry.country.len() <= 64
                        && entry.socks.len() <= 255,
                    "exit field too long"
                );
                let mut wg_config = None;
                let mut auth_file = None;
                if entry.managed || !entry.secret.is_empty() {
                    let mut file = NamedTempFile::new()?;
                    file.write_all(entry.secret.as_bytes())?;
                    if entry.managed {
                        wg_config = Some(file.path().to_owned());
                    } else {
                        auth_file = Some(file.path().to_owned());
                    }
                    files.insert(entry.id.clone(), file);
                }
                cfg.exits.push(Exit {
                    id: entry.id.clone(),
                    city: entry.city.clone(),
                    country: entry.country.clone(),
                    socks: entry.socks.clone(),
                    wg_config,
                    auth_file,
                    isolate: entry.isolate,
                });
            }
        }
        let base = cfg.validate()?;
        let mut policy = policy.unwrap_or_else(|| base.clone());
        // Retain routing choices by ID across edits and startup inventory changes.
        policy.order.retain(|id| base.order.contains(id));
        policy.disabled.retain(|id| base.order.contains(id));
        for pool in &mut policy.pools {
            pool.exits.retain(|id| base.order.contains(id));
        }
        // New exits join the default route's pool, or the first pool.
        let home = match &policy.default_route {
            Route::Pool(name) => policy.pools.iter().position(|p| &p.name == name),
            _ => None,
        }
        .unwrap_or(0);
        for id in &base.order {
            if !policy.order.contains(id) {
                policy.order.push(id.clone());
            }
            if !policy.pools.iter().any(|p| p.exits.contains(id))
                && let Some(pool) = policy.pools.get_mut(home)
            {
                pool.exits.push(id.clone())
            }
        }
        policy.validate(&base.order)?;
        let old: Vec<Arc<Backend>> = previous.map_or_else(Vec::new, |inv| {
            let p = inv.service.pool.lock().unwrap();
            p.workers.iter().filter_map(|w| w.backend.clone()).collect()
        });
        // Workers that hold a port until they stop: the live ones and those still draining.
        let busy: Vec<Arc<Backend>> = old
            .iter()
            .cloned()
            .chain(previous.into_iter().flat_map(|inv| {
                let r = inv.service.retiring.lock().unwrap();
                r.iter()
                    .filter(|b| !b.is_stopped())
                    .cloned()
                    .collect::<Vec<_>>()
            }))
            .collect();
        let mut workers = Vec::new();
        let mut start = Vec::new();
        for i in 0..cfg.exits.len() {
            let e = cfg.exits[i].clone();
            let key = Backend::key(&cfg, i)?;
            let same = old.iter().find(|b| b.id == e.id && b.key == key).cloned();
            let backend = match same {
                Some(b) => b,
                None => {
                    // Handover: a new tunnel whose port is still held runs beside the old
                    // one on a spare port of the same host, unless they share an identity.
                    let identity = e
                        .wg_config
                        .as_deref()
                        .and_then(|p| config::validate_wg(p).ok());
                    if let Ok(mut addr) = e.socks.parse::<std::net::SocketAddr>()
                        && policy.tuning.handover
                        && identity.is_some()
                        && busy.iter().any(|b| b.endpoint == e.socks)
                        && !busy.iter().any(|b| b.identity == identity)
                    {
                        addr.set_port(0);
                        let spare = std::net::TcpListener::bind(addr)?.local_addr()?;
                        cfg.exits[i].socks = spare.to_string();
                    }
                    let mut b = Backend::prepare(&cfg, i).await?;
                    cfg.exits[i].socks = e.socks.clone();
                    b.key = key;
                    b.keep(files.remove(&e.id));
                    let b = Arc::new(b);
                    start.push(b.clone());
                    b
                }
            };
            let mut w = Worker::new(
                e.id.clone(),
                e.city.clone(),
                e.country.clone(),
                backend.managed(),
            );
            w.backend = Some(backend);
            workers.push(w);
        }
        let retire = old
            .into_iter()
            .filter(|o| {
                !workers
                    .iter()
                    .any(|w| w.backend.as_ref().is_some_and(|b| Arc::ptr_eq(b, o)))
            })
            .collect();
        let runtime = Arc::new(Runtime {
            urls: cfg
                .probe_urls
                .iter()
                .map(|s| config::probe(s))
                .collect::<Result<_>>()?,
            tls: worker::connector(&cfg)?,
            drain: Duration::from_secs(cfg.drain_seconds.unwrap_or(30)),
        });
        let (service, workers) = match previous {
            Some(inv) => (inv.service.clone(), Some(workers)),
            None => {
                let access = Access {
                    auth: cfg.client_auth.as_deref().map(config::auth).transpose()?,
                    domains: cfg.allow_domains,
                    private: config::networks(&cfg.allow_private)?,
                };
                let pool = Pool::new(policy.clone(), workers);
                (
                    Arc::new(Gateway::new(Arc::new(Mutex::new(pool)), access)),
                    None,
                )
            }
        };
        let plan = Plan {
            policy,
            workers,
            start,
            retire,
            runtime,
        };
        Ok((
            Arc::new(Self {
                service,
                web,
                client_endpoint: Mutex::new(client_endpoint),
                client_labels: Mutex::new(client_labels),
            }),
            plan,
        ))
    }
}
