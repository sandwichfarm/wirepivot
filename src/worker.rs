use crate::{
    config::{self, Settings},
    pool::Shared,
    protocol::{self, Target},
};
use anyhow::{Result, ensure};
use axum::http::Uri;
use std::{io::Write, path::PathBuf, process::Stdio, sync::Arc, time::Duration};
use tempfile::NamedTempFile;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::Command,
    sync::Notify,
    task::JoinSet,
    time::{Instant, sleep, timeout},
};
use tokio_rustls::{
    TlsConnector,
    rustls::{
        ClientConfig, RootCertStore,
        pki_types::{CertificateDer, ServerName, pem::PemObject},
    },
};

pub struct Backend {
    pub endpoint: String,
    pub auth: Option<String>,
    pub wake: Notify,
    managed: Option<(PathBuf, NamedTempFile)>,
}
impl Backend {
    pub async fn prepare(cfg: &Settings, i: usize) -> Result<Self> {
        let exit = &cfg.exits[i];
        let mut worker = Self {
            endpoint: exit.socks.clone(),
            auth: exit.auth_file.as_deref().map(config::auth).transpose()?,
            wake: Notify::new(),
            managed: None,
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
                timeout(Duration::from_secs(10), worker.command().arg("-n").status())
                    .await??
                    .success(),
                "wireproxy rejected exit {}",
                exit.id
            );
        }
        Ok(worker)
    }
    fn command(&self) -> Command {
        let (bin, file) = self.managed.as_ref().unwrap();
        let mut cmd = Command::new(bin);
        cmd.env_clear()
            .arg("-c")
            .arg(file.path())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        cmd
    }
    pub async fn supervise(self: Arc<Self>, pool: Shared, i: usize) {
        let mut delay = 1;
        loop {
            let start = Instant::now();
            if let Ok(mut child) = self.command().spawn() {
                self.wake.notify_one();
                let _ = child.wait().await;
            }
            {
                let mut p = pool.lock().unwrap();
                let generation = p.workers[i].generation;
                p.observe(i, generation, None, "worker stopped");
            }
            delay = restart_delay(delay, start.elapsed());
            sleep(jitter(delay)).await;
            delay = (delay * 2).min(60);
        }
    }
    async fn test(&self, url: &Uri, tls: TlsConnector) -> Result<()> {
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
        let mut head = [0; 13];
        conn.read_exact(&mut head).await?;
        ensure!(
            &head == b"HTTP/1.1 204 " || &head == b"HTTP/1.0 204 ",
            "expected HTTPS 204"
        );
        Ok(())
    }
    pub async fn monitor(
        self: Arc<Self>,
        pool: Shared,
        i: usize,
        urls: Vec<Uri>,
        tls: TlsConnector,
    ) {
        loop {
            let (generation, t) = {
                let p = pool.lock().unwrap();
                (p.workers[i].generation, p.policy.tuning.clone())
            };
            let mut pending = JoinSet::new();
            let start = Instant::now();
            for url in &urls {
                let (b, url, c) = (self.clone(), url.clone(), tls.clone());
                pending.spawn(async move { b.test(&url, c).await });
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
                p.observe(
                    i,
                    generation,
                    success.then(|| start.elapsed().as_millis() as u64),
                    if success {
                        "HTTPS probe passed"
                    } else {
                        "HTTPS probe failed"
                    },
                );
                p.workers[i].failures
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
