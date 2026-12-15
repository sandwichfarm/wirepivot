use crate::{
    clients,
    config::{self, Policy, Settings},
    endpoint,
    inventory::{self, Edit, Inventory, Saved},
    mullvad::{Device, Mullvad},
    pool::{Health, Worker, now},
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
    file: PathBuf,
    write: AsyncMutex<()>,
    bad: Mutex<(Instant, u32)>,
    mullvad: Option<Mullvad>,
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
        let mullvad = Mullvad::new(&admin.mullvad_api, crate::worker::connector(&cfg)?)?;
        Ok(Arc::new(Control {
            mullvad,
            current,
            token: format!("Bearer {token}"),
            host: admin.listen.to_string(),
            file: admin.state_file.clone(),
            cfg,
            write: AsyncMutex::new(()),
            bad: Mutex::new((Instant::now(), 0)),
        }))
    }
    async fn save(&self, data: Saved) -> Result<(), StatusCode> {
        let file = self.file.clone();
        tokio::task::spawn_blocking(move || data.persist(&file))
            .await
            .unwrap()
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
    }
    async fn edit(&self, revision: u64, mut edit: Edit) -> Api {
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
        if let Some((route, id)) = edit.dedicate() {
            route
                .apply(&mut policy, &id)
                .map_err(|_| StatusCode::UNPROCESSABLE_ENTITY)?;
        }
        let mut data = current.saved(policy);
        data.web_exits = edit
            .apply(data.web_exits)
            .map_err(|_| StatusCode::UNPROCESSABLE_ENTITY)?;
        inventory::assign_ports(&mut data.web_exits, &self.cfg);
        let (next, plan) = Inventory::prepare(self.cfg.clone(), Some(data), Some(&current))
            .await
            .map_err(|_| StatusCode::UNPROCESSABLE_ENTITY)?;
        self.save(next.saved(plan.policy.clone())).await?;
        // Only changed exits restart. The others keep serving their sessions.
        plan.activate(&next.service);
        self.current.send_replace(next);
        Ok(Json(json!({"ok":true})))
    }
    async fn set_endpoint(&self, change: EndpointChange) -> Api {
        let _guard = self.write.lock().await;
        let current = self.current.borrow().clone();
        if !endpoint::valid(&change.value) {
            return Err(StatusCode::UNPROCESSABLE_ENTITY);
        }
        // A separate compare-and-set lets address edits coexist with an unsaved
        // policy draft, even when there are no workers.
        if *current.client_endpoint.lock().unwrap() != change.previous {
            return Err(StatusCode::CONFLICT);
        }
        let policy = current.service.pool.lock().unwrap().policy.clone();
        let mut data = current.saved(policy);
        data.client_endpoint = change.value.clone();
        self.save(data).await?;
        *current.client_endpoint.lock().unwrap() = change.value;
        Ok(Json(json!({"ok":true})))
    }
    async fn label(&self, change: LabelChange) -> Api {
        let _guard = self.write.lock().await;
        let current = self.current.borrow().clone();
        let labels = current.client_labels.lock().unwrap().clone();
        let labels = clients::relabel(labels, change.address, &change.name)
            .map_err(|_| StatusCode::UNPROCESSABLE_ENTITY)?;
        let policy = current.service.pool.lock().unwrap().policy.clone();
        let mut data = current.saved(policy);
        data.client_labels = labels.clone();
        self.save(data).await?;
        *current.client_labels.lock().unwrap() = labels;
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
                !policy.disabled.contains(&w.id)
                    && !w.draining
                    && matches!(p.health(i), Health::Ready | Health::Degraded)
            }) {
                return Err(StatusCode::SERVICE_UNAVAILABLE);
            }
        }
        policy.revision = policy.revision.checked_add(1).ok_or(StatusCode::CONFLICT)?;
        self.save(current.saved(policy.clone())).await?;
        let mut p = service.pool.lock().unwrap();
        p.install(policy);
        wake(&p.workers);
        Ok(Json(json!({"ok":true})))
    }
}
fn wake(workers: &[Worker]) {
    for b in workers.iter().filter_map(|w| w.backend.as_ref()) {
        b.wake.notify_one()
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
    let ips = tokio::task::spawn_blocking(endpoint::local_ips)
        .await
        .unwrap();
    let listen = app.cfg.listen;
    let automatic = endpoint::automatic(listen, &ips);
    // Release the routing lock before JSON encoding the sample history.
    let current = app.current.borrow().clone();
    let p = current.service.pool.lock().unwrap().clone();
    let custom = current.client_endpoint.lock().unwrap().clone();
    let labels = current.client_labels.lock().unwrap().clone();
    let seen = current.service.clients.list(&labels);
    let effective = if custom.is_empty() {
        automatic.map(|a| a.to_string())
    } else {
        Some(custom.clone())
    };
    let enabled = app.cfg.admin.as_ref().unwrap().web_exits;
    // Exits that share a Mullvad key are one device. Name the group by its first exit.
    let keys: Vec<_> = current
        .web
        .iter()
        .filter(|e| e.managed)
        .filter_map(|e| Some((e.id.as_str(), Device::from_profile(&e.secret)?.key)))
        .collect();
    let device = |id: &str| {
        let key = &keys.iter().find(|(i, _)| *i == id)?.1;
        keys.iter().find(|(_, k)| k == key).map(|(i, _)| *i)
    };
    let workers: Vec<_> = p
        .workers
        .iter()
        .enumerate()
        .map(|(i, w)| {
            let entry = current.web.iter().find(|e| enabled && e.id == w.id);
            json!({
                "worker":w, "state":p.state(i), "health":p.health(i),
                "handover":p.standby(i).is_some(),
                "continent":crate::places::continent(&w.country),
                "web_socks":entry.map(|e| &e.socks),
                "has_credentials":entry.is_some_and(|e| !e.managed && !e.secret.is_empty()),
                "isolate":w.backend.as_ref().map(|b| b.isolate),
                "mullvad_device":entry.and_then(|e| device(&e.id)),
            })
        })
        .collect();
    Json(json!({
        "web_exits":enabled, "wireproxy":app.cfg.wireproxy.is_some(),
        "mullvad":app.mullvad.is_some(), "allow_domains":app.cfg.allow_domains,
        "endpoint":effective, "listen":listen, "loopback":listen.ip().to_canonical().is_loopback(),
        "local_ips":ips, "automatic_endpoint":automatic, "client_endpoint":custom,
        "policy":p.policy,"exits":workers,"events":p.events,"samples":p.samples,
        "uptime":p.started.elapsed().as_secs(),"mbps":p.throughput,"now":now(),
        "active":p.active().iter().map(|&i| &p.workers[i].id).collect::<Vec<_>>(),
        "hits":p.hits, "clients":seen
    }))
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
        wake(&p.workers)
    } else {
        let i = p
            .workers
            .iter()
            .position(|w| Some(&w.id) == data.id.as_ref())
            .ok_or(StatusCode::NOT_FOUND)?;
        match data.action.as_str() {
            "probe" => wake(&p.workers[i..=i]),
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
struct RouteTest {
    policy: Policy,
    host: String,
    port: u16,
    client: Option<std::net::IpAddr>,
}
// Which rule of a draft policy a destination would match. Nothing is sent.
async fn route(State(app): State<App>, Json(t): Json<RouteTest>) -> Api {
    let ids = app
        .current
        .borrow()
        .service
        .pool
        .lock()
        .unwrap()
        .policy
        .order
        .clone();
    t.policy
        .validate(&ids)
        .map_err(|_| StatusCode::UNPROCESSABLE_ENTITY)?;
    let target = crate::protocol::Target {
        host: t.host,
        port: t.port,
    };
    let rule = t.policy.rules.iter().position(|r| {
        !r.off
            && crate::rules::Matcher::new(r)
                .unwrap()
                .matches(&target, t.client)
    });
    Ok(Json(json!({ "rule": rule })))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EndpointChange {
    previous: String,
    value: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LabelChange {
    address: std::net::IpAddr,
    // Empty removes the label.
    name: String,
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
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MullvadAccount {
    account: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MullvadPick {
    id: String,
    city: String,
    country: String,
    pubkey: String,
    ipv4: String,
}
// Exactly one key source: an account number registers a new device, `from`
// reuses the WireGuard key of an existing Mullvad exit, and `key` with
// `address` uses a device the user already has. Only the first needs an account.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MullvadImport {
    revision: u64,
    account: Option<String>,
    from: Option<String>,
    key: Option<String>,
    address: Option<String>,
    exits: Vec<MullvadPick>,
}
fn mullvad_api(app: &App) -> Result<&Mullvad, StatusCode> {
    app.mullvad.as_ref().ok_or(StatusCode::NOT_FOUND)
}
// Account numbers are dropped with the request. Nothing here keeps or logs them.
async fn mullvad_account(
    State(app): State<App>,
    body: Result<Json<MullvadAccount>, axum::extract::rejection::JsonRejection>,
) -> Api {
    let Json(data) = body.map_err(|_| StatusCode::BAD_REQUEST)?;
    mullvad_api(&app)?.account(&data.account).await.map(Json)
}
async fn mullvad_import(
    State(app): State<App>,
    body: Result<Json<MullvadImport>, axum::extract::rejection::JsonRejection>,
) -> Api {
    let Json(data) = body.map_err(|_| StatusCode::BAD_REQUEST)?;
    // Finish even if the browser disconnects, so a registered device is
    // either used or removed again. Its private key exists nowhere else.
    tokio::spawn(import_mullvad(app, data)).await.unwrap()
}
async fn import_mullvad(app: App, data: MullvadImport) -> Api {
    let api = mullvad_api(&app)?;
    let given = (data.key.as_deref(), data.address.as_deref());
    let (device, registered) = match (&data.account, &data.from, given) {
        (None, None, (Some(key), Some(address))) => (
            Device::given(key, address).ok_or(StatusCode::BAD_REQUEST)?,
            None,
        ),
        (None, Some(from), (None, None)) => {
            let current = app.current.borrow().clone();
            let entry = current.web.iter().find(|e| &e.id == from && e.managed);
            let device = entry.and_then(|e| Device::from_profile(&e.secret));
            (device.ok_or(StatusCode::UNPROCESSABLE_ENTITY)?, None)
        }
        (Some(account), None, (None, None)) => {
            if data.exits.is_empty() {
                return Err(StatusCode::UNPROCESSABLE_ENTITY);
            }
            let (device, registration) = api.register(account).await?;
            (device, Some(registration))
        }
        _ => return Err(StatusCode::BAD_REQUEST),
    };
    let exits = data
        .exits
        .into_iter()
        .map(|p| {
            Ok(inventory::Definition {
                secret: device.profile(&p.pubkey, &p.ipv4)?,
                id: p.id,
                city: p.city,
                country: p.country,
                socks: String::new(),
                managed: true,
                isolate: Default::default(),
            })
        })
        .collect::<Result<Vec<_>>>();
    let result = match exits {
        Ok(exits) => app.edit(data.revision, Edit::Import { exits }).await,
        Err(_) => Err(StatusCode::UNPROCESSABLE_ENTITY),
    };
    match (result, registered) {
        (Ok(_), device) => Ok(Json(json!({"ok":true, "device":device.map(|d| d.name)}))),
        (Err(code), Some(device)) => {
            api.remove(&device).await;
            Err(code)
        }
        (Err(code), None) => Err(code),
    }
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
        .route(
            "/api/endpoint",
            post(
                |State(app): State<App>, Json(change): Json<EndpointChange>| async move {
                    tokio::spawn(async move { app.set_endpoint(change).await })
                        .await
                        .unwrap()
                },
            ),
        )
        .route("/api/change", post(change))
        .route(
            "/api/clients",
            post(
                |State(app): State<App>, Json(change): Json<LabelChange>| async move {
                    tokio::spawn(async move { app.label(change).await })
                        .await
                        .unwrap()
                },
            ),
        )
        .route("/api/route", post(route))
        .route(
            "/api/mullvad/relays",
            get(
                |State(app): State<App>| async move { mullvad_api(&app)?.relays().await.map(Json) },
            ),
        )
        .route("/api/mullvad/account", post(mullvad_account))
        .route(
            "/api/policy",
            post(|State(app): State<App>, Json(p): Json<Policy>| async move {
                // Let the disk and memory update finish even if the browser disconnects.
                tokio::spawn(async move { app.update(p).await })
                    .await
                    .unwrap()
            }),
        )
        .layer(DefaultBodyLimit::max(256 * 1024))
        .route(
            "/api/exits",
            post(edit_exit).layer(DefaultBodyLimit::max(512 * 1024)),
        )
        .route(
            "/api/mullvad/import",
            post(mullvad_import).layer(DefaultBodyLimit::max(64 * 1024)),
        )
        .layer(from_fn_with_state(app.clone(), authorize))
        .with_state(app)
}
