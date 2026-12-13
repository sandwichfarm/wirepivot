use crate::config::{Mode, Policy};
use anyhow::{Result, ensure};
use rand::Rng;
use serde::Serialize;
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::time::Instant;

pub type Shared = Arc<Mutex<Pool>>;
pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
#[derive(Serialize, Clone, Copy, PartialEq, Debug)]
pub enum Health {
    Warming,
    Ready,
    Down,
    Recovering,
    Draining,
    Disabled,
}
#[derive(Serialize, Clone)]
pub struct Worker {
    pub id: String,
    pub city: String,
    pub country: String,
    pub managed: bool,
    pub count: u64,
    pub ms: Option<u64>,
    pub checks: u64,
    pub history: VecDeque<(u64, bool)>,
    #[serde(skip)]
    pub last: Option<Instant>,
    #[serde(skip)]
    pub since: Option<Instant>,
    #[serde(skip)]
    pub generation: u64,
    #[serde(skip)]
    pub draining: bool,
    #[serde(skip)]
    pub failures: u32,
}
impl Worker {
    pub fn new(id: String, city: String, country: String, managed: bool) -> Self {
        Self {
            id,
            city,
            country,
            managed,
            count: 0,
            ms: None,
            checks: 0,
            history: VecDeque::new(),
            last: None,
            since: None,
            generation: 0,
            draining: false,
            failures: 0,
        }
    }
}
#[derive(Serialize, Clone)]
pub struct Event(pub u64, pub &'static str, pub String, pub String);
#[derive(Clone)]
pub struct Pool {
    pub policy: Policy,
    pub workers: Vec<Worker>,
    pub events: VecDeque<Event>,
    pub active: u64,
    pub samples: VecDeque<(u64, u64)>,
    pub throughput: f64,
    pub started: Instant,
    order: Vec<usize>,
    pub last: Option<usize>,
    pub until: Option<Instant>,
}
impl Pool {
    pub fn new(policy: Policy, workers: Vec<Worker>) -> Self {
        let mut pool = Self {
            policy: policy.clone(),
            workers,
            active: 0,
            events: VecDeque::new(),
            samples: VecDeque::new(),
            throughput: 0.,
            started: Instant::now(),
            order: vec![],
            last: None,
            until: None,
        };
        pool.install(policy);
        pool
    }
    pub fn event(&mut self, i: Option<usize>, kind: &'static str, reason: String) {
        let who = i.map_or_else(|| "Gateway".to_owned(), |idx| self.workers[idx].id.clone());
        self.events.push_front(Event(now(), kind, who, reason));
        self.events.truncate(128)
    }
    pub fn install(&mut self, p: Policy) {
        self.order = p
            .order
            .iter()
            .map(|id| self.workers.iter().position(|w| &w.id == id).unwrap())
            .collect();
        self.event(
            None,
            "Configuration",
            format!("Revision {} applied", p.revision),
        );
        self.policy = p;
        self.until = None;
        self.last = None;
    }
    pub fn state(&self, i: usize) -> Health {
        let w = &self.workers[i];
        if self.policy.disabled.contains(&w.id) {
            return Health::Disabled;
        }
        if w.draining {
            return Health::Draining;
        }
        self.health(i)
    }
    pub fn health(&self, i: usize) -> Health {
        let w = &self.workers[i];
        if w.last
            .is_some_and(|t| t.elapsed() > Duration::from_secs(self.policy.tuning.interval * 2))
        {
            return Health::Down;
        }
        if w.since.is_some() {
            Health::Ready
        } else if w.checks > 0 {
            Health::Recovering
        } else if w.history.is_empty() {
            Health::Warming
        } else {
            Health::Down
        }
    }
    pub fn available(&self) -> bool {
        self.order.iter().any(|i| self.state(*i) == Health::Ready)
    }
    pub fn drain(&mut self, i: usize, value: bool) -> Result<()> {
        ensure!(
            !value
                || self
                    .order
                    .iter()
                    .any(|&j| j != i && self.state(j) == Health::Ready),
            "cannot drain last ready exit"
        );
        self.workers[i].draining = value;
        if value && self.last == Some(i) {
            self.until = None
        }
        self.event(
            Some(i),
            "Routing",
            if value { "Draining" } else { "Resumed" }.to_owned(),
        );
        Ok(())
    }
    pub fn observe(&mut self, i: usize, generation: u64, ms: Option<u64>, reason: &str) {
        if self.workers[i].generation != generation {
            return;
        }
        let before = self.state(i);
        let w = &mut self.workers[i];
        let t = Instant::now();
        if w.last.is_some_and(|v| {
            t.duration_since(v) > Duration::from_secs(self.policy.tuning.interval * 2)
        }) {
            w.checks = 0;
            w.since = None;
        }
        w.last = Some(t);
        w.ms = ms;
        w.history.push_front((now(), ms.is_some()));
        w.history.truncate(4096);
        if ms.is_some() {
            w.failures = 0;
            w.checks = (w.checks + 1).min(self.policy.tuning.passes);
            if w.checks >= self.policy.tuning.passes {
                w.since.get_or_insert(t);
            }
        } else {
            w.checks = 0;
            w.since = None;
            w.failures = w.failures.saturating_add(1);
            w.generation += 1;
            if self.last == Some(i) {
                self.until = None
            }
        }
        let after = self.state(i);
        if before != after {
            self.event(Some(i), "Health", format!("{after:?} · {reason}"))
        }
    }
    // No network or filesystem operations are allowed in selection.
    fn choose(&mut self, skip: Option<usize>) -> Option<usize> {
        let t = &self.policy.tuning;
        if self.active >= t.total {
            return None;
        }
        let eligible = |i: usize| {
            Some(i) != skip && self.state(i) == Health::Ready && self.workers[i].count < t.limit
        };
        let first = || self.order.iter().copied().find(|&i| eligible(i));
        let next = match self.policy.policy {
            Mode::RoundRobin => {
                let pos = self
                    .order
                    .iter()
                    .position(|i| Some(*i) == self.last)
                    .map_or(0, |p| p + 1);
                self.order
                    .iter()
                    .cycle()
                    .skip(pos)
                    .take(self.order.len())
                    .copied()
                    .find(|&i| eligible(i))?
            }
            Mode::Failover => {
                let current = self.last.filter(|&i| eligible(i));
                self.order.iter().copied().find(|&i| {
                    eligible(i)
                        && (current.is_none()
                            || current == Some(i)
                            || self.workers[i].since.unwrap().elapsed()
                                >= Duration::from_secs(t.hold))
                })?
            }
            Mode::Random | Mode::RandomTime => {
                if self.policy.policy == Mode::RandomTime
                    && self.until.is_some_and(|v| v > Instant::now())
                    && let Some(i) = self.last.filter(|&i| self.state(i) == Health::Ready)
                {
                    return if eligible(i) { Some(i) } else { first() };
                }
                let mut rng = rand::rng();
                let mut selected = None;
                let mut n = 0;
                for &i in &self.order {
                    if Some(i) != self.last && eligible(i) {
                        n += 1;
                        if rng.random_range(0..n) == 0 {
                            selected = Some(i)
                        }
                    }
                }
                let i = selected.or_else(first)?;
                if self.policy.policy == Mode::RandomTime {
                    self.until =
                        Some(Instant::now() + Duration::from_secs(rng.random_range(t.min..=t.max)))
                }
                i
            }
        };
        self.last = Some(next);
        Some(next)
    }
}
pub struct Lease {
    pub index: usize,
    pub generation: u64,
    pool: Shared,
}
impl Lease {
    pub fn acquire(pool: &Shared, skip: Option<usize>) -> Option<Self> {
        let mut p = pool.lock().unwrap();
        let index = p.choose(skip)?;
        p.active += 1;
        let w = &mut p.workers[index];
        w.count += 1;
        Some(Self {
            index,
            generation: w.generation,
            pool: pool.clone(),
        })
    }
}
impl Drop for Lease {
    fn drop(&mut self) {
        let mut p = self.pool.lock().unwrap();
        p.active -= 1;
        p.workers[self.index].count -= 1
    }
}
