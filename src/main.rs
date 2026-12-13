#![forbid(unsafe_code)]
use wirepivot::{admin, config, pool, worker};

use anyhow::{Context, Result, ensure};
use config::Settings;
use pool::now;
use wirepivot::inventory::{Inventory, Saved};

use std::{path::Path, sync::atomic::Ordering, time::Duration};
use tokio::{
    net::TcpListener,
    signal::unix::{SignalKind, signal},
    task::JoinSet,
    time::{interval, sleep, timeout},
};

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
    let mut cfg = Settings::load(Path::new(&file))?;
    if let Some(value) = std::env::var_os("WIREPIVOT_EXITS") {
        let exits: Vec<config::Exit> = serde_json::from_slice(value.as_encoded_bytes())
            .map_err(|_| anyhow::anyhow!("invalid WIREPIVOT_EXITS array"))?;
        cfg.exits.extend(exits);
    }
    if let Some(admin) = &mut cfg.admin
        && let Some(value) = std::env::var_os("WIREPIVOT_WEB_EXITS")
    {
        admin.web_exits = value
            .to_string_lossy()
            .parse()
            .context("expected true or false for WIREPIVOT_WEB_EXITS")?;
    }
    let saved = cfg
        .admin
        .as_ref()
        .map(|a| Saved::load(&a.state_file))
        .transpose()?
        .flatten();
    let initial = Inventory::prepare(cfg.clone(), saved).await?;
    let (current, mut changes) = tokio::sync::watch::channel(initial);
    let control = cfg
        .admin
        .as_ref()
        .map(|_| admin::Control::create(cfg.clone(), current.clone()))
        .transpose()?;
    let tls = worker::connector(&cfg)?;
    let clients = config::networks(&cfg.clients)?;
    if action == "check" {
        println!("configuration valid");
        return Ok(());
    }
    let listener = TcpListener::bind(cfg.listen).await?;
    let mut admin_task = JoinSet::new();
    let (closing, closed) = tokio::sync::oneshot::channel::<()>();
    let has_admin = control.is_some();
    if let (Some(a), Some(app)) = (&cfg.admin, control) {
        let socket = TcpListener::bind(a.listen).await?;
        admin_task.spawn(async move {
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
    let mut term = signal(SignalKind::terminate())?;
    let mut interrupt = signal(SignalKind::interrupt())?;
    let mut tick = interval(Duration::from_secs(5));
    loop {
        let inventory = changes.borrow_and_update().clone();
        let service = &inventory.service;
        let mut background = JoinSet::new();
        for (i, b) in service.exits.iter().enumerate() {
            if service.pool.lock().unwrap().workers[i].managed {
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
            service.exits.len()
        );
        let mut sessions = JoinSet::new();
        let reload = loop {
            tokio::select! {
                _ = term.recv() => break false,
                _ = interrupt.recv() => break false,
                _ = changes.changed() => break true,
                _ = background.join_next(), if !background.is_empty() => anyhow::bail!("background service stopped"),
                _ = admin_task.join_next(), if has_admin => anyhow::bail!("admin service stopped"),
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
        };
        // Never run two generations of a WireGuard identity simultaneously.
        // Keep admin available during the bounded drain and worker replacement.
        let _ = timeout(
            Duration::from_secs(cfg.drain_seconds.unwrap_or(30)),
            sessions.join_all(),
        )
        .await;
        background.shutdown().await;
        if !reload {
            break;
        }
    }
    drop(listener);
    if has_admin {
        let _ = closing.send(());
        let _ = timeout(Duration::from_secs(1), admin_task.join_next()).await;
    }
    admin_task.shutdown().await;
    Ok(())
}
