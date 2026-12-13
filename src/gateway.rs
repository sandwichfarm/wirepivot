use crate::{
    pool::{Lease, Shared},
    protocol::{self, Access},
    worker::Backend,
};
use anyhow::Result;
use std::{
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncWrite, AsyncWriteExt, ReadBuf, copy_bidirectional_with_sizes},
    net::TcpStream,
    time::{Instant, timeout, timeout_at},
};

pub struct Gateway {
    pub pool: Shared,
    pub exits: Vec<Arc<Backend>>,
    pub access: Access,
    pub traffic: AtomicU64,
}
impl Gateway {
    pub async fn serve(&self, mut client: TcpStream) -> Result<()> {
        client.set_nodelay(true)?;
        let (budget, idle) = {
            let p = self.pool.lock().unwrap();
            (p.policy.tuning.budget, p.policy.tuning.idle)
        };
        let req = timeout(
            Duration::from_secs(5),
            protocol::handshake(&mut client, self.access.auth.as_deref()),
        )
        .await??;
        if !req.target.allowed(&self.access) {
            return protocol::reply(&mut client, req.http, 2).await;
        }
        let deadline = Instant::now() + Duration::from_secs(budget);
        let mut skip = None;
        for _ in 0..2 {
            let Some(lease) = Lease::acquire(&self.pool, skip) else {
                break;
            };
            let i = lease.index;
            let exit = &self.exits[i];
            let until = deadline.min(Instant::now() + Duration::from_millis(budget * 500));
            let response = timeout_at(
                until,
                protocol::connect(&exit.endpoint, exit.auth.as_deref(), &req.target),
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
                    self.traffic
                        .fetch_add(req.pending.len() as u64, Ordering::Relaxed);
                    return relay(client, upstream, Duration::from_secs(idle), &self.traffic).await;
                }
                Ok(Err(_)) => self.pool.lock().unwrap().observe(
                    i,
                    lease.generation,
                    None,
                    "upstream transport failed",
                ),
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
    traffic: &'a AtomicU64,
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
            self.bytes.fetch_add(n as u64, Ordering::Relaxed);
            self.traffic.fetch_add(n as u64, Ordering::Relaxed);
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
async fn relay(a: TcpStream, b: TcpStream, idle: Duration, traffic: &AtomicU64) -> Result<()> {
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
    tokio::pin!(copy);
    loop {
        tokio::select! {
        result=&mut copy=>{result?;break}
        _=tokio::time::sleep(idle)=>if bytes.swap(0,Ordering::Relaxed)==0{break}
        }
    }
    Ok(())
}
