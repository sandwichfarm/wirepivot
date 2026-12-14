#![forbid(unsafe_code)]
use wirepivot::{admin, config, pool};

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
    let (initial, plan) = Inventory::prepare(cfg.clone(), saved, None).await?;
    let service = initial.service.clone();
    let (current, _) = tokio::sync::watch::channel(initial);
    let control = cfg
        .admin
        .as_ref()
        .map(|_| admin::Control::create(cfg.clone(), current.clone()))
        .transpose()?;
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
    let mut term = signal(SignalKind::terminate())?;
    let mut interrupt = signal(SignalKind::interrupt())?;
    let mut tick = interval(Duration::from_secs(5));
    let pool = service.pool.clone();
    let exits = pool.lock().unwrap().workers.len();
    plan.activate(&service);
    eprintln!("wirepivot listening on {} with {exits} exits", cfg.listen);
    // Exit edits swap workers inside the pool. The listener keeps accepting throughout.
    let mut sessions = JoinSet::new();
    loop {
        tokio::select! {
            _ = term.recv() => break,
            _ = interrupt.recv() => break,
            _ = service.failed.notified() => anyhow::bail!("background service stopped"),
            _ = admin_task.join_next(), if has_admin => anyhow::bail!("admin service stopped"),
            _ = sessions.join_next(), if !sessions.is_empty() => (),
            _ = tick.tick() => {
                let mut p = pool.lock().unwrap();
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
                if sessions.len() >= pool.lock().unwrap().policy.tuning.total as usize {
                    continue
                }
                let svc = service.clone();
                sessions.spawn(async move { let _ = svc.serve(socket).await; });
            }
        }
    }
    let _ = timeout(
        Duration::from_secs(cfg.drain_seconds.unwrap_or(30)),
        sessions.join_all(),
    )
    .await;
    // Never leave a worker running after the gateway that supervised it.
    let backends: Vec<_> = pool
        .lock()
        .unwrap()
        .workers
        .iter()
        .flat_map(|w| w.backend.iter().chain(&w.standby).cloned())
        .collect();
    backends.iter().for_each(|b| {
        b.release();
        b.retire()
    });
    for b in backends {
        b.stopped().await
    }
    drop(listener);
    if has_admin {
        let _ = closing.send(());
        let _ = timeout(Duration::from_secs(1), admin_task.join_next()).await;
    }
    admin_task.shutdown().await;
    Ok(())
}
