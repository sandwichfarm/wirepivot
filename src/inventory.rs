//! An inventory is prepared and checked in isolation before it replaces a live pool.
use crate::{
    config::{self, Exit, Policy, Settings},
    gateway::Gateway,
    pool::{Pool, Worker},
    protocol::Access,
    worker::Backend,
};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    io::Write,
    path::Path,
    sync::{Arc, Mutex, atomic::AtomicU64},
};
use tempfile::NamedTempFile;

const MAX_STATE: usize = 16 * 1024 * 1024;

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Definition {
    pub id: String,
    pub city: String,
    pub country: String,
    pub socks: String,
    pub managed: bool,
    // Profile contents or username:password. Never serialize this type to the API.
    #[serde(default)]
    pub secret: String,
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Edit {
    Add {
        exit: Definition,
    },
    Edit {
        exit: Definition,
        #[serde(default)]
        clear_credentials: bool,
    },
    Remove {
        id: String,
    },
}

impl Edit {
    pub fn apply(self, mut entries: Vec<Definition>) -> Result<Vec<Definition>> {
        match self {
            Self::Add { exit } => entries.push(exit),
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
            Self::Remove { id } => {
                let count = entries.len();
                entries.retain(|e| e.id != id);
                ensure!(entries.len() < count, "unknown exit");
            }
        }
        Ok(entries)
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
    // Managed workers need these same private paths when supervised and restarted.
    _files: Vec<NamedTempFile>,
}
impl Inventory {
    pub fn saved(&self, policy: Policy) -> Saved {
        Saved {
            policy,
            web_exits: self.web.clone(),
            client_endpoint: self.client_endpoint.lock().unwrap().clone(),
        }
    }

    pub async fn prepare(mut cfg: Settings, saved: Option<Saved>) -> Result<Arc<Self>> {
        let (policy, web, client_endpoint) = match saved {
            Some(data) => (Some(data.policy), data.web_exits, data.client_endpoint),
            None => (None, Vec::new(), String::new()),
        };
        let mut files = Vec::new();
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
                    files.push(file);
                }
                cfg.exits.push(Exit {
                    id: entry.id.clone(),
                    city: entry.city.clone(),
                    country: entry.country.clone(),
                    socks: entry.socks.clone(),
                    wg_config,
                    auth_file,
                });
            }
        }
        let base = cfg.validate()?;
        let mut policy = policy.unwrap_or_else(|| base.clone());
        // Retain routing choices by ID across edits and startup inventory changes.
        policy.order.retain(|id| base.order.contains(id));
        policy.disabled.retain(|id| base.order.contains(id));
        for id in &base.order {
            if !policy.order.contains(id) {
                policy.order.push(id.clone());
            }
        }
        policy.validate(&base.order)?;
        let mut exits = Vec::new();
        let mut workers = Vec::new();
        for (i, e) in cfg.exits.iter().enumerate() {
            exits.push(Arc::new(Backend::prepare(&cfg, i).await?));
            workers.push(Worker::new(
                e.id.clone(),
                e.city.clone(),
                e.country.clone(),
                e.wg_config.is_some(),
            ));
        }
        let service = Arc::new(Gateway {
            pool: Arc::new(Mutex::new(Pool::new(policy, workers))),
            exits,
            traffic: AtomicU64::new(0),
            access: Access {
                auth: cfg.client_auth.as_deref().map(config::auth).transpose()?,
                domains: cfg.allow_domains,
                private: config::networks(&cfg.allow_private)?,
            },
        });
        Ok(Arc::new(Self {
            service,
            web,
            _files: files,
            client_endpoint: Mutex::new(client_endpoint),
        }))
    }
}
