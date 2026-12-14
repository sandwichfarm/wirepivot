use crate::{
    config::{Mode, Policy, Route, Tuning},
    protocol::Target,
    rules::{self, Matcher, Probe},
    worker::Backend,
};
use anyhow::{Result, ensure};
use rand::Rng;
use serde::Serialize;
use std::{
    collections::VecDeque,
    io::Write,
    net::IpAddr,
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::time::Instant;

pub type Shared = Arc<Mutex<Pool>>;
// Logging must never panic, in particular while the pool lock is held.
pub fn note(line: std::fmt::Arguments) {
    let _ = writeln!(std::io::stderr(), "{line}");
}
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
    // Ready, but a probe failed within the failure limit or responses are slow.
    Degraded,
    Down,
    Recovering,
    Draining,
    Disabled,
    // Not running. A cold exit starts when the warm pool needs a replacement.
    Cold,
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
    pub warm: bool,
    #[serde(skip)]
    pub last: Option<Instant>,
    // When this exit last went cold after failing. It is warmed again after the others.
    #[serde(skip)]
    pub cooled: Option<Instant>,
    #[serde(skip)]
    pub since: Option<Instant>,
    #[serde(skip)]
    pub generation: u64,
    #[serde(skip)]
    pub draining: bool,
    #[serde(skip)]
    pub failures: u32,
    // Unchanged exits keep the same backend, and so their health, across edits.
    #[serde(skip)]
    pub backend: Option<Arc<Backend>>,
    // The draining tunnel this one replaced. It takes new sessions until this
    // one passes its checks, so a profile change is make-before-break.
    #[serde(skip)]
    pub standby: Option<Arc<Backend>>,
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
            warm: false,
            last: None,
            cooled: None,
            since: None,
            generation: 0,
            draining: false,
            failures: 0,
            backend: None,
            standby: None,
        }
    }
}
#[derive(Serialize, Clone)]
pub struct Event(pub u64, pub &'static str, pub String, pub String);
// Where a connection may go: a pool, or one exit a rule pins it to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Pick {
    Group(usize),
    Exit(usize),
}
#[derive(Clone, Debug)]
pub struct Way {
    pub pick: Pick,
    pub countries: Vec<String>,
    // Try the default route when the target has no usable exit.
    pub fallback: bool,
}
// A pool's members and selection state. Without pools there is one group of
// every exit that uses the gateway's own strategy and tuning.
#[derive(Clone)]
pub struct Group {
    pub name: String,
    mode: Option<Mode>,
    tuning: Option<Tuning>,
    pub probes: Option<Vec<Probe>>,
    pub members: Vec<usize>,
    last: Option<usize>,
    // Failover's active exit. Retries and overflow do not move it, only a failure.
    pub current: Option<usize>,
}
#[derive(Clone)]
pub struct Pool {
    pub policy: Policy,
    pub workers: Vec<Worker>,
    pub events: VecDeque<Event>,
    pub active: u64,
    pub samples: VecDeque<(u64, u64)>,
    pub throughput: f64,
    pub started: Instant,
    pub groups: Vec<Group>,
    // Each worker's group.
    member: Vec<usize>,
    matchers: Arc<Vec<Matcher>>,
    // Exits a rule sends traffic to directly. They stay warm.
    pinned: Vec<usize>,
    // Connections matched by each rule, then by the default route.
    pub hits: Vec<u64>,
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
            groups: vec![],
            member: vec![],
            matchers: Arc::new(vec![]),
            pinned: vec![],
            hits: vec![],
        };
        pool.install(policy);
        pool
    }
    pub fn event(&mut self, i: Option<usize>, kind: &'static str, reason: String) {
        let who = i.map_or_else(|| "Gateway".to_owned(), |idx| self.workers[idx].id.clone());
        note(format_args!("{kind}: {who}: {reason}"));
        self.events.push_front(Event(now(), kind, who, reason));
        self.events.truncate(128)
    }
    fn index(&self, id: &str) -> usize {
        self.workers.iter().position(|w| w.id == id).unwrap()
    }
    fn mode(&self, g: usize) -> Mode {
        self.groups[g].mode.unwrap_or(self.policy.policy)
    }
    // The health and rotation settings that apply to an exit.
    pub fn tuning(&self, i: usize) -> &Tuning {
        let g = &self.groups[self.member[i]];
        g.tuning.as_ref().unwrap_or(&self.policy.tuning)
    }
    pub fn probes(&self, i: usize) -> Option<Vec<Probe>> {
        self.groups[self.member[i]].probes.clone()
    }
    // Failover's active exits, one at most per pool.
    pub fn active(&self) -> Vec<usize> {
        self.groups.iter().filter_map(|g| g.current).collect()
    }
    pub fn install(&mut self, p: Policy) {
        let before: Vec<(String, Mode, Option<usize>, Option<usize>)> = (0..self.groups.len())
            .map(|g| {
                let x = &self.groups[g];
                (x.name.clone(), self.mode(g), x.last, x.current)
            })
            .collect();
        self.event(
            None,
            "Configuration",
            format!("Revision {} applied", p.revision),
        );
        if self.policy.rules != p.rules || self.hits.len() != p.rules.len() + 1 {
            self.hits = vec![0; p.rules.len() + 1];
        }
        // Turning handover off, or disabling the exit, lets a standby tunnel drain now.
        for w in &mut self.workers {
            if !p.tuning.handover || p.disabled.contains(&w.id) {
                w.standby.take().iter().for_each(|b| b.release())
            }
        }
        self.policy = p;
        let p = &self.policy;
        let groups: Vec<Group> = if p.pools.is_empty() {
            vec![Group {
                name: String::new(),
                mode: None,
                tuning: None,
                probes: None,
                members: p.order.iter().map(|id| self.index(id)).collect(),
                last: None,
                current: None,
            }]
        } else {
            p.pools
                .iter()
                .map(|d| Group {
                    name: d.name.clone(),
                    mode: Some(d.policy),
                    tuning: Some(d.rotation.apply(&p.tuning)),
                    probes: (!d.probes.is_empty())
                        .then(|| d.probes.iter().map(|t| rules::probe(t).unwrap()).collect()),
                    members: d.exits.iter().map(|id| self.index(id)).collect(),
                    last: None,
                    current: None,
                })
                .collect()
        };
        self.member = vec![0; self.workers.len()];
        for (g, group) in groups.iter().enumerate() {
            group.members.iter().for_each(|&i| self.member[i] = g);
        }
        self.groups = groups;
        // A surviving pool keeps its cursor, and its active exit unless its strategy changed.
        for (name, mode, last, current) in before {
            if let Some(g) = self.groups.iter().position(|x| x.name == name) {
                let same = self.mode(g) == mode;
                let x = &mut self.groups[g];
                x.last = last.filter(|i| x.members.contains(i));
                x.current = current.filter(|i| same && x.members.contains(i));
            }
        }
        let rules = &self.policy.rules;
        self.matchers = Arc::new(rules.iter().map(|r| Matcher::new(r).unwrap()).collect());
        self.pinned = rules
            .iter()
            .filter_map(|r| match &r.to {
                Route::Exit(id) if !r.off => Some(self.index(id)),
                _ => None,
            })
            .collect();
        self.rebalance();
    }
    pub fn find(&self, backend: &Arc<Backend>) -> Option<usize> {
        self.workers
            .iter()
            .position(|w| w.backend.as_ref().is_some_and(|b| Arc::ptr_eq(b, backend)))
    }
    // Replace the exit list while keeping sessions, counters and each pool's
    // cursor and active exit for exits that survive the edit.
    pub fn reconfigure(&mut self, workers: Vec<Worker>, policy: Policy) {
        let backend = |i: Option<usize>| i.and_then(|i| self.workers[i].backend.clone());
        let saved: Vec<_> = self
            .groups
            .iter()
            .map(|g| (g.name.clone(), backend(g.last), backend(g.current)))
            .collect();
        self.workers = workers;
        self.groups.clear();
        self.install(policy);
        for (name, last, current) in saved {
            let (last, current) = (
                last.and_then(|b| self.find(&b)),
                current.and_then(|b| self.find(&b)),
            );
            if let Some(g) = self.groups.iter_mut().find(|g| g.name == name) {
                g.last = last.filter(|i| g.members.contains(i));
                g.current = current.filter(|i| g.members.contains(i));
            }
        }
    }
    // Where a route leads. None blocks the connection.
    pub fn route(&self, to: &Route) -> Option<Way> {
        let way = |pick| Way {
            pick,
            countries: vec![],
            fallback: false,
        };
        match to {
            Route::Block => None,
            Route::Exit(id) => Some(way(Pick::Exit(self.index(id)))),
            Route::Pool(name) => Some(way(Pick::Group(
                self.groups.iter().position(|g| &g.name == name).unwrap(),
            ))),
            Route::Default => match &self.policy.default_route {
                Route::Default => Some(way(Pick::Group(0))),
                other => self.route(other),
            },
        }
    }
    // The first enabled rule that matches decides, then the default route.
    pub fn decide(&mut self, target: &Target, client: Option<IpAddr>) -> Option<Way> {
        self.decide_rule(target, client).0
    }
    // As decide, and the name of the rule that matched. Empty means the default route.
    pub fn decide_rule(
        &mut self,
        target: &Target,
        client: Option<IpAddr>,
    ) -> (Option<Way>, String) {
        let matchers = self.matchers.clone();
        let found = matchers
            .iter()
            .zip(&self.policy.rules)
            .position(|(m, r)| !r.off && m.matches(target, client));
        let n = found.unwrap_or(self.policy.rules.len());
        self.hits[n] += 1;
        let Some(r) = found else {
            return (self.route(&Route::Default), String::new());
        };
        let rule = &self.policy.rules[r];
        let way = self.route(&rule.to).map(|mut way| {
            way.countries = rule.countries.clone();
            way.fallback = rule.fallback;
            way
        });
        (way, rule.name.clone())
    }
    pub fn state(&self, i: usize) -> Health {
        let w = &self.workers[i];
        if self.policy.disabled.contains(&w.id) {
            return Health::Disabled;
        }
        if !w.warm {
            return Health::Cold;
        }
        if w.draining {
            return Health::Draining;
        }
        self.health(i)
    }
    pub fn routable(&self, i: usize) -> bool {
        matches!(self.state(i), Health::Ready | Health::Degraded) || self.standby(i).is_some()
    }
    pub fn standby(&self, i: usize) -> Option<&Arc<Backend>> {
        let w = &self.workers[i];
        // A new tunnel often fails its first probes while it starts, so the old
        // one stands in until the new one is ready, not only while it warms.
        let usable = self.policy.tuning.handover
            && matches!(
                self.state(i),
                Health::Warming | Health::Recovering | Health::Down
            );
        w.standby.as_ref().filter(|b| usable && !b.is_cut())
    }
    // Down, or degraded when degraded exits count as failed.
    fn failed(&self, i: usize) -> bool {
        match self.state(i) {
            // A new tunnel that fails while it starts has a working stand-in.
            Health::Down => self.standby(i).is_none(),
            Health::Degraded => self.policy.tuning.degraded,
            _ => false,
        }
    }
    pub fn health(&self, i: usize) -> Health {
        let w = &self.workers[i];
        let t = self.tuning(i);
        if w.last
            .is_some_and(|v| v.elapsed() > Duration::from_secs(t.interval * 2))
        {
            return Health::Down;
        }
        let slow = t.slow;
        if w.since.is_some() {
            if w.failures > 0 || slow > 0 && w.ms.is_some_and(|ms| ms > slow) {
                Health::Degraded
            } else {
                Health::Ready
            }
        } else if w.checks > 0 {
            Health::Recovering
        } else if w.last.is_none() {
            Health::Warming
        } else {
            Health::Down
        }
    }
    pub fn available(&self) -> bool {
        (0..self.workers.len()).any(|i| self.routable(i))
    }
    pub fn drain(&mut self, i: usize, value: bool) -> Result<()> {
        ensure!(
            !value || (0..self.workers.len()).any(|j| j != i && self.routable(j)),
            "cannot drain last ready exit"
        );
        self.workers[i].draining = value;
        self.event(
            Some(i),
            "Routing",
            if value { "Draining" } else { "Resumed" }.to_owned(),
        );
        Ok(())
    }
    pub fn observe(&mut self, i: usize, generation: u64, ms: Option<u64>, reason: &str) {
        self.record(i, generation, ms, reason, false)
    }
    // A stopped worker cannot pass a probe, so it is removed at once.
    pub fn fail(&mut self, i: usize, generation: u64, reason: &str) {
        self.record(i, generation, None, reason, true)
    }
    fn record(&mut self, i: usize, generation: u64, ms: Option<u64>, reason: &str, hard: bool) {
        if self.workers[i].generation != generation {
            return;
        }
        let before = self.state(i);
        let t = self.tuning(i);
        let (interval, passes, limit) = (t.interval, t.passes, t.failures);
        let w = &mut self.workers[i];
        let now_t = Instant::now();
        if w.last
            .is_some_and(|v| now_t.duration_since(v) > Duration::from_secs(interval * 2))
        {
            w.checks = 0;
            w.since = None;
        }
        w.last = Some(now_t);
        w.ms = ms;
        w.history.push_front((now(), ms.is_some()));
        w.history.truncate(4096);
        if ms.is_some() {
            w.failures = 0;
            w.checks = (w.checks + 1).min(passes);
            if w.checks >= passes {
                w.since.get_or_insert(now_t);
            }
        } else {
            w.checks = 0;
            w.failures = w.failures.saturating_add(1);
            // A ready exit tolerates isolated failures up to the configured limit.
            if hard || w.since.is_none() || u64::from(w.failures) >= limit {
                w.since = None;
                w.generation += 1;
            } else {
                let id = &w.id;
                note(format_args!(
                    "Health: {id}: {reason} ({} of {limit})",
                    w.failures
                ));
            }
        }
        let after = self.state(i);
        if matches!(after, Health::Ready | Health::Degraded) {
            // The successor is ready, so its predecessor may start to drain. The
            // reference stays so its open sessions still count against this exit.
            self.workers[i].standby.iter().for_each(|b| b.release());
        }
        if before != after {
            self.event(Some(i), "Health", format!("{after:?} · {reason}"));
            self.rebalance()
        }
    }
    fn heat(&mut self, i: usize, warm: bool) {
        let w = &mut self.workers[i];
        w.warm = warm;
        // A cold exit has no evidence. It warms up from scratch.
        if !warm {
            (w.last, w.since, w.checks, w.failures, w.ms) = (None, None, 0, 0, None);
            w.generation += 1;
        }
    }
    // Keep up to `warm` usable exits running in each pool. A failed warm exit is
    // replaced by the next cold one and goes cold itself once enough replacements
    // are ready. Exits a rule sends traffic to directly stay warm.
    pub fn rebalance(&mut self) {
        for i in self.pinned.clone() {
            let off = self.policy.disabled.contains(&self.workers[i].id);
            if self.workers[i].warm == off {
                self.heat(i, !off)
            }
        }
        for g in 0..self.groups.len() {
            self.balance(g);
        }
        // Backends start warm. Tell each one where it stands, including new ones.
        for w in &self.workers {
            w.backend.iter().for_each(|b| b.heat(w.warm))
        }
    }
    fn balance(&mut self, g: usize) {
        let members: Vec<usize> = self.groups[g]
            .members
            .iter()
            .copied()
            .filter(|i| !self.pinned.contains(i))
            .collect();
        let limit = self.tuning_of(g).warm as usize;
        if limit == 0 {
            for &i in &members {
                if !self.workers[i].warm {
                    self.heat(i, true)
                }
            }
            return;
        }
        let enabled: Vec<usize> = members
            .iter()
            .copied()
            .filter(|&i| !self.policy.disabled.contains(&self.workers[i].id))
            .collect();
        for &i in &members {
            if self.workers[i].warm && !enabled.contains(&i) {
                self.heat(i, false)
            }
        }
        let good = |p: &Self| {
            enabled
                .iter()
                .filter(|&&i| p.workers[i].warm && !p.failed(i))
                .count()
        };
        let mut cold: Vec<usize> = enabled
            .iter()
            .copied()
            .filter(|&i| !self.workers[i].warm)
            .collect();
        // Never-failed exits first, in priority order, then the longest-cooled ones.
        cold.sort_by_key(|&i| self.workers[i].cooled);
        let mut cold = cold.into_iter();
        let mut started = vec![];
        while good(self) < limit {
            let Some(i) = cold.next() else { break };
            self.heat(i, true);
            started.push(i);
        }
        let ready = enabled
            .iter()
            .filter(|&&i| self.routable(i) && !self.failed(i))
            .count();
        let failed: Vec<usize> = enabled
            .iter()
            .copied()
            .filter(|&i| self.workers[i].warm && self.failed(i))
            .collect();
        if ready >= limit {
            for i in failed {
                self.heat(i, false);
                self.workers[i].cooled = Some(Instant::now());
                self.event(Some(i), "Routing", "Cold · replaced".to_owned());
            }
        }
        // Too many after a recovery or a lower limit: cool the lowest priority,
        // starting with exits that are not serving yet.
        while good(self) > limit {
            let extra = |serving: bool| {
                enabled.iter().rev().copied().find(|&i| {
                    self.workers[i].warm && !self.failed(i) && self.routable(i) == serving
                })
            };
            let i = extra(false).or_else(|| extra(true)).unwrap();
            self.heat(i, false);
        }
        for i in started {
            self.event(
                Some(i),
                "Routing",
                "Warming · joining the warm pool".to_owned(),
            );
        }
    }
    fn tuning_of(&self, g: usize) -> &Tuning {
        self.groups[g]
            .tuning
            .as_ref()
            .unwrap_or(&self.policy.tuning)
    }
    // No network or filesystem operations are allowed in selection.
    fn choose(&mut self, skip: Option<usize>, way: &Way) -> Option<usize> {
        if self.active >= self.policy.tuning.total {
            return None;
        }
        self.select(skip, way).or_else(|| {
            let other = way.fallback.then(|| self.route(&Route::Default))??;
            self.select(skip, &other)
        })
    }
    fn select(&mut self, skip: Option<usize>, way: &Way) -> Option<usize> {
        // Prefer healthy exits. Degraded ones are a fallback when they count as failed.
        let strict = self.policy.tuning.degraded;
        let (next, strict) = match self.pick(skip, strict, way) {
            Some(i) => (i, strict),
            None => (self.pick(skip, false, way)?, false),
        };
        if let Pick::Group(g) = way.pick {
            // A country filter borrows exits without moving the pool's active one.
            if self.mode(g) == Mode::Failover
                && way.countries.is_empty()
                && !self.groups[g]
                    .current
                    .is_some_and(|i| self.keeps(i, strict))
            {
                self.groups[g].current = Some(next);
                let reason = "Active for failover".to_owned();
                self.event(Some(next), "Routing", reason);
            }
            self.groups[g].last = Some(next);
        }
        Some(next)
    }
    // Whether an exit is healthy enough to stay failover's active exit.
    fn keeps(&self, i: usize, strict: bool) -> bool {
        self.routable(i) && !(strict && self.failed(i))
    }
    fn pick(&self, skip: Option<usize>, strict: bool, way: &Way) -> Option<usize> {
        let limit = self.policy.tuning.limit;
        let eligible = |i: usize| {
            Some(i) != skip
                && self.routable(i)
                && !(strict && self.failed(i))
                && self.workers[i].count < limit
        };
        let g = match way.pick {
            Pick::Exit(i) => return Some(i).filter(|&i| eligible(i)),
            Pick::Group(g) => g,
        };
        let group = &self.groups[g];
        let order: Vec<usize> = group
            .members
            .iter()
            .copied()
            .filter(|&i| {
                way.countries.is_empty()
                    || way
                        .countries
                        .iter()
                        .any(|c| c.eq_ignore_ascii_case(&self.workers[i].country))
            })
            .collect();
        match self.mode(g) {
            Mode::RoundRobin => {
                let pos = order
                    .iter()
                    .position(|i| Some(*i) == group.last)
                    .map_or(0, |p| p + 1);
                order
                    .iter()
                    .cycle()
                    .skip(pos)
                    .take(order.len())
                    .copied()
                    .find(|&i| eligible(i))
            }
            // Stay on the active exit until it fails. Never move back on our own.
            Mode::Failover => group
                .current
                .filter(|&i| order.contains(&i) && eligible(i))
                .or_else(|| order.iter().copied().find(|&i| eligible(i))),
            Mode::Random => {
                let mut rng = rand::rng();
                let mut selected = None;
                let mut n = 0;
                for &i in &order {
                    if Some(i) != group.last && eligible(i) {
                        n += 1;
                        if rng.random_range(0..n) == 0 {
                            selected = Some(i)
                        }
                    }
                }
                selected.or_else(|| group.last.filter(|&i| order.contains(&i) && eligible(i)))
            }
        }
    }
    // How long a new session may live before it is closed so the client
    // reconnects. A session pinned to one exit by a rule has nowhere else to go.
    pub fn lifetime(&self, i: usize, way: &Way) -> Option<Duration> {
        let g = self.member[i];
        let t = self.tuning_of(g);
        (way.pick != Pick::Exit(i) && self.mode(g) == Mode::Random && t.schedule)
            .then(|| Duration::from_secs(rand::rng().random_range(t.min..=t.max)))
    }
}
pub struct Lease {
    pub index: usize,
    pub generation: u64,
    pub backend: Option<Arc<Backend>>,
    pub lifetime: Option<Duration>,
    // Taken from a worker's standby, so it counts against that worker.
    standby: bool,
    pool: Shared,
}
impl Lease {
    // A connection on the default route.
    pub fn acquire(pool: &Shared, skip: Option<usize>) -> Option<Self> {
        let way = pool.lock().unwrap().route(&Route::Default)?;
        Self::take(pool, skip, &way)
    }
    pub fn take(pool: &Shared, skip: Option<usize>, way: &Way) -> Option<Self> {
        let mut p = pool.lock().unwrap();
        let index = p.choose(skip, way)?;
        p.active += 1;
        let lifetime = p.lifetime(index, way);
        let standby = p.standby(index).cloned();
        let w = &mut p.workers[index];
        w.count += 1;
        let from_standby = standby.is_some();
        let backend = standby.or_else(|| w.backend.clone());
        backend.iter().for_each(|b| b.enter());
        Some(Self {
            index,
            generation: w.generation,
            backend,
            lifetime,
            standby: from_standby,
            pool: pool.clone(),
        })
    }
}
impl Drop for Lease {
    fn drop(&mut self) {
        let mut p = self.pool.lock().unwrap();
        p.active -= 1;
        // A replaced exit's sessions no longer count against its successor.
        let i = self.backend.as_ref().map_or(Some(self.index), |b| {
            p.find(b).or_else(|| {
                p.workers.iter().position(|w| {
                    self.standby && w.standby.as_ref().is_some_and(|s| Arc::ptr_eq(s, b))
                })
            })
        });
        if let Some(i) = i {
            p.workers[i].count -= 1
        }
        self.backend.iter().for_each(|b| b.leave());
    }
}
