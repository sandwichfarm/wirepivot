#![forbid(unsafe_code)]
use wirepivot::{admin, config, gateway, pool, protocol, worker};

use anyhow::{Context, Result, ensure};
use config::Settings;
use gateway::Gateway;
use pool::{Pool, Worker, now};
use protocol::Access;
use std::{
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::{
    net::TcpListener,
    signal::unix::{SignalKind, signal},
    task::JoinSet,
    time::{interval, sleep, timeout},
};
use worker::Backend;

#[tokio::main]
async fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let action = args
        .next()
        .context("usage: wirepivot <serve|check> CONFIG.toml")?;
    let file = args.next().context("expected configuration path")?;
    ensure!(
        args.next().is_none() && matches!(action.as_str(), "serve" | "check"),
        "usage: wirepivot <serve|check> CONFIG.toml"
    );
    let cfg = Settings::load(Path::new(&file))?;
    let mut policy = cfg.validate()?;
    if let Some(admin) = &cfg.admin {
        policy = admin::load(&admin.state_file, policy)?;
    }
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
    let control = cfg
        .admin
        .as_ref()
        .map(|a| admin::Control::create(a, service.clone(), cfg.listen.to_string()))
        .transpose()?;
    let tls = worker::connector(&cfg)?;
    let clients = config::networks(&cfg.clients)?;
    if action == "check" {
        println!("configuration valid");
        return Ok(());
    }
    let listener = TcpListener::bind(cfg.listen).await?;
    let mut background = JoinSet::new();
    let (closing, closed) = tokio::sync::oneshot::channel::<()>();
    let has_admin = control.is_some();
    if let (Some(a), Some(app)) = (&cfg.admin, control) {
        let socket = TcpListener::bind(a.listen).await?;
        background.spawn(async move {
            let _ = axum::serve(socket, admin::routes(app))
                .with_graceful_shutdown(async {
                    let _ = closed.await;
                })
                .await;
        });
    }
    let urls = cfg
        .probe_urls
        .iter()
        .map(|s| config::probe(s))
        .collect::<Result<Vec<_>>>()?;
    for (i, b) in service.exits.iter().enumerate() {
        if cfg.exits[i].wg_config.is_some() {
            background.spawn(b.clone().supervise(service.pool.clone(), i));
        }
        background.spawn(
            b.clone()
                .monitor(service.pool.clone(), i, urls.clone(), tls.clone()),
        );
    }
    eprintln!(
        "wirepivot listening on {} with {} exits",
        cfg.listen,
        cfg.exits.len()
    );
    let mut term = signal(SignalKind::terminate())?;
    let mut interrupt = signal(SignalKind::interrupt())?;
    let mut sessions = JoinSet::new();
    let mut tick = interval(Duration::from_secs(5));
    loop {
        tokio::select! {
            _ = term.recv() => break,
            _ = interrupt.recv() => break,
            _ = background.join_next() => anyhow::bail!("background service stopped"),
            _ = sessions.join_next(), if !sessions.is_empty() => (),
            _ = tick.tick() => {
                let mut p = service.pool.lock().unwrap();
                let active = p.active;
                p.samples.push_front((now(),active));
                p.samples.truncate(17280);
                p.throughput = service.traffic.swap(0,Ordering::Relaxed) as f64 * 8. / 5_000_000.;
            }
            result = listener.accept() => {
                let Ok((socket,peer)) = result else {
                    sleep(Duration::from_millis(100)).await;
                    continue
                };
                if !clients.is_empty() && !clients.iter().any(|net|net.contains(&peer.ip().to_canonical())) {
                    continue
                }
                if sessions.len() >= service.pool.lock().unwrap().policy.tuning.total as usize {
                    continue
                }
                let svc = service.clone();
                sessions.spawn(async move { let _ = svc.serve(socket).await; });
            }
        }
    }
    drop(listener);
    let _ = timeout(
        Duration::from_secs(cfg.drain_seconds.unwrap_or(30)),
        sessions.join_all(),
    )
    .await;
    if has_admin {
        let _ = closing.send(());
        let _ = timeout(Duration::from_secs(1), background.join_next()).await;
    }
    background.shutdown().await;
    Ok(())
}
