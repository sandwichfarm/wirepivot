use crate::{
    config::{self, Isolate, Settings, Speed},
    pool::Shared,
    protocol::{self, Target},
    rules::Probe,
};
use anyhow::{Result, ensure};
use axum::http::Uri;
use std::{io::Write, path::PathBuf, process::Stdio, sync::Arc, time::Duration};
use tempfile::NamedTempFile;
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpStream,
    process::Command,
    sync::{Notify, watch},
    task::JoinSet,
    time::{Instant, sleep, timeout, timeout_at},
};
use tokio_rustls::{
    TlsConnector,
    rustls::{
        ClientConfig, RootCertStore,
        pki_types::{CertificateDer, ServerName, pem::PemObject},
    },
};

// A backend moves through these phases once. Sessions end at CUT, and new
// managed workers start only after every draining managed worker is STOPPED.
const RETIRING: u8 = 1;
const CUT: u8 = 2;
const STOPPED: u8 = 3;
// Longest a retiring tunnel stands in for a successor that never becomes ready.
const HANDOVER_LIMIT: Duration = Duration::from_secs(60);
// Longest a speed test reads its response.
const SPEED_TIME: Duration = Duration::from_secs(15);
static GAUGE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

pub struct Backend {
    pub id: String,
    pub endpoint: String,
    pub auth: Option<String>,
    pub isolate: Isolate,
    // Mixed into isolation usernames, so they reveal no client address or host.
    salt: u64,
    pub wake: Notify,
    // Everything that requires a new worker process when it changes.
    pub key: Vec<u8>,
    // Private key and peer of a managed exit. Two live tunnels with the same
    // identity steal each other's sessions, so a successor waits for this one.
    pub identity: Option<String>,
    managed: Option<(PathBuf, NamedTempFile)>,
    secret: Option<NamedTempFile>,
    phase: watch::Sender<u8>,
    sessions: watch::Sender<u64>,
    // Set while this retiring tunnel stands in for a successor that is not ready.
    held: watch::Sender<bool>,
    // Cold backends run no worker and send no probes. The pool sets this.
    warm: watch::Sender<bool>,
    // Counts the times this backend went cold. Sessions open then close.
    cooled: watch::Sender<u64>,
}
pub struct Runtime {
    pub urls: Vec<Uri>,
    pub tls: TlsConnector,
    pub drain: Duration,
}
impl Backend {
    pub fn key(cfg: &Settings, i: usize) -> Result<Vec<u8>> {
        let exit = &cfg.exits[i];
        let mut key = format!("{}\0{}\0{:?}\0", exit.id, exit.socks, exit.isolate).into_bytes();
        for (tag, path) in [(b'w', &exit.wg_config), (b'a', &exit.auth_file)] {
            key.push(tag);
            key.extend(
                path.as_deref()
                    .map(std::fs::read)
                    .transpose()?
                    .unwrap_or_default(),
            );
        }
        Ok(key)
    }
    pub async fn prepare(cfg: &Settings, i: usize) -> Result<Self> {
        let exit = &cfg.exits[i];
        let mut worker = Self {
            id: exit.id.clone(),
            endpoint: exit.socks.clone(),
            auth: exit.auth_file.as_deref().map(config::auth).transpose()?,
            isolate: exit.isolate,
            salt: rand::random(),
            wake: Notify::new(),
            key: Self::key(cfg, i)?,
            identity: exit
                .wg_config
                .as_deref()
                .and_then(|p| config::validate_wg(p).ok()),
            managed: None,
            secret: None,
            phase: watch::Sender::new(0),
            sessions: watch::Sender::new(0),
            held: watch::Sender::new(false),
            warm: watch::Sender::new(true),
            cooled: watch::Sender::new(0),
        };
        if let Some(path) = &exit.wg_config {
            let secret = format!("{:032x}", rand::random::<u128>());
            let mut wrapper = NamedTempFile::new()?;
            let content = format!(
                "WGConfig = {}\n[Socks5]\nBindAddress = {}\nUsername = wirepivot\nPassword = {}",
                path.display(),
                exit.socks,
                secret
            );
            wrapper.write_all(content.as_bytes())?;
            worker.auth = Some(format!("wirepivot:{secret}"));
            worker.managed = Some((cfg.wireproxy.clone().unwrap(), wrapper));
            ensure!(
                timeout(
                    Duration::from_secs(10),
                    worker
                        .command()
                        .arg("-n")
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .status()
                )
                .await??
                .success(),
                "wireproxy rejected exit {}",
                exit.id
            );
        }
        Ok(worker)
    }
    // SOCKS5 credentials for one stream. With isolation each client, host or
    // connection gets its own made-up login, so Tor gives it its own circuit.
    pub fn credentials(&self, peer: Option<std::net::IpAddr>, target: &Target) -> Option<String> {
        use std::hash::{Hash, Hasher};
        let mut h = std::hash::DefaultHasher::new();
        self.salt.hash(&mut h);
        match self.isolate {
            Isolate::Off => return self.auth.clone(),
            Isolate::Client => peer.hash(&mut h),
            Isolate::Host => target.host.to_ascii_lowercase().hash(&mut h),
            Isolate::Connection => rand::random::<u64>().hash(&mut h),
        }
        Some(format!("wirepivot-{:016x}:isolate", h.finish()))
    }
    // Keep a private profile on disk for as long as this worker may restart.
    pub fn keep(&mut self, file: Option<NamedTempFile>) {
        self.secret = file;
    }
    pub fn managed(&self) -> bool {
        self.managed.is_some()
    }
    pub fn enter(&self) {
        self.sessions.send_modify(|n| *n += 1)
    }
    pub fn leave(&self) {
        self.sessions.send_modify(|n| *n -= 1)
    }
    async fn until(&self, phase: u8) {
        let _ = self.phase.subscribe().wait_for(|p| *p >= phase).await;
    }
    // Resolves when the backend's sessions must close: it stops, or it goes
    // cold after the session started.
    pub fn cut(self: &Arc<Self>) -> impl Future<Output = ()> + use<> {
        let me = self.clone();
        let mut cooled = self.cooled.subscribe();
        async move {
            tokio::select! {
                _ = me.until(CUT) => (),
                _ = cooled.changed() => (),
            }
        }
    }
    pub fn heat(&self, warm: bool) {
        self.warm
            .send_if_modified(|w| std::mem::replace(w, warm) != warm);
    }
    pub fn retire(&self) {
        self.phase.send_modify(|p| *p = (*p).max(RETIRING))
    }
    pub fn hold(&self) {
        self.held.send_replace(true);
    }
    pub fn release(&self) {
        self.held.send_replace(false);
    }
    pub fn is_cut(&self) -> bool {
        *self.phase.borrow() >= CUT
    }
    pub fn is_stopped(&self) -> bool {
        *self.phase.borrow() == STOPPED
    }
    pub async fn stopped(&self) {
        self.until(STOPPED).await
    }
    // Run this backend's worker and health checks until it is retired, then drain
    // its sessions and stop. `after` lists draining workers that may share its
    // WireGuard identity or port.
    pub async fn run(
        self: Arc<Self>,
        pool: Shared,
        after: Vec<Arc<Backend>>,
        runtime: Arc<Runtime>,
        failed: Arc<Notify>,
    ) {
        for previous in after {
            previous.stopped().await
        }
        let mut tasks = JoinSet::new();
        let mut warm = self.warm.subscribe();
        'run: loop {
            tokio::select! {
                biased;
                _ = self.until(RETIRING) => break,
                _ = warm.wait_for(|w| *w) => (),
            }
            if self.managed() {
                tasks.spawn(self.clone().supervise(pool.clone()));
            }
            let (urls, tls) = (runtime.urls.clone(), runtime.tls.clone());
            tasks.spawn(self.clone().monitor(pool.clone(), urls, tls.clone()));
            tasks.spawn(self.clone().gauge(pool.clone(), tls));
            loop {
                tokio::select! {
                    _ = warm.wait_for(|w| !*w) => (),
                    _ = self.until(RETIRING) => break 'run,
                    Some(_) = tasks.join_next() => {
                        failed.notify_one();
                        break 'run;
                    }
                }
                // Going cold: let open sessions finish within the drain window
                // first. Warming again within it keeps the worker and its streams.
                let mut sessions = self.sessions.subscribe();
                tokio::select! {
                    _ = timeout(runtime.drain, sessions.wait_for(|n| *n == 0)) => break,
                    _ = warm.wait_for(|w| *w) => (),
                    _ = self.until(RETIRING) => break 'run,
                }
            }
            // Streams still open after the drain window close, as on removal.
            self.cooled.send_modify(|n| *n += 1);
            tasks.shutdown().await;
        }
        self.until(RETIRING).await;
        // Make before break: the drain window starts once the successor is ready.
        let mut held = self.held.subscribe();
        let _ = timeout(HANDOVER_LIMIT, held.wait_for(|h| !*h)).await;
        let mut sessions = self.sessions.subscribe();
        let _ = timeout(runtime.drain, sessions.wait_for(|n| *n == 0)).await;
        self.phase.send_replace(CUT);
        tasks.shutdown().await;
        self.phase.send_replace(STOPPED);
    }
    fn command(&self) -> Command {
        let (bin, file) = self.managed.as_ref().unwrap();
        let mut cmd = Command::new(bin);
        cmd.env_clear()
            .arg("-c")
            .arg(file.path())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        cmd
    }
    async fn listening(&self) {
        while TcpStream::connect(&self.endpoint).await.is_err() {
            sleep(Duration::from_millis(100)).await
        }
    }
    pub async fn supervise(self: Arc<Self>, pool: Shared) {
        let mut delay = 1;
        loop {
            let start = Instant::now();
            if let Ok(mut child) = self.command().spawn() {
                tokio::spawn(log(self.id.clone(), child.stdout.take().unwrap()));
                tokio::spawn(log(self.id.clone(), child.stderr.take().unwrap()));
                // Probe only once the worker accepts SOCKS connections.
                tokio::select! {
                    _ = child.wait() => (),
                    _ = timeout(Duration::from_secs(10), self.listening()) => {
                        self.wake.notify_one();
                        let _ = child.wait().await;
                    }
                }
            }
            {
                let mut p = pool.lock().unwrap();
                if let Some(i) = p.find(&self) {
                    let generation = p.workers[i].generation;
                    p.fail(i, generation, "worker stopped");
                }
            }
            delay = restart_delay(delay, start.elapsed());
            sleep(jitter(delay)).await;
            delay = (delay * 2).min(60);
        }
    }
    async fn check(&self, probe: &Probe, tls: TlsConnector) -> Result<()> {
        match probe {
            Probe::Https(url) => self.test(url, tls).await,
            Probe::Connect(target) => {
                let (_, code) =
                    protocol::connect(&self.endpoint, self.auth.as_deref(), target).await?;
                ensure!(code == 0, "probe rejected");
                Ok(())
            }
        }
    }
    async fn test(&self, url: &Uri, tls: TlsConnector) -> Result<()> {
        let mut conn = self.get(url, tls).await?;
        let mut head = [0; 13];
        conn.read_exact(&mut head).await?;
        ensure!(
            &head == b"HTTP/1.1 204 " || &head == b"HTTP/1.0 204 ",
            "expected HTTPS 204"
        );
        Ok(())
    }
    // Send a GET for the URL through this exit.
    async fn get(
        &self,
        url: &Uri,
        tls: TlsConnector,
    ) -> Result<tokio_rustls::client::TlsStream<TcpStream>> {
        let host = url.host().unwrap().trim_matches(['[', ']']);
        let name = ServerName::try_from(host.to_string())?;
        let target = Target {
            host: host.to_owned(),
            port: url.port_u16().unwrap_or(443),
        };
        let (socket, code) =
            protocol::connect(&self.endpoint, self.auth.as_deref(), &target).await?;
        ensure!(code == 0, "probe rejected");
        let mut conn = tls.connect(name, socket).await?;
        conn.write_all(
            format!(
                "GET {} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\r\n",
                url.path_and_query().unwrap(),
                url.authority().unwrap()
            )
            .as_bytes(),
        )
        .await?;
        Ok(conn)
    }
    // Download up to `size` megabytes through this exit and return the Mbps.
    // The clock starts once the response headers arrive.
    pub async fn download(&self, speed: &Speed, tls: TlsConnector) -> Result<f64> {
        let deadline = Instant::now() + SPEED_TIME * 2;
        let url = config::probe(&speed.url)?;
        let conn = timeout_at(deadline, self.get(&url, tls)).await??;
        // Headers may take 16 KiB at most. The body is limited by size and time.
        let mut conn = BufReader::new(conn.take(16384));
        let mut line = String::new();
        timeout_at(deadline, conn.read_line(&mut line)).await??;
        ensure!(
            line.starts_with("HTTP/1.1 200 ") || line.starts_with("HTTP/1.0 200 "),
            "expected HTTPS 200"
        );
        while line != "\r\n" {
            line.clear();
            let n = timeout_at(deadline, conn.read_line(&mut line)).await??;
            ensure!(n > 0, "incomplete response headers");
        }
        conn.get_mut().set_limit(u64::MAX);
        let (mut body, mut buf) = (0, vec![0; 65536]);
        let start = Instant::now();
        let limit = speed.size as usize * 1_000_000;
        while body < limit {
            match timeout_at(deadline.min(start + SPEED_TIME), conn.read(&mut buf)).await {
                Ok(Ok(n)) if n > 0 => body += n,
                _ => break,
            }
        }
        ensure!(body >= 65536, "response too short to measure");
        Ok(body as f64 * 8. / start.elapsed().as_secs_f64() / 1e6)
    }
    // Test this exit's download speed whenever its pool selects by speed and a
    // test is due. One test runs at a time, so tests do not share bandwidth.
    pub async fn gauge(self: Arc<Self>, pool: Shared, tls: TlsConnector) {
        loop {
            sleep(jitter(5)).await;
            let due = {
                let p = pool.lock().unwrap();
                p.find(&self).and_then(|i| p.speed_test(i))
            };
            let Some(speed) = due else { continue };
            let _turn = GAUGE.lock().await;
            let outcome = self.download(&speed, tls.clone()).await;
            let mut p = pool.lock().unwrap();
            if let Some(i) = p.find(&self) {
                p.measured(i, outcome);
            }
        }
    }
    pub async fn monitor(self: Arc<Self>, pool: Shared, urls: Vec<Uri>, tls: TlsConnector) {
        // A managed worker reports when its SOCKS port is open. A permit stored while
        // the exit was cold must not skip that wait, so check the port as well.
        if self.managed() {
            self.wake.notified().await;
            let _ = timeout(Duration::from_secs(10), self.listening()).await;
        }
        loop {
            // A pool may have its own probes and thresholds.
            let (generation, t, custom) = {
                let p = pool.lock().unwrap();
                match p.find(&self) {
                    Some(i) => (p.workers[i].generation, p.tuning(i).clone(), p.probes(i)),
                    None => (0, p.policy.tuning.clone(), None),
                }
            };
            let pool_probes = custom.is_some();
            let probes = custom.unwrap_or_else(|| urls.iter().cloned().map(Probe::Https).collect());
            let mut pending = JoinSet::new();
            let start = Instant::now();
            for probe in probes {
                let (b, c) = (self.clone(), tls.clone());
                pending.spawn(async move { b.check(&probe, c).await });
            }
            let success = timeout(Duration::from_secs(t.timeout), async {
                while let Some(out) = pending.join_next().await {
                    if matches!(out, Ok(Ok(()))) {
                        return true;
                    }
                }
                false
            })
            .await
            .unwrap_or(false);
            drop(pending);
            let failures = {
                let mut p = pool.lock().unwrap();
                let found = p.find(&self);
                found.map_or(0, |i| {
                    p.observe(
                        i,
                        generation,
                        success.then(|| start.elapsed().as_millis() as u64),
                        match (pool_probes, success) {
                            (false, true) => "HTTPS probe passed",
                            (false, false) => "HTTPS probe failed",
                            (true, true) => "Pool probe passed",
                            (true, false) => "Pool probe failed",
                        },
                    );
                    p.workers[i].failures
                })
            };
            let delay = if failures == 0 {
                t.interval
            } else {
                (1 << failures.min(6)).min(60)
            };
            tokio::select! {_=sleep(jitter(delay))=>(),_=self.wake.notified()=>()}
        }
    }
}
// Forward worker output with a per-minute budget, skipping routine WireGuard
// startup, configuration and keepalive lines so handshakes and errors remain.
pub fn notable(line: &str) -> bool {
    !["Routine:", "UAPI:", "keepalive"]
        .iter()
        .any(|s| line.contains(s))
}
async fn log(id: String, stream: impl AsyncRead + Unpin) {
    // Read to EOF whatever the bytes are. Closing the pipe early would stop the worker.
    let mut reader = BufReader::new(stream);
    let mut buf = Vec::new();
    let mut window = (Instant::now(), 0);
    while reader.read_until(b'\n', &mut buf).await.unwrap_or(0) > 0 {
        let line = String::from_utf8_lossy(&buf);
        let line = line.trim_end();
        crate::admin::reset_counter(&mut window);
        window.1 += u32::from(notable(line));
        if notable(line) && window.1 <= 30 {
            crate::pool::note(format_args!("{id}: {line}"))
        }
        buf.clear();
    }
}
pub fn restart_delay(delay: u64, uptime: Duration) -> u64 {
    if uptime.as_secs() >= 60 { 1 } else { delay }
}
fn jitter(seconds: u64) -> Duration {
    Duration::from_millis((seconds * rand::random_range(900..=1100)).min(60000))
}
pub fn connector(settings: &Settings) -> Result<TlsConnector> {
    let mut roots = RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    if let Some(path) = &settings.probe_ca {
        let pem = config::read(path, false)?;
        roots.add(CertificateDer::from_pem_slice(pem.as_bytes())?)?;
    }
    Ok(Arc::new(
        ClientConfig::builder_with_provider(Arc::new(
            tokio_rustls::rustls::crypto::aws_lc_rs::default_provider(),
        ))
        .with_safe_default_protocol_versions()?
        .with_root_certificates(roots)
        .with_no_client_auth(),
    )
    .into())
}
