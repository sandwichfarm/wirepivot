use crate::{
    config::{self, Admin, Policy},
    gateway::Gateway,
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
    io::Write,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};
use tempfile::NamedTempFile;
use tokio::{sync::Mutex as AsyncMutex, time::Instant};

pub struct Control {
    pub service: Arc<Gateway>,
    token: String,
    host: String,
    endpoint: String,
    file: PathBuf,
    write: AsyncMutex<()>,
    bad: Mutex<(Instant, u32)>,
}
type App = Arc<Control>;
type Api = std::result::Result<Json<Value>, StatusCode>;
pub fn load(file: &Path, default: Policy) -> Result<Policy> {
    if !file.try_exists()? {
        return Ok(default);
    }
    let policy: Policy = serde_json::from_str(&config::read(file, true)?)?;
    policy.validate(&default.order)?;
    Ok(policy)
}
fn persist(file: &Path, p: &Policy) -> Result<()> {
    let mut tmp = NamedTempFile::new_in(file.parent().unwrap())?;
    tmp.write_all(&serde_json::to_vec_pretty(p)?)?;
    tmp.as_file().sync_all()?;
    tmp.persist(file)?;
    Ok(())
}
impl Control {
    pub fn create(admin: &Admin, service: Arc<Gateway>, endpoint: String) -> Result<App> {
        let secret = config::read(&admin.token_file, true)?;
        let token = secret.trim();
        ensure!(
            token.len() >= 32 && token.len() <= 256 && token.bytes().all(|b| b.is_ascii_graphic()),
            "invalid admin token"
        );
        Ok(Arc::new(Control {
            service,
            token: format!("Bearer {token}"),
            host: admin.listen.to_string(),
            endpoint,
            file: admin.state_file.clone(),
            write: AsyncMutex::new(()),
            bad: Mutex::new((Instant::now(), 0)),
        }))
    }
    async fn update(&self, mut policy: Policy) -> Api {
        let _guard = self.write.lock().await;
        {
            let p = self.service.pool.lock().unwrap();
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
        let (file, data) = (self.file.clone(), policy.clone());
        tokio::task::spawn_blocking(move || persist(&file, &data))
            .await
            .unwrap()
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        self.service.pool.lock().unwrap().install(policy);
        for worker in &self.service.exits {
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
    let p = app.service.pool.lock().unwrap().clone();
    let workers: Vec<_> = p
        .workers
        .iter()
        .enumerate()
        .map(|(i, w)| json!({"worker":w,"state":p.state(i),"health":p.health(i)}))
        .collect();
    Json(
        json!({"endpoint":app.endpoint,"policy":p.policy,"exits":workers,"events":p.events,"samples":p.samples,"uptime":p.started.elapsed().as_secs(),"mbps":p.throughput,"now":now(),"remaining":p.until.map(|t|t.saturating_duration_since(Instant::now()).as_secs())}),
    )
}
#[derive(Deserialize)]
struct Change {
    action: String,
    id: Option<String>,
}
async fn change(State(app): State<App>, Json(data): Json<Change>) -> Api {
    let _guard = app.write.lock().await;
    let mut p = app.service.pool.lock().unwrap();
    if data.action == "probe" && data.id.is_none() {
        for b in &app.service.exits {
            b.wake.notify_one()
        }
    } else {
        let i = p
            .workers
            .iter()
            .position(|w| Some(&w.id) == data.id.as_ref())
            .ok_or(StatusCode::NOT_FOUND)?;
        match data.action.as_str() {
            "probe" => app.service.exits[i].wake.notify_one(),
            "drain" | "resume" => p
                .drain(i, data.action == "drain")
                .map_err(|_| StatusCode::CONFLICT)?,
            _ => return Err(StatusCode::BAD_REQUEST),
        }
    }
    Ok(Json(json!({"ok":true})))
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
                if app.service.pool.lock().unwrap().available() {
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
        .layer(from_fn_with_state(app.clone(), authorize))
        .with_state(app)
}
