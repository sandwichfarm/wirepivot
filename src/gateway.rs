use crate::{
    clients::Clients,
    pool::{Lease, Shared},
    protocol::{self, Access},
    worker::Backend,
};
use anyhow::Result;
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncWrite, AsyncWriteExt, ReadBuf, copy_bidirectional_with_sizes},
    net::TcpStream,
    sync::Notify,
    time::{Instant, timeout, timeout_at},
};

// One gateway serves for the life of the process. Exit edits replace workers in its pool.
pub struct Gateway {
    pub pool: Shared,
    pub access: Access,
    pub traffic: AtomicU64,
    pub failed: Arc<Notify>,
    pub retiring: Mutex<Vec<Arc<Backend>>>,
    pub clients: Clients,
}
impl Gateway {
    pub fn new(pool: Shared, access: Access) -> Self {
        Self {
            pool,
            access,
            traffic: AtomicU64::new(0),
            failed: Arc::new(Notify::new()),
            retiring: Mutex::new(Vec::new()),
            clients: Clients::default(),
        }
    }
    pub async fn serve(&self, mut client: TcpStream) -> Result<()> {
        client.set_nodelay(true)?;
        let peer = client.peer_addr().ok().map(|a| a.ip());
        let idle = self.pool.lock().unwrap().policy.tuning.idle;
        let req = timeout(
            Duration::from_secs(5),
            protocol::handshake(&mut client, self.access.auth.as_deref()),
        )
        .await??;
        if !req.target.allowed(&self.access) {
            return protocol::reply(&mut client, req.http, 2).await;
        }
        // A rule may block the destination, which SOCKS reports as refused by ruleset.
        let (way, rule) = self.pool.lock().unwrap().decide_rule(&req.target, peer);
        // Counted from here until the connection ends.
        let visit = peer.map(|ip| self.clients.visit(ip, rule));
        let Some(way) = way else {
            visit.iter().for_each(|v| v.block());
            return protocol::reply(&mut client, req.http, 2).await;
        };
        let bytes = visit.as_ref().map(|v| v.bytes.clone()).unwrap_or_default();
        // Set by the first exit's pool, whose connect budget applies.
        let mut deadline = None;
        let mut skip = None;
        for _ in 0..2 {
            let Some(lease) = Lease::take(&self.pool, skip, &way) else {
                break;
            };
            let i = lease.index;
            let exit = lease.backend.clone().expect("routable exits have a worker");
            let budget = self.pool.lock().unwrap().tuning(i).budget;
            let deadline = *deadline.get_or_insert(Instant::now() + Duration::from_secs(budget));
            let until = deadline.min(Instant::now() + Duration::from_millis(budget * 500));
            let auth = exit.credentials(peer, &req.target);
            let response = timeout_at(
                until,
                protocol::connect(&exit.endpoint, auth.as_deref(), &req.target),
            )
            .await;
            match response {
                Ok(Ok((mut upstream, code))) => {
                    protocol::reply(&mut client, req.http, code).await?;
                    if code != 0 {
                        return Ok(());
                    }
                    // This is the commit point. Neither buffered nor relayed client bytes are retried.
                    timeout(Duration::from_secs(idle), upstream.write_all(&req.pending)).await??;
                    for total in [&self.traffic, &*bytes] {
                        total.fetch_add(req.pending.len() as u64, Ordering::Relaxed);
                    }
                    let idle = Duration::from_secs(idle);
                    // A scheduled session ends after its lifetime so the client reconnects elsewhere.
                    let lifetime = lease.lifetime;
                    let cut = exit.cut();
                    let end = async move {
                        match lifetime {
                            Some(d) => tokio::select! {_=cut=>(),_=tokio::time::sleep(d)=>()},
                            None => cut.await,
                        }
                    };
                    return relay(client, upstream, idle, [&self.traffic, &bytes], end).await;
                }
                Ok(Err(_)) => {
                    // The exit may have been replaced while this attempt was in flight.
                    let mut p = self.pool.lock().unwrap();
                    let found = p.find(&exit);
                    let reason = "upstream transport failed";
                    found
                        .into_iter()
                        .for_each(|i| p.observe(i, lease.generation, None, reason));
                }
                Err(_) => (),
            }
            exit.wake.notify_one();
            skip = Some(i);
        }
        protocol::reply(&mut client, req.http, 1).await
    }
}
use std::{
    io,
    pin::Pin,
    task::{Context, Poll},
};
struct Meter<'a> {
    socket: TcpStream,
    bytes: &'a AtomicU64,
    // The gateway's and the client's totals.
    traffic: [&'a AtomicU64; 2],
}
impl AsyncRead for Meter<'_> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.socket).poll_read(cx, buf)
    }
}
impl AsyncWrite for Meter<'_> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let result = Pin::new(&mut self.socket).poll_write(cx, buf);
        if let Poll::Ready(Ok(n)) = result {
            let [gateway, client] = self.traffic;
            self.bytes.fetch_add(n as u64, Ordering::Relaxed);
            gateway.fetch_add(n as u64, Ordering::Relaxed);
            client.fetch_add(n as u64, Ordering::Relaxed);
        }
        result
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.socket).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.socket).poll_shutdown(cx)
    }
}
async fn relay(
    a: TcpStream,
    b: TcpStream,
    idle: Duration,
    traffic: [&AtomicU64; 2],
    cut: impl Future<Output = ()>,
) -> Result<()> {
    let bytes = AtomicU64::new(0);
    let mut a = Meter {
        socket: a,
        bytes: &bytes,
        traffic,
    };
    let mut b = Meter {
        socket: b,
        bytes: &bytes,
        traffic,
    };
    let copy = copy_bidirectional_with_sizes(&mut a, &mut b, 16384, 16384);
    tokio::pin!(copy, cut);
    loop {
        tokio::select! {
        result=&mut copy=>{result?;break}
        _=&mut cut=>break,
        _=tokio::time::sleep(idle)=>if bytes.swap(0,Ordering::Relaxed)==0{break}
        }
    }
    Ok(())
}
