use crate::{
    config::{self, Policy, Settings},
    inventory::{Edit, Inventory, Saved},
    pool::{Health, now},
    protocol::equal,
};
use anyhow::{Result, ensure};
use axum::{
    Json, Router,
    body::Body,
    extract::{DefaultBodyLimit, Request, State},
    http::{StatusCode, header},
    middleware::{Next, from_fn_with_state},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    sync::{Mutex as AsyncMutex, watch},
    time::Instant,
};

pub struct Control {
    current: watch::Sender<Arc<Inventory>>,
    cfg: Settings,
    token: String,
    host: String,
    endpoint: String,
    file: PathBuf,
    write: AsyncMutex<()>,
    bad: Mutex<(Instant, u32)>,
}
type App = Arc<Control>;
type Api = std::result::Result<Json<Value>, StatusCode>;
impl Control {
    pub fn create(cfg: Settings, current: watch::Sender<Arc<Inventory>>) -> Result<App> {
        let admin = cfg.admin.as_ref().unwrap();
        let secret = config::read(&admin.token_file, true)?;
        let token = secret.trim();
        ensure!(
            token.len() >= 32 && token.len() <= 256 && token.bytes().all(|b| b.is_ascii_graphic()),
            "invalid admin token"
        );
        Ok(Arc::new(Control {
            current,
            token: format!("Bearer {token}"),
            host: admin.listen.to_string(),
            endpoint: cfg.listen.to_string(),
            file: admin.state_file.clone(),
            cfg,
            write: AsyncMutex::new(()),
            bad: Mutex::new((Instant::now(), 0)),
        }))
    }
    async fn save(&self, inventory: &Inventory, policy: Policy) -> Result<(), StatusCode> {
        let data = Saved {
            policy,
            web_exits: inventory.web.clone(),
        };
        let file = self.file.clone();
        tokio::task::spawn_blocking(move || data.persist(&file))
            .await
            .unwrap()
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
    }
    async fn edit(&self, revision: u64, edit: Edit) -> Api {
        let _guard = self.write.lock().await;
        if !self.cfg.admin.as_ref().unwrap().web_exits {
            return Err(StatusCode::FORBIDDEN);
        }
        let current = self.current.borrow().clone();
        let mut policy = current.service.pool.lock().unwrap().policy.clone();
        if policy.revision != revision {
            return Err(StatusCode::CONFLICT);
        }
        policy.revision = revision.checked_add(1).ok_or(StatusCode::CONFLICT)?;
        let web_exits = edit
            .apply(current.web.clone())
            .map_err(|_| StatusCode::UNPROCESSABLE_ENTITY)?;
        let next = Inventory::prepare(self.cfg.clone(), Some(Saved { policy, web_exits }))
            .await
            .map_err(|_| StatusCode::UNPROCESSABLE_ENTITY)?;
        let policy = next.service.pool.lock().unwrap().policy.clone();
        self.save(&next, policy).await?;
        self.current.send_replace(next);
        Ok(Json(json!({"ok":true})))
    }
    async fn update(&self, mut policy: Policy) -> Api {
        let _guard = self.write.lock().await;
        let current = self.current.borrow().clone();
        let service = &current.service;
        {
            let p = service.pool.lock().unwrap();
            if policy.revision != p.policy.revision {
                return Err(StatusCode::CONFLICT);
            }
            policy
                .validate(&p.policy.order)
                .map_err(|_| StatusCode::UNPROCESSABLE_ENTITY)?;
            if !p.workers.iter().enumerate().any(|(i, w)| {
                !policy.disabled.contains(&w.id) && !w.draining && p.health(i) == Health::Ready
            }) {
                return Err(StatusCode::SERVICE_UNAVAILABLE);
            }
        }
        policy.revision = policy.revision.checked_add(1).ok_or(StatusCode::CONFLICT)?;
        self.save(&current, policy.clone()).await?;
        service.pool.lock().unwrap().install(policy);
        for worker in &service.exits {
            worker.wake.notify_one()
        }
        Ok(Json(json!({"ok":true})))
    }
}
pub fn reset_counter(counter: &mut (Instant, u32)) {
    if counter.0.elapsed() > Duration::from_secs(60) {
        *counter = (Instant::now(), 0)
    }
}
async fn authorize(State(app): State<App>, req: Request<Body>, next: Next) -> Response {
    let h = req.headers();
    if h.get(header::HOST).is_none_or(|v| v != app.host.as_str())
        || h.get(header::ORIGIN)
            .is_some_and(|v| v != format!("http://{}", app.host).as_str())
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    if req.uri().path().starts_with("/api/") {
        let mut counter = app.bad.lock().unwrap();
        reset_counter(&mut counter);
        if counter.1 >= 30 {
            return StatusCode::TOO_MANY_REQUESTS.into_response();
        }
        if !h
            .get(header::AUTHORIZATION)
            .is_some_and(|v| equal(v.as_bytes(), app.token.as_bytes()))
        {
            counter.1 += 1;
            return StatusCode::UNAUTHORIZED.into_response();
        }
    }
    let mut r = next.run(req).await;
    r.headers_mut().insert(header::CONTENT_SECURITY_POLICY,"default-src 'self'; style-src 'self' 'unsafe-inline'; font-src 'self' data:; img-src 'self' data:; frame-ancestors 'none'; object-src 'none'; base-uri 'none'; form-action 'none'".parse().unwrap());
    r.headers_mut()
        .insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
    r.headers_mut()
        .insert(header::X_CONTENT_TYPE_OPTIONS, "nosniff".parse().unwrap());
    r
}
async fn status(State(app): State<App>) -> Json<Value> {
    // Release the routing lock before JSON encoding the sample history.
    let current = app.current.borrow().clone();
    let p = current.service.pool.lock().unwrap().clone();
    let enabled = app.cfg.admin.as_ref().unwrap().web_exits;
    let workers: Vec<_> = p
        .workers
        .iter()
        .enumerate()
        .map(|(i, w)| {
            let entry = current.web.iter().find(|e| enabled && e.id == w.id);
            json!({
                "worker":w, "state":p.state(i), "health":p.health(i),
                "web_socks":entry.map(|e| &e.socks),
                "has_credentials":entry.is_some_and(|e| !e.managed && !e.secret.is_empty()),
            })
        })
        .collect();
    Json(
        json!({"web_exits":enabled,"wireproxy":app.cfg.wireproxy.is_some(),"endpoint":app.endpoint,"policy":p.policy,"exits":workers,"events":p.events,"samples":p.samples,"uptime":p.started.elapsed().as_secs(),"mbps":p.throughput,"now":now(),"remaining":p.until.map(|t|t.saturating_duration_since(Instant::now()).as_secs())}),
    )
}
#[derive(Deserialize)]
struct Change {
    action: String,
    id: Option<String>,
}
async fn change(State(app): State<App>, Json(data): Json<Change>) -> Api {
    let _guard = app.write.lock().await;
    let current = app.current.borrow().clone();
    let service = &current.service;
    let mut p = service.pool.lock().unwrap();
    if data.action == "probe" && data.id.is_none() {
        for b in &service.exits {
            b.wake.notify_one()
        }
    } else {
        let i = p
            .workers
            .iter()
            .position(|w| Some(&w.id) == data.id.as_ref())
            .ok_or(StatusCode::NOT_FOUND)?;
        match data.action.as_str() {
            "probe" => service.exits[i].wake.notify_one(),
            "drain" | "resume" => p
                .drain(i, data.action == "drain")
                .map_err(|_| StatusCode::CONFLICT)?,
            _ => return Err(StatusCode::BAD_REQUEST),
        }
    }
    Ok(Json(json!({"ok":true})))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ExitRequest {
    revision: u64,
    change: Edit,
}

async fn edit_exit(
    State(app): State<App>,
    body: Result<Json<ExitRequest>, axum::extract::rejection::JsonRejection>,
) -> Api {
    // Parser diagnostics may include profile material. Never forward them.
    let Json(data) = body.map_err(|_| StatusCode::BAD_REQUEST)?;
    tokio::spawn(async move { app.edit(data.revision, data.change).await })
        .await
        .unwrap()
}
pub fn routes(app: App) -> Router {
    Router::new()
        .route(
            "/",
            get(async || axum::response::Html(include_str!("../admin/dist/index.html"))),
        )
        .route(
            "/app.js",
            get(async || {
                (
                    [(header::CONTENT_TYPE, "text/javascript")],
                    include_str!("../admin/dist/app.js"),
                )
            }),
        )
        .route(
            "/app.css",
            get(async || {
                (
                    [(header::CONTENT_TYPE, "text/css")],
                    include_str!("../admin/dist/app.css"),
                )
            }),
        )
        .route(
            "/app.svg",
            get(async || {
                (
                    [(header::CONTENT_TYPE, "image/svg+xml")],
                    include_str!("../admin/mark.svg"),
                )
            }),
        )
        .route(
            "/readyz",
            get(|State(app): State<App>| async move {
                if app
                    .current
                    .borrow()
                    .service
                    .pool
                    .lock()
                    .unwrap()
                    .available()
                {
                    StatusCode::OK
                } else {
                    StatusCode::SERVICE_UNAVAILABLE
                }
            }),
        )
        .route("/api/status", get(status))
        .route("/api/change", post(change))
        .route(
            "/api/policy",
            post(|State(app): State<App>, Json(p): Json<Policy>| async move {
                // Let the disk and memory update finish even if the browser disconnects.
                tokio::spawn(async move { app.update(p).await })
                    .await
                    .unwrap()
            }),
        )
        .layer(DefaultBodyLimit::max(16384))
        .route(
            "/api/exits",
            post(edit_exit).layer(DefaultBodyLimit::max(128 * 1024)),
        )
        .layer(from_fn_with_state(app.clone(), authorize))
        .with_state(app)
}
