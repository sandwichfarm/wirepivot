use std::{
    io::Write,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt, duplex},
    time::advance,
};
use wirepivot::{config::*, pool::*, protocol::*};

fn pool(policy: Mode) -> Shared {
    let order: Vec<String> = ["a", "b", "c"].map(String::from).to_vec();
    let workers = order
        .iter()
        .map(|id| Worker::new(id.clone(), String::new(), String::new(), false))
        .collect();
    let mut p = Pool::new(
        Policy {
            revision: 1,
            policy,
            order,
            disabled: vec![],
            pools: vec![],
            rules: vec![],
            default_route: Route::Default,
            tuning: Tuning {
                min: 2,
                max: 2,
                passes: 1,
                ..Default::default()
            },
        },
        workers,
    );
    for i in 0..3 {
        p.observe(i, 0, Some(3), "fixture")
    }
    Arc::new(Mutex::new(p))
}
fn next(p: &Shared) -> usize {
    Lease::acquire(p, None).unwrap().index
}
#[tokio::test(start_paused = true)]
async fn policies_and_expiration() {
    let p = pool(Mode::RoundRobin);
    assert_eq!((next(&p), next(&p), next(&p), next(&p)), (0, 1, 2, 0));
    p.lock().unwrap().policy.disabled.push("b".into());
    assert_eq!(next(&p), 2);
    p.lock().unwrap().drain(0, true).unwrap();
    assert!(p.lock().unwrap().drain(2, true).is_err());
    assert_eq!(next(&p), 2);
    let p = pool(Mode::Random);
    let mut last = next(&p);
    for _ in 0..1000 {
        let n = next(&p);
        assert_ne!(n, last);
        last = n
    }
    // Failover stays on its active exit until that exit fails, and never moves back.
    let p = pool(Mode::Failover);
    assert_eq!(next(&p), 0);
    p.lock().unwrap().fail(0, 0, "stopped");
    assert_eq!(next(&p), 1);
    p.lock().unwrap().observe(0, 0, Some(7), "stale");
    assert_eq!(p.lock().unwrap().state(0), Health::Down);
    p.lock().unwrap().observe(0, 1, Some(2), "back");
    assert_eq!(p.lock().unwrap().state(0), Health::Ready);
    assert_eq!(next(&p), 1);
    advance(Duration::from_secs(4)).await;
    assert_eq!(next(&p), 1);
    // Overflow and retries borrow another exit without moving the active one.
    p.lock().unwrap().policy.tuning.limit = 1;
    let held = Lease::acquire(&p, None).unwrap();
    assert_eq!(next(&p), 0);
    drop(held);
    assert_eq!(next(&p), 1);
    p.lock().unwrap().policy.tuning.limit = 1024;
    assert_eq!(Lease::acquire(&p, Some(1)).unwrap().index, 0);
    assert_eq!(next(&p), 1);
    // A new strategy starts without an active exit.
    let mut policy = p.lock().unwrap().policy.clone();
    policy.policy = Mode::RoundRobin;
    p.lock().unwrap().install(policy.clone());
    assert!(p.lock().unwrap().active().is_empty());
    policy.policy = Mode::Failover;
    p.lock().unwrap().install(policy);
    assert_eq!(next(&p), 0);
    p.lock().unwrap().fail(0, 2, "stopped");
    // Health evidence goes stale.
    advance(Duration::from_secs(11)).await;
    assert!(!p.lock().unwrap().available());
    p.lock().unwrap().observe(2, 0, Some(1), "fresh");
    assert_eq!(next(&p), 2);
    p.lock().unwrap().policy.tuning.total = 1;
    let ticket = Lease::acquire(&p, None).unwrap();
    assert!(Lease::acquire(&p, None).is_none());
    drop(ticket);
    assert_eq!(p.lock().unwrap().active, 0);
}
#[test]
fn parallel_round_robin() {
    let p = pool(Mode::RoundRobin);
    let threads: Vec<_> = (0..12)
        .map(|_| {
            let p = p.clone();
            std::thread::spawn(move || {
                let mut hits = [0; 3];
                for _ in 0..1200 {
                    hits[next(&p)] += 1;
                }
                hits
            })
        })
        .collect();
    let mut total = [0; 3];
    for t in threads {
        let r = t.join().unwrap();
        for i in 0..3 {
            total[i] += r[i]
        }
    }
    assert_eq!(total, [4800; 3]);
}
#[test]
fn destinations() {
    let mut acl = Access {
        auth: None,
        private: vec![],
        domains: false,
    };
    let allowed = |s: &str, a: &Access| {
        Target {
            host: s.to_string(),
            port: 443,
        }
        .allowed(a)
    };
    for target in [
        "::1",
        "fc00::1",
        "fe80::2",
        "::ffff:127.0.0.1",
        "127.0.0.1",
        "169.254.169.254",
        "10.0.0.1",
        "172.16.0.1",
        "192.168.1.1",
        "100.64.0.1",
        "0.1.0.0",
        "224.0.0.2",
        "255.255.255.255",
        "example.org",
    ] {
        assert!(!allowed(target, &acl), "{target}")
    }
    for target in ["1.1.1.1", "2606:4700:4700::1111"] {
        assert!(allowed(target, &acl))
    }
    acl.domains = true;
    assert!(allowed("cdn-2.example.org", &acl));
    for bad in [
        "127.1",
        "foo..org",
        "localhost",
        "www.localhost",
        "example/abc",
        "-foo.bar",
        "foo-",
        "a\0b",
        "a\nb",
    ] {
        assert!(!allowed(bad, &acl))
    }
    assert!(
        !Target {
            host: "1.2.3.4".into(),
            port: 0
        }
        .allowed(&acl)
    );
}
#[tokio::test]
async fn client_frames() {
    let (mut client, mut sock) = duplex(8192);
    client
        .write_all(b"\x05\x01\x02\x01\x01u\x01p\x05\x01\x00\x03\x03abc\x00\x50")
        .await
        .unwrap();
    let req = handshake(&mut sock, Some("u:p")).await.unwrap();
    assert_eq!(req.target.request(), b"\x05\x01\x00\x03\x03abc\x00\x50");
    let mut auth = [0; 4];
    client.read_exact(&mut auth).await.unwrap();
    assert_eq!(auth, [5, 2, 1, 0]);
    let mut buf = vec![5, 1, 0, 5, 1, 0, 4];
    buf.extend([0; 16]);
    buf.extend([0, 80]);
    client.write_all(&buf).await.unwrap();
    assert_eq!(
        handshake(&mut sock, None).await.unwrap().target.request(),
        buf[3..]
    );
    for bad in [
        &b"\x05\x01\x00"[..],
        b"\x05\x01\x02\x01\x01u\x01q",
        b"CONNECT a:1 HTTP/1.1\r\nHost: a:1\r\n\r\n",
    ] {
        let (mut c, mut s) = duplex(1024);
        c.write_all(bad).await.unwrap();
        c.shutdown().await.unwrap();
        assert!(handshake(&mut s, Some("u:p")).await.is_err());
    }
    for bad in [
        &b"\x05\x01\x00\x05\x03\x00\x01"[..],
        b"\x05\x01\x00\x05\x01\x00\x07",
        b"CONNECT a:1 HTTP/1.1\r\nHost: a:1\r\nContent-Length: 3\r\n\r\n",
        b"CONNECT a:1 HTTP/1.1\r\nHost: b:1\r\n\r\n",
    ] {
        let (mut c, mut s) = duplex(1024);
        c.write_all(bad).await.unwrap();
        c.shutdown().await.unwrap();
        assert!(handshake(&mut s, None).await.is_err());
    }
    client.write_all(b"CONNECT app:443 HTTP/1.1\r\nHost: app:443\r\nProxy-Authorization: Basic dTpw\r\n\r\nabc").await.unwrap();
    assert_eq!(
        handshake(&mut sock, Some("u:p")).await.unwrap().pending,
        b"abc"
    );
    let mut ip = vec![5, 1, 0, 5, 1, 0, 1, 1, 1, 1, 1, 0, 80];
    client.write_all(&ip).await.unwrap();
    assert_eq!(
        handshake(&mut sock, None).await.unwrap().target.host,
        "1.1.1.1"
    );
    ip.clear();
    reply(&mut sock, true, 0).await.unwrap();
    reply(&mut sock, true, 2).await.unwrap();
    reply(&mut sock, true, 1).await.unwrap();
}
#[test]
fn configuration() {
    let mut f = tempfile::NamedTempFile::new().unwrap();
    writeln!(f, "alice:long-password").unwrap();
    assert_eq!(auth(f.path()).unwrap(), "alice:long-password");
    assert!(Settings::load(f.path()).is_err());
    assert!(networks(&["not-a-network".into()]).is_err());
    // A single address needs no prefix length.
    assert_eq!(
        networks(&["10.0.0.5".into()]).unwrap()[0].to_string(),
        "10.0.0.5/32"
    );
    let mut wg = tempfile::NamedTempFile::new().unwrap();
    let simple = "\n[Interface]\nPrivateKey = test\nAddress = 10.1.0.1\nDNS = 10.0.0.1\n[Peer]\nAllowedIPs = 0.0.0.0/0";
    writeln!(wg, "{simple}").unwrap();
    assert_eq!(validate_wg(wg.path()).unwrap(), "test\0");
    writeln!(wg, "PostUp = false").unwrap();
    assert!(validate_wg(wg.path()).is_err());
    let mut c:Settings=toml::from_str("listen = '127.0.0.1:1080'\nallow_anonymous=true\nprobe_urls=['https://example.org/']\n[[exits]]\nid='local'\nsocks='127.0.0.1:7890'").unwrap();
    let mut p = c.validate().unwrap();
    p.tuning.total = 0;
    assert!(p.validate(&p.order).is_err());
    c.exits[0].socks = "127.0.0.1:99999".into();
    assert!(c.validate().is_err());
    c.exits[0].socks = "remote:1080".into();
    c.validate().unwrap();
    c.exits[0].socks = "192.0.2.1:1080".into();
    c.validate().unwrap();
    c.exits[0].auth_file = Some(f.path().to_owned());
    c.validate().unwrap();
    c.listen = "0.0.0.0:1080".parse().unwrap();
    assert!(c.validate().is_err());
    assert!(probe("http://insecure.test").is_err());
}
#[tokio::test]
async fn retry_only_transport_failures() {
    use tokio::net::{TcpListener, TcpStream};
    use wirepivot::{gateway::Gateway, worker::Backend};
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let socks = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let unused = TcpListener::bind("127.0.0.1:0")
        .await
        .unwrap()
        .local_addr()
        .unwrap();
    let config:Settings=toml::from_str(&format!("listen='127.0.0.1:1080'\nprobe_urls=['https://example.net']\nallow_anonymous=true\n[[exits]]\nid='a'\nsocks='{unused}'\n[[exits]]\nid='b'\nsocks='{}'",socks.local_addr().unwrap())).unwrap();
    let p = pool(Mode::RoundRobin);
    let a = Arc::new(Backend::prepare(&config, 0).await.unwrap());
    let b = Arc::new(Backend::prepare(&config, 1).await.unwrap());
    {
        let mut p = p.lock().unwrap();
        p.policy.disabled.push("c".into());
        p.workers[0].backend = Some(a);
        p.workers[1].backend = Some(b);
    }
    let svc = Arc::new(Gateway::new(p.clone(), open()));
    let fake = tokio::spawn(async move {
        let (mut socket, _) = socks.accept().await.unwrap();
        let mut greeting = [0; 3];
        socket.read_exact(&mut greeting).await.unwrap();
        assert_eq!(greeting, [5, 1, 0]);
        socket.write_all(&[5, 0]).await.unwrap();
        let mut cmd = [0; 10];
        socket.read_exact(&mut cmd).await.unwrap();
        assert_eq!(cmd, [5, 1, 0, 1, 1, 1, 1, 1, 0, 80]);
        socket
            .write_all(&[5, 5, 0, 1, 0, 0, 0, 0, 0, 0])
            .await
            .unwrap();
    });
    for (addr, expected) in [("127.0.0.1", 403), ("1.1.1.1", 502)] {
        let mut c = TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let (s, _) = listener.accept().await.unwrap();
        c.write_all(format!("CONNECT {addr}:80 HTTP/1.1\r\nHost: {addr}:80\r\n\r\n").as_bytes())
            .await
            .unwrap();
        svc.serve(s).await.unwrap();
        let mut r = String::new();
        c.read_to_string(&mut r).await.unwrap();
        assert!(r.starts_with(&format!("HTTP/1.1 {expected}")));
    }
    fake.await.unwrap();
    let mut p = p.lock().unwrap();
    // One transport failure is tolerated as degraded. The next one removes the exit.
    assert_eq!((p.state(0), p.workers[0].failures), (Health::Degraded, 1));
    let generation = p.workers[0].generation;
    p.observe(0, generation, None, "upstream transport failed");
    assert_eq!(p.state(0), Health::Down);
    assert_eq!(p.state(1), Health::Ready);
    assert_eq!(p.active, 0);
    assert_eq!(p.workers.iter().map(|w| w.count).sum::<u64>(), 0);
}
fn open() -> Access {
    Access {
        auth: None,
        private: vec![],
        domains: false,
    }
}
#[tokio::test(start_paused = true)]
async fn renewal() {
    let mut counter = (tokio::time::Instant::now(), 30);
    wirepivot::admin::reset_counter(&mut counter);
    assert_eq!(counter.1, 30);
    advance(Duration::from_secs(61)).await;
    wirepivot::admin::reset_counter(&mut counter);
    assert_eq!(counter.1, 0);
    assert_eq!(
        wirepivot::worker::restart_delay(32, Duration::from_secs(70)),
        1
    );
    let (mut client, mut sock) = duplex(4);
    let task = tokio::spawn(async move {
        client
            .write_all(b"CONNECT app:443 HTTP/1.1\r\nHost: app:443\r\nUser-Agent: fixture\r\n\r\n")
            .await
            .unwrap()
    });
    assert_eq!(handshake(&mut sock, None).await.unwrap().target.host, "app");
    task.await.unwrap();
}

#[tokio::test]
async fn missing_worker_and_slow_proxy() {
    use tokio::net::{TcpListener, TcpStream};
    use wirepivot::{gateway::Gateway, worker::Backend};
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("worker");
    std::os::unix::fs::symlink("/usr/bin/true", &bin)
        .or_else(|_| std::os::unix::fs::symlink("/bin/true", &bin))
        .unwrap();
    if !bin.exists() {
        std::fs::remove_file(&bin).unwrap();
        std::os::unix::fs::symlink("/bin/true", &bin).unwrap();
    }
    let slow = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let profile = dir.path().join("mock.conf");
    std::fs::write(&profile, "fixture").unwrap();
    let settings:Settings=toml::from_str(&format!("listen='127.0.0.1:1080'\nprobe_urls=['https://example.net']\nwireproxy='{}'\nallow_anonymous=true\n[[exits]]\nid='a'\nsocks='{}'\nwg_config='{}'",bin.display(),slow.local_addr().unwrap(),profile.display())).unwrap();
    let worker = Arc::new(Backend::prepare(&settings, 0).await.unwrap());
    let p = pool(Mode::Random);
    p.lock().unwrap().workers[0].backend = Some(worker.clone());
    let supervisor = tokio::spawn(worker.clone().supervise(p.clone()));
    tokio::time::timeout(Duration::from_secs(2), async {
        while p.lock().unwrap().state(0) != Health::Down {
            tokio::task::yield_now().await
        }
    })
    .await
    .unwrap();
    std::fs::remove_file(&bin).unwrap();
    tokio::time::timeout(Duration::from_secs(3), async {
        while p.lock().unwrap().workers[0].generation < 2 {
            tokio::time::sleep(Duration::from_millis(50)).await
        }
    })
    .await
    .unwrap();
    supervisor.abort();
    let p = pool(Mode::Failover);
    {
        let mut p = p.lock().unwrap();
        p.policy.disabled = vec!["b".into(), "c".into()];
        p.policy.tuning.budget = 1;
        p.workers[0].backend = Some(worker);
    }
    let g = Gateway::new(p, open());
    let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut c = TcpStream::connect(server.local_addr().unwrap())
        .await
        .unwrap();
    c.write_all(b"CONNECT 1.1.1.1:443 HTTP/1.1\r\nHost: 1.1.1.1:443\r\n\r\n")
        .await
        .unwrap();
    g.serve(server.accept().await.unwrap().0).await.unwrap();
    let mut response = String::new();
    c.read_to_string(&mut response).await.unwrap();
    assert!(response.starts_with("HTTP/1.1 502"));
}
#[tokio::test]
async fn relay_preserves_early_payload_and_half_close() {
    use tokio::net::{TcpListener, TcpStream};
    use wirepivot::{gateway::Gateway, worker::Backend};
    let slow = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let settings:Settings=toml::from_str(&format!("listen='127.0.0.1:1080'\nprobe_urls=['https://example.net']\nallow_anonymous=true\n[[exits]]\nid='a'\nsocks='{}'",slow.local_addr().unwrap())).unwrap();
    let worker = Arc::new(Backend::prepare(&settings, 0).await.unwrap());
    let p = pool(Mode::RoundRobin);
    p.lock().unwrap().workers[0].backend = Some(worker);
    let g = Gateway::new(p, open());
    let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut c = TcpStream::connect(server.local_addr().unwrap())
        .await
        .unwrap();
    let socket = server.accept().await.unwrap().0;
    let gateway = tokio::spawn(async move {
        g.serve(socket).await.unwrap();
        let seen = g.clients.list(&[]);
        assert_eq!(
            (
                seen.len(),
                seen[0].sessions,
                seen[0].connections,
                seen[0].bytes
            ),
            (1, 0, 1, 10)
        );
        assert_eq!(seen[0].route, "");
        g.traffic.into_inner()
    });
    c.write_all(b"CONNECT 1.1.1.1:443 HTTP/1.1\r\nHost: 1.1.1.1:443\r\n\r\nhello")
        .await
        .unwrap();
    c.shutdown().await.unwrap();
    let mut backend = slow.accept().await.unwrap().0;
    let r = handshake(&mut backend, None).await.unwrap();
    assert_eq!(r.target.host, "1.1.1.1");
    reply(&mut backend, false, 0).await.unwrap();
    let mut body = Vec::new();
    backend.read_to_end(&mut body).await.unwrap();
    assert_eq!(body, b"hello");
    backend.write_all(b"world").await.unwrap();
    backend.shutdown().await.unwrap();
    let mut data = String::new();
    c.read_to_string(&mut data).await.unwrap();
    assert_eq!(data, "HTTP/1.1 200 Connection Established\r\n\r\nworld");
    assert_eq!(gateway.await.unwrap(), 10);
}

#[tokio::test]
async fn truncated_or_abandoned_client_frames() {
    // Drop the input at every byte boundary, then repeat with the reply side gone too.
    let auth = b"\x05\x01\x02\x01\x01u\x01p\x05\x01\x00\x03\x03abc\x00\x50";
    let ipv4 = b"\x05\x01\x00\x05\x01\x00\x01\x01\x01\x01\x01\x00\x50";
    let ipv6 = b"\x05\x01\x00\x05\x01\x00\x04\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x01\x00\x50";
    for (frame, secret) in [
        (&auth[..], Some("u:p")),
        (&ipv4[..], None),
        (&ipv6[..], None),
    ] {
        for end in 0..frame.len() {
            let (mut client, mut sock) = duplex(128);
            client.write_all(&frame[..end]).await.unwrap();
            client.shutdown().await.unwrap();
            assert!(handshake(&mut sock, secret).await.is_err());
        }
    }
    for (frame, secret) in [
        (&b"\x05\x01\x00\x05\x01\x00\x03\x01\xff\x00\x50"[..], None),
        (b"\x05\x01\x00\x05\x02\x00\x01", None),
        (b"\x05\x01\x00", Some("u:p")),
        (auth, Some("u:p")),
        (b"CONNECT [invalid HTTP/1.1\r\nHost: a\r\n\r\n", None),
        (b"CONNECT a:1 HTTP/1.1\r\nBad header\r\n\r\n", None),
        (b"CONNECT a HTTP/1.1\r\nHost: a\r\n\r\n", None),
        (b"CONNECT a:1 HTTP/1.1\r\nHost: a:1\r\n\r\n", Some("u:p")),
    ] {
        for close in [false, true] {
            let (mut client, mut sock) = duplex(256);
            client.write_all(frame).await.unwrap();
            client.shutdown().await.unwrap();
            if close {
                drop(client)
            }
            assert_eq!(
                handshake(&mut sock, secret).await.is_ok(),
                !close && frame == auth
            );
        }
    }
    for http in [true, false] {
        let (client, mut sock) = duplex(16);
        drop(client);
        assert!(reply(&mut sock, http, 1).await.is_err());
    }
}

#[tokio::test]
async fn truncated_upstream_responses() {
    use tokio::net::TcpListener;
    let target = Target {
        host: "1.1.1.1".into(),
        port: 80,
    };
    for (reply, secret) in [
        (&b""[..], "u:p"),
        (b"\x05\x02", "invalid"),
        (b"\x05\x02", "u:p"),
        (b"\x05\x02\x01\x00", "u:p"),
        (b"\x05\x02\x01\x00\x05\x00\x00\x01", "u:p"),
    ] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let fake = tokio::spawn(async move {
            let (mut peer, _) = listener.accept().await.unwrap();
            peer.write_all(reply).await.unwrap();
            peer.shutdown().await.unwrap();
            let _ = peer.read_to_end(&mut vec![]).await;
        });
        assert!(connect(&addr, Some(secret), &target).await.is_err());
        fake.await.unwrap();
    }
}

#[test]
fn no_healthy_exit_in_each_mode() {
    for mode in [Mode::RoundRobin, Mode::Random, Mode::Failover] {
        let p = pool(mode);
        for i in 0..3 {
            p.lock().unwrap().observe(i, 0, None, "unavailable");
        }
        assert!(Lease::acquire(&p, None).is_some());
        for i in 0..3 {
            p.lock().unwrap().observe(i, 0, None, "unavailable");
        }
        assert!(Lease::acquire(&p, None).is_none());
    }
}

#[test]
fn invalid_local_files_and_routes() {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt, path::Path};
    use wirepivot::{inventory::Saved, worker};
    let tmp = tempfile::tempdir().unwrap();
    let f = tmp.path().join("missing");
    assert!(Settings::load(&f).is_err());
    assert!(auth(&f).is_err());
    assert!(validate_wg(&f).is_err());
    assert!(validate_wg(Path::new(OsStr::from_bytes(b"/bad\xff"))).is_err());
    let mut file = tempfile::NamedTempFile::new().unwrap();
    file.write_all(&[255]).unwrap();
    assert!(read(file.path(), true).is_err());
    let mut wg = tempfile::NamedTempFile::new().unwrap();
    writeln!(wg,"[Interface]\nPrivateKey = fixture\nDNS = ::1\nMTU = 1280\nListenPort = 1234\n[Peer]\nPublicKey = peer\nAllowedIPs = ::/0").unwrap();
    // One device key may serve many peers. The pair identifies the tunnel.
    assert_eq!(validate_wg(wg.path()).unwrap(), "fixture\0peer");
    writeln!(wg, "malformed").unwrap();
    assert!(validate_wg(wg.path()).is_err());
    let mut file = tempfile::NamedTempFile::new().unwrap();
    writeln!(file, "no-separator").unwrap();
    assert!(auth(file.path()).is_err());
    let mut cfg = Settings::load(Path::new("examples/external.toml")).unwrap();
    let policy = cfg.validate().unwrap();
    assert!(Saved::load(file.path()).is_err());
    assert!(Saved::load(&file.path().join("bad")).is_err());
    let mut invalid = policy.clone();
    invalid.revision = 0;
    std::fs::write(file.path(), serde_json::to_string(&invalid).unwrap()).unwrap();
    assert!(Saved::load(file.path()).is_err());
    cfg.probe_ca = Some(f.clone());
    assert!(worker::connector(&cfg).is_err());
    cfg.probe_ca = Some(file.path().to_owned());
    assert!(worker::connector(&cfg).is_err());
    cfg.client_auth = Some(f.clone());
    cfg.listen = "0.0.0.0:1080".parse().unwrap();
    cfg.clients.clear();
    assert!(cfg.validate().is_err());
    cfg.clients = vec!["bad".into()];
    assert!(cfg.validate().is_err());
    cfg.clients = vec!["127.0.0.0/8".into()];
    cfg.allow_private = vec!["bad".into()];
    assert!(cfg.validate().is_err());
    cfg.allow_private.clear();
    cfg.probe_urls = vec!["bad uri".into()];
    assert!(cfg.validate().is_err());
    cfg.probe_urls = vec!["https://example.net".into()];
    cfg.tuning.idle = 0;
    assert!(cfg.validate().is_err());
    cfg.tuning.idle = 60;
    cfg.wireproxy = Some("/bin/false".into());
    cfg.exits[0].socks = "bad address".into();
    assert!(cfg.validate().is_err());
    cfg.exits[0].wg_config = Some(f);
    cfg.exits[0].auth_file = None;
    cfg.exits[0].socks = "example.test:1111".into();
    assert!(cfg.validate().is_err());
    cfg.exits[0].socks = "127.0.0.1:1111".into();
    assert!(cfg.validate().is_err());
}

#[tokio::test]
async fn client_disappears_between_handshake_phases() {
    // Limit the server's reply buffer to the method selection, then close
    // the reader while the server is reporting the next result.
    for (frame, secret) in [
        (&b"\x05\x01\x02\x01\x01u\x01p"[..], Some("u:p")),
        (&b"\x05\x01\x00\x05\x03\x00\x01"[..], None),
    ] {
        let (mut client, mut sock) = duplex(2);
        let task = tokio::spawn(async move {
            client.write_all(frame).await.unwrap();
        });
        assert!(handshake(&mut sock, secret).await.is_err());
        task.await.unwrap();
    }
    // A real socket can fail with an I/O error instead of returning EOF.
    struct Reset;
    impl tokio::io::AsyncRead for Reset {
        fn poll_read(
            self: std::pin::Pin<&mut Self>,
            _: &mut std::task::Context<'_>,
            _: &mut tokio::io::ReadBuf<'_>,
        ) -> std::task::Poll<std::io::Result<()>> {
            std::task::Poll::Ready(Err(std::io::ErrorKind::ConnectionReset.into()))
        }
    }
    let mut stream = tokio::io::join((&b"CONNE"[..]).chain(Reset), tokio::io::sink());
    let error = handshake(&mut stream, None).await.err().unwrap();
    assert_eq!(
        error.downcast_ref::<std::io::Error>().unwrap().kind(),
        std::io::ErrorKind::ConnectionReset
    );
}

#[test]
fn client_endpoints() {
    use wirepivot::endpoint::{automatic, valid};
    let v4 = "192.0.2.10".parse().unwrap();
    let v6 = "2001:db8::1".parse().unwrap();
    let wildcard = "0.0.0.0:1080".parse().unwrap();
    let fixed = "127.0.0.1:1080".parse().unwrap();
    assert_eq!(automatic(fixed, &[v4]), Some(fixed));
    assert_eq!(automatic(wildcard, &[v6]), None);
    assert_eq!(
        automatic(wildcard, &[v4, v6]),
        Some("192.0.2.10:1080".parse().unwrap())
    );
    assert_eq!(
        automatic(wildcard, &[v4, "198.51.100.5".parse().unwrap()]),
        None
    );
    assert_eq!(
        automatic("[::]:9999".parse().unwrap(), &[v4, v6]),
        Some("[2001:db8::1]:9999".parse().unwrap())
    );
    for s in [
        "",
        "proxy:1080",
        "proxy-1.example.org:3128",
        "203.0.113.42:1234",
        "[2001:db8::1]:65535",
    ] {
        assert!(valid(s), "{s}");
    }
    for s in [
        "proxy",
        "0.0.0.0:1080",
        "[::]:1080",
        "[ff02::1]:1080",
        "1.2.3.400:1",
        "example:0",
        "a:65536",
        "b:-1",
        "a..c:123",
        "-bad:80",
        "::1:80",
        "user:pass@proxy:1080",
        "socks5://proxy:1080",
        "proxy:1080/path",
        "proxy :1080",
        "*:1080",
    ] {
        assert!(!valid(s), "{s}");
    }
}

#[tokio::test]
async fn retired_exits_drain_then_cut_sessions() {
    use tokio::net::{TcpListener, TcpStream};
    use wirepivot::{
        gateway::Gateway,
        worker::{Backend, Runtime, connector},
    };
    let upstream = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let settings: Settings = toml::from_str(&format!(
        "listen='127.0.0.1:1080'\nprobe_urls=['https://example.net']\nallow_anonymous=true\n[[exits]]\nid='a'\nsocks='{}'",
        upstream.local_addr().unwrap()
    ))
    .unwrap();
    let worker = Arc::new(Backend::prepare(&settings, 0).await.unwrap());
    assert_eq!(worker.key, Backend::key(&settings, 0).unwrap());
    let p = pool(Mode::Failover);
    p.lock().unwrap().workers[0].backend = Some(worker.clone());
    let g = Arc::new(Gateway::new(p.clone(), open()));
    let runtime = Arc::new(Runtime {
        urls: vec![],
        tls: connector(&settings).unwrap(),
        drain: Duration::from_millis(200),
    });
    // A predecessor that has already stopped does not hold back its successor.
    let earlier = Arc::new(Backend::prepare(&settings, 0).await.unwrap());
    earlier.retire();
    tokio::spawn(
        earlier
            .clone()
            .run(p.clone(), vec![], runtime.clone(), g.failed.clone()),
    );
    earlier.stopped().await;
    assert!(earlier.is_stopped() && !worker.is_stopped());
    let life = tokio::spawn(worker.clone().run(
        p.clone(),
        vec![earlier.clone()],
        runtime.clone(),
        g.failed.clone(),
    ));
    let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut c = TcpStream::connect(server.local_addr().unwrap())
        .await
        .unwrap();
    let socket = server.accept().await.unwrap().0;
    let session = tokio::spawn({
        let g = g.clone();
        async move { g.serve(socket).await }
    });
    c.write_all(b"CONNECT 1.1.1.1:443 HTTP/1.1\r\nHost: 1.1.1.1:443\r\n\r\n")
        .await
        .unwrap();
    let mut peer = upstream.accept().await.unwrap().0;
    handshake(&mut peer, None).await.unwrap();
    reply(&mut peer, false, 0).await.unwrap();
    let mut head = [0; 39];
    c.read_exact(&mut head).await.unwrap();
    // The session outlives retirement until the drain window closes.
    let started = tokio::time::Instant::now();
    worker.retire();
    let mut rest = Vec::new();
    c.read_to_end(&mut rest).await.unwrap();
    assert!(started.elapsed() >= Duration::from_millis(150));
    session.await.unwrap().unwrap();
    life.await.unwrap();
    worker.stopped().await;
    assert_eq!(p.lock().unwrap().workers[0].count, 0);
    // Removing the exit from the pool leaves the old lease's count alone.
    let lease = Lease::acquire(&p, None).unwrap();
    p.lock().unwrap().workers[0].backend = None;
    drop(lease);
    assert_eq!(p.lock().unwrap().active, 0);
}

#[tokio::test]
async fn stopped_health_checks_end_the_service() {
    use wirepivot::{
        gateway::Gateway,
        worker::{Backend, Runtime, connector},
    };
    let settings: Settings = toml::from_str(
        "listen='127.0.0.1:1080'\nprobe_urls=['https://example.net']\nallow_anonymous=true\n[[exits]]\nid='a'\nsocks='127.0.0.1:9'",
    )
    .unwrap();
    let worker = Arc::new(Backend::prepare(&settings, 0).await.unwrap());
    let p = pool(Mode::Failover);
    // A poisoned pool makes the health task panic.
    let poison = p.clone();
    let _ = std::thread::spawn(move || {
        let _guard = poison.lock().unwrap();
        panic!("fixture")
    })
    .join();
    let g = Gateway::new(p.clone(), open());
    let runtime = Arc::new(Runtime {
        urls: vec![],
        tls: connector(&settings).unwrap(),
        drain: Duration::ZERO,
    });
    let failed = g.failed.clone();
    tokio::spawn(worker.clone().run(p, vec![], runtime, g.failed.clone()));
    tokio::time::timeout(Duration::from_secs(5), failed.notified())
        .await
        .unwrap();
    worker.retire();
    worker.stopped().await;
}

#[test]
fn reconfigure_keeps_surviving_choice() {
    let p = pool(Mode::Failover);
    p.lock().unwrap().fail(0, 0, "stopped");
    let first = next(&p);
    assert_eq!(first, 1);
    let mut p = p.lock().unwrap();
    let settings: Settings = toml::from_str(
        "listen='127.0.0.1:1080'\nprobe_urls=['https://example.net']\nallow_anonymous=true\n[[exits]]\nid='a'\nsocks='127.0.0.1:9'",
    )
    .unwrap();
    let rt = tokio::runtime::Runtime::new().unwrap();
    for w in p.workers.iter_mut() {
        w.backend = Some(Arc::new(
            rt.block_on(wirepivot::worker::Backend::prepare(&settings, 0))
                .unwrap(),
        ));
    }
    let mut workers = p.workers.clone();
    workers.reverse();
    let mut policy = p.policy.clone();
    policy.order.reverse();
    policy.revision += 1;
    p.reconfigure(workers.clone(), policy.clone());
    assert_eq!(p.workers[p.active()[0]].id, "b");
    // A removed choice is forgotten.
    let keep: Vec<_> = workers.into_iter().filter(|w| w.id != "b").collect();
    policy.order.retain(|id| keep.iter().any(|w| &w.id == id));
    policy.disabled.clear();
    p.reconfigure(keep, policy);
    assert!(p.active().is_empty());
    // Workers that stop are removed without waiting for the failure limit.
    let generation = p.workers[0].generation;
    p.fail(0, generation, "worker stopped");
    assert_eq!(p.state(0), Health::Down);
}

#[tokio::test]
async fn replacements_wait_for_draining_workers() {
    use wirepivot::worker::{Backend, Runtime, connector};
    let settings: Settings = toml::from_str(
        "listen='127.0.0.1:1080'\nprobe_urls=['https://example.net']\nallow_anonymous=true\n[[exits]]\nid='a'\nsocks='127.0.0.1:9'",
    )
    .unwrap();
    let old = Arc::new(Backend::prepare(&settings, 0).await.unwrap());
    let new = Arc::new(Backend::prepare(&settings, 0).await.unwrap());
    let p = pool(Mode::Failover);
    p.lock().unwrap().workers[1].backend = Some(new.clone());
    let runtime = Arc::new(Runtime {
        urls: vec![],
        tls: connector(&settings).unwrap(),
        drain: Duration::from_secs(5),
    });
    let failed = Arc::new(tokio::sync::Notify::new());
    tokio::spawn(
        old.clone()
            .run(p.clone(), vec![], runtime.clone(), failed.clone()),
    );
    // The old worker still carries a stream when it is retired.
    old.enter();
    old.retire();
    tokio::spawn(
        new.clone()
            .run(p.clone(), vec![old.clone()], runtime, failed),
    );
    let checks = || p.lock().unwrap().workers[1].history.len();
    let before = checks();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(checks(), before);
    assert!(!old.is_stopped());
    old.leave();
    old.stopped().await;
    tokio::time::timeout(Duration::from_secs(3), async {
        while checks() == before {
            tokio::time::sleep(Duration::from_millis(20)).await
        }
    })
    .await
    .unwrap();
    new.retire();
    new.stopped().await;
}

fn tuned(ids: &[&str], mode: Mode, tuning: Tuning, backends: bool) -> Shared {
    let order: Vec<String> = ids.iter().map(|s| s.to_string()).collect();
    let settings: Settings = toml::from_str(
        "listen='127.0.0.1:1080'\nprobe_urls=['https://example.net']\nallow_anonymous=true\n[[exits]]\nid='a'\nsocks='127.0.0.1:9'",
    )
    .unwrap();
    let rt = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let workers = order
        .iter()
        .map(|id| {
            let mut w = Worker::new(id.clone(), String::new(), String::new(), false);
            if backends {
                w.backend = Some(Arc::new(
                    rt.block_on(wirepivot::worker::Backend::prepare(&settings, 0))
                        .unwrap(),
                ));
            }
            w
        })
        .collect();
    let policy = Policy {
        revision: 1,
        policy: mode,
        order,
        disabled: vec![],
        tuning,
        pools: vec![],
        rules: vec![],
        default_route: Route::Default,
    };
    Arc::new(Mutex::new(Pool::new(policy, workers)))
}
fn up(p: &Shared, i: usize) {
    let mut p = p.lock().unwrap();
    let generation = p.workers[i].generation;
    p.observe(i, generation, Some(5), "fixture")
}
fn down(p: &Shared, i: usize) {
    let mut p = p.lock().unwrap();
    let generation = p.workers[i].generation;
    p.fail(i, generation, "fixture")
}
fn states(p: &Shared) -> Vec<Health> {
    let p = p.lock().unwrap();
    (0..p.workers.len()).map(|i| p.state(i)).collect()
}

#[test]
fn open_sessions_spread_across_exits() {
    // Long-lived sessions must not stack on one exit.
    for mode in [Mode::RoundRobin, Mode::Random] {
        let p = pool(mode);
        let held: Vec<_> = (0..300)
            .map(|_| Lease::acquire(&p, None).unwrap())
            .collect();
        let counts: Vec<u64> = p.lock().unwrap().workers.iter().map(|w| w.count).collect();
        assert_eq!(counts.iter().sum::<u64>(), 300);
        if mode == Mode::RoundRobin {
            assert_eq!(counts, [100, 100, 100]);
        } else {
            assert!(counts.iter().all(|&n| n >= 60), "{counts:?}");
        }
        drop(held);
    }
    // Failover keeps everything on one exit.
    let p = pool(Mode::Failover);
    let held: Vec<_> = (0..50).map(|_| Lease::acquire(&p, None).unwrap()).collect();
    assert_eq!(p.lock().unwrap().workers[0].count, 50);
    assert!(held.iter().all(|l| l.lifetime.is_none()));
}

#[test]
fn scheduled_sessions_get_their_own_lifetime() {
    let p = pool(Mode::Random);
    assert!(Lease::acquire(&p, None).unwrap().lifetime.is_none());
    {
        let mut p = p.lock().unwrap();
        let t = &mut p.policy.tuning;
        (t.schedule, t.min, t.max) = (true, 600, 2700);
    }
    let lives: Vec<_> = (0..50)
        .map(|_| {
            Lease::acquire(&p, None)
                .unwrap()
                .lifetime
                .unwrap()
                .as_secs()
        })
        .collect();
    assert!(lives.iter().all(|s| (600..=2700).contains(s)));
    assert!(lives.iter().any(|&s| s != lives[0]));
    // The schedule only applies to random.
    p.lock().unwrap().policy.policy = Mode::RoundRobin;
    assert!(Lease::acquire(&p, None).unwrap().lifetime.is_none());
}

#[test]
fn degraded_exits() {
    let p = pool(Mode::Failover);
    assert_eq!(next(&p), 0);
    // One failed probe within the limit is degraded but still routable.
    p.lock().unwrap().observe(0, 0, None, "probe failed");
    assert_eq!(states(&p)[0], Health::Degraded);
    assert_eq!(next(&p), 0);
    // Treating degraded as failed moves failover to the next exit, and it stays there.
    p.lock().unwrap().policy.tuning.degraded = true;
    assert_eq!(next(&p), 1);
    up(&p, 0);
    assert_eq!(states(&p)[0], Health::Ready);
    assert_eq!(next(&p), 1);
    // Slow probes degrade an exit too.
    p.lock().unwrap().policy.tuning.slow = 2;
    assert_eq!(states(&p), [Health::Degraded; 3]);
    // With every exit degraded, a degraded exit is still better than none.
    assert_eq!(next(&p), 1);
    p.lock().unwrap().policy.tuning.slow = 0;
    assert_eq!(states(&p), [Health::Ready; 3]);
    let events = p.lock().unwrap().events.clone();
    assert!(
        events
            .iter()
            .any(|e| e.3 == "Active for failover" && e.2 == "b")
    );
}

#[test]
fn warm_pool_replaces_failed_exits() {
    let tuning = Tuning {
        passes: 1,
        warm: 2,
        ..Default::default()
    };
    let p = tuned(&["a", "b", "c", "d"], Mode::RoundRobin, tuning, true);
    use Health::*;
    assert_eq!(states(&p), [Warming, Warming, Cold, Cold]);
    up(&p, 0);
    up(&p, 1);
    assert_eq!(states(&p), [Ready, Ready, Cold, Cold]);
    // A failed exit stays warm until its replacement is ready.
    down(&p, 0);
    assert_eq!(states(&p), [Down, Ready, Warming, Cold]);
    up(&p, 2);
    assert_eq!(states(&p), [Cold, Ready, Ready, Cold]);
    // Never-failed exits are used before ones that failed earlier.
    down(&p, 1);
    up(&p, 3);
    assert_eq!(states(&p), [Cold, Cold, Ready, Ready]);
    down(&p, 2);
    assert_eq!(states(&p), [Warming, Cold, Down, Ready]);
    // If the failed exit recovers first, an extra that is not serving yet goes cold.
    up(&p, 2);
    assert_eq!(states(&p), [Cold, Cold, Ready, Ready]);
    {
        let p = p.lock().unwrap();
        let warm: Vec<_> = p.workers.iter().map(|w| w.warm).collect();
        assert_eq!(warm, [false, false, true, true]);
        assert!(p.events.iter().any(|e| e.3 == "Cold · replaced"));
    }
    // Degraded exits are replaced when they count as failed.
    {
        let mut p = p.lock().unwrap();
        p.policy.tuning.degraded = true;
        let generation = p.workers[2].generation;
        p.observe(2, generation, None, "probe failed");
    }
    assert_eq!(states(&p), [Warming, Cold, Degraded, Ready]);
    up(&p, 0);
    assert_eq!(states(&p), [Ready, Cold, Cold, Ready]);
    // Disabled exits go cold. A lower limit cools an exit that is not serving yet.
    let mut policy = p.lock().unwrap().policy.clone();
    policy.disabled = vec!["a".into(), "b".into()];
    p.lock().unwrap().install(policy.clone());
    assert_eq!(states(&p), [Disabled, Disabled, Warming, Ready]);
    policy.tuning.warm = 1;
    p.lock().unwrap().install(policy.clone());
    assert_eq!(states(&p), [Disabled, Disabled, Cold, Ready]);
    // With no cold exit left, a failed exit stays and recovers in place.
    down(&p, 3);
    assert_eq!(states(&p)[2..], [Warming, Down]);
    down(&p, 2);
    assert_eq!(states(&p)[2..], [Down, Down]);
    // No limit keeps every exit warm.
    policy.tuning.warm = 0;
    policy.disabled.clear();
    p.lock().unwrap().install(policy.clone());
    assert!(p.lock().unwrap().workers.iter().all(|w| w.warm));
    // Disabling a warm exit cools it.
    policy.tuning.warm = 2;
    policy.disabled = vec!["a".into()];
    p.lock().unwrap().install(policy);
    assert_eq!(states(&p)[0], Disabled);
    assert!(!p.lock().unwrap().workers[0].warm);
}

#[test]
fn state_saved_by_older_releases_loads() {
    use std::io::Write;
    // The shape a deployment running random_time saved before this release.
    let mut file = tempfile::NamedTempFile::new().unwrap();
    file.write_all(br#"{"revision":11,"policy":"random_time","tuning":{"min":15,"max":45,"interval":15,"timeout":5,"passes":2,"hold":10,"total":4096,"limit":1024,"budget":4,"idle":300},"order":["a","b"],"disabled":[]}"#).unwrap();
    let saved = wirepivot::inventory::Saved::load(file.path())
        .unwrap()
        .unwrap();
    let t = &saved.policy.tuning;
    assert_eq!(saved.policy.policy, Mode::Random);
    assert_eq!(
        (t.schedule, t.min, t.max, t.failures, t.warm),
        (false, 15, 45, 2, 0)
    );
}

async fn probed(rx: &mut tokio::sync::mpsc::UnboundedReceiver<()>, wait: u64) -> bool {
    while rx.try_recv().is_ok() {}
    tokio::time::timeout(Duration::from_millis(wait), rx.recv())
        .await
        .is_ok()
}
#[tokio::test]
async fn cold_backends_stop_and_restart_their_checks() {
    use tokio::{net::TcpListener, sync::mpsc};
    use wirepivot::worker::{Backend, Runtime, connector};
    // Each probe opens a connection to the exit's SOCKS address, so accepts count probes.
    let mut probes = vec![];
    let mut exits = String::new();
    for id in ["a", "b"] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        exits += &format!(
            "[[exits]]\nid='{id}'\nsocks='{}'\n",
            listener.local_addr().unwrap()
        );
        let (tx, rx) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                drop(socket);
                let _ = tx.send(());
            }
        });
        probes.push(rx);
    }
    let settings: Settings = toml::from_str(&format!(
        "listen='127.0.0.1:1080'\nprobe_urls=['https://example.net']\nallow_anonymous=true\n{exits}"
    ))
    .unwrap();
    let a = Arc::new(Backend::prepare(&settings, 0).await.unwrap());
    let b = Arc::new(Backend::prepare(&settings, 1).await.unwrap());
    let runtime = Arc::new(Runtime {
        urls: vec![probe("https://example.net").unwrap()],
        tls: connector(&settings).unwrap(),
        drain: Duration::from_millis(100),
    });
    // These backends belong to no pool, so their results change nothing else.
    let p = pool(Mode::Failover);
    let failed = Arc::new(tokio::sync::Notify::new());
    b.heat(false);
    for w in [&a, &b] {
        tokio::spawn(
            w.clone()
                .run(p.clone(), vec![], runtime.clone(), failed.clone()),
        );
    }
    let (mut pa, mut pb) = (probes.remove(0), probes.remove(0));
    let quiet = Duration::from_millis(300);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(pa.try_recv().is_ok());
    b.wake.notify_one();
    assert!(!probed(&mut pb, 300).await);
    // Cooling waits for open sessions, then stops the checks. Warming restarts them.
    let closed = a.cut();
    tokio::pin!(closed);
    a.enter();
    // Warming again within the drain window keeps the worker and its session.
    a.heat(false);
    tokio::time::sleep(Duration::from_millis(20)).await;
    a.heat(true);
    assert!(
        tokio::time::timeout(Duration::from_millis(300), &mut closed)
            .await
            .is_err()
    );
    a.heat(false);
    b.heat(true);
    assert!(probed(&mut pb, 2000).await);
    // A session still open when the drain window ends is told to close.
    tokio::time::timeout(Duration::from_secs(2), closed)
        .await
        .unwrap();
    a.leave();
    tokio::time::sleep(quiet).await;
    a.wake.notify_one();
    assert!(!probed(&mut pa, 300).await);
    a.heat(true);
    assert!(probed(&mut pa, 2000).await);
    // Retirement ends a backend whether it is cold or still draining.
    b.heat(false);
    b.retire();
    b.stopped().await;
    a.enter();
    a.heat(false);
    a.retire();
    a.leave();
    a.stopped().await;
}

#[tokio::test]
async fn scheduled_sessions_are_closed() {
    use tokio::net::{TcpListener, TcpStream};
    use wirepivot::{gateway::Gateway, worker::Backend};
    let upstream = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let settings: Settings = toml::from_str(&format!(
        "listen='127.0.0.1:1080'\nprobe_urls=['https://example.net']\nallow_anonymous=true\n[[exits]]\nid='a'\nsocks='{}'",
        upstream.local_addr().unwrap()
    ))
    .unwrap();
    let worker = Arc::new(Backend::prepare(&settings, 0).await.unwrap());
    let p = pool(Mode::Random);
    {
        let mut p = p.lock().unwrap();
        p.policy.disabled = vec!["b".into(), "c".into()];
        p.workers[0].backend = Some(worker);
        let t = &mut p.policy.tuning;
        (t.schedule, t.min, t.max) = (true, 1, 1);
    }
    let g = Arc::new(Gateway::new(p.clone(), open()));
    let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut c = TcpStream::connect(server.local_addr().unwrap())
        .await
        .unwrap();
    let socket = server.accept().await.unwrap().0;
    let session = tokio::spawn(async move { g.serve(socket).await });
    c.write_all(b"CONNECT 1.1.1.1:443 HTTP/1.1\r\nHost: 1.1.1.1:443\r\n\r\n")
        .await
        .unwrap();
    let mut peer = upstream.accept().await.unwrap().0;
    handshake(&mut peer, None).await.unwrap();
    reply(&mut peer, false, 0).await.unwrap();
    let started = tokio::time::Instant::now();
    let mut rest = Vec::new();
    c.read_to_end(&mut rest).await.unwrap();
    assert!(started.elapsed() >= Duration::from_millis(900));
    session.await.unwrap().unwrap();
}

#[test]
fn durations_and_older_settings() {
    for (text, secs) in [
        ("45", 45),
        ("45s", 45),
        ("10m", 600),
        ("1h30m", 5400),
        ("2h", 7200),
        ("1d", 86400),
        (" 1m5s ", 65),
    ] {
        assert_eq!(parse_duration(text), Some(secs), "{text}");
    }
    for text in [
        "",
        "m",
        "10x",
        "5m1h",
        "1m1m",
        "10m5",
        "99999999999999999999d",
    ] {
        assert_eq!(parse_duration(text), None, "{text}");
    }
    let base = "listen='127.0.0.1:1080'\nprobe_urls=['https://example.net']\nallow_anonymous=true\nexits=[{id='a',socks='127.0.0.1:9'}]\n";
    let c: Settings = toml::from_str(&format!(
        "{base}policy='random'\n[tuning]\nschedule=true\nmin='10m'\nmax=2700\nwarm=1\nslow=800\ndegraded=true"
    ))
    .unwrap();
    let t = c.validate().unwrap().tuning;
    assert_eq!(
        (t.schedule, t.min, t.max, t.warm, t.slow, t.degraded),
        (true, 600, 2700, 1, 800, true)
    );
    assert!(toml::from_str::<Settings>(&format!("{base}[tuning]\nmin='soon'")).is_err());
    // Older releases saved random_time and a failback delay. They load as random, unscheduled.
    let c: Settings = toml::from_str(&format!(
        "{base}policy='random_time'\n[tuning]\nmin=15\nmax=45\nhold=10"
    ))
    .unwrap();
    let policy = c.validate().unwrap();
    assert_eq!(
        (policy.policy, policy.tuning.schedule),
        (Mode::Random, false)
    );
    let json = serde_json::to_value(&policy).unwrap();
    assert_eq!(json["policy"], "random");
    assert!(json["tuning"].get("hold").is_none());
    for bad in ["warm=129", "slow=60001", "max=604801"] {
        let c: Settings = toml::from_str(&format!("{base}[tuning]\n{bad}")).unwrap();
        assert!(c.validate().is_err(), "{bad}");
    }
}

fn target(host: &str, port: u16) -> Target {
    Target {
        host: host.into(),
        port,
    }
}
fn rule(name: &str, hosts: &[&str], to: Route) -> Rule {
    Rule {
        name: name.into(),
        off: false,
        hosts: hosts.iter().map(|s| s.to_string()).collect(),
        ports: vec![],
        clients: vec![],
        countries: vec![],
        to,
        fallback: false,
    }
}
fn pool_def(name: &str, policy: Mode, exits: &[&str]) -> PoolDef {
    PoolDef {
        name: name.into(),
        policy,
        rotation: Rotation {
            passes: 1,
            ..Default::default()
        },
        probes: vec![],
        exits: exits.iter().map(|s| s.to_string()).collect(),
    }
}
#[test]
fn rule_patterns() {
    use wirepivot::rules::{Matcher, Probe, probe as check};
    let mut r = rule(
        "r",
        &["Example.com", "*.onion", "203.0.113.0/24", "2001:db8::1"],
        Route::Block,
    );
    let m = Matcher::new(&r).unwrap();
    let client = Some("10.0.0.1".parse().unwrap());
    for (host, hit) in [
        ("example.com", true),
        ("example.com.", true),
        ("www.example.com", false),
        ("abc.onion", true),
        ("onion", false),
        ("203.0.113.9", true),
        ("::ffff:203.0.113.9", true),
        ("2001:db8::1", true),
        ("198.51.100.1", false),
    ] {
        assert_eq!(m.matches(&target(host, 443), client), hit, "{host}");
    }
    r.ports = vec!["443".into(), "9100-9199".into()];
    r.clients = vec!["10.0.0.0/8".into()];
    let m = Matcher::new(&r).unwrap();
    assert!(m.matches(&target("example.com", 9150), client));
    assert!(!m.matches(&target("example.com", 80), client));
    assert!(!m.matches(&target("example.com", 443), None));
    assert!(!m.matches(
        &target("example.com", 443),
        Some("192.0.2.1".parse().unwrap())
    ));
    // Empty conditions match everything.
    assert!(
        Matcher::new(&rule("any", &[], Route::Block))
            .unwrap()
            .matches(&target("x", 1), None)
    );
    for bad in [
        ("hosts", "bad host"),
        ("hosts", "*."),
        ("ports", "0"),
        ("ports", "90-80"),
        ("ports", "x"),
        ("clients", "nope"),
        ("countries", "NL"),
        ("countries", "nld"),
    ] {
        let mut r = rule("r", &[], Route::Block);
        match bad.0 {
            "hosts" => r.hosts = vec![bad.1.into()],
            "ports" => r.ports = vec![bad.1.into()],
            "clients" => r.clients = vec![bad.1.into()],
            _ => r.countries = vec![bad.1.into()],
        }
        assert!(Matcher::new(&r).is_err(), "{bad:?}");
    }
    assert!(matches!(check("https://example.org/"), Ok(Probe::Https(_))));
    assert!(
        matches!(check("stats.i2p:80"), Ok(Probe::Connect(t)) if t.host == "stats.i2p" && t.port == 80)
    );
    assert!(matches!(check("[fd00::1]:80"), Ok(Probe::Connect(t)) if t.host == "fd00::1"));
    for bad in ["stats.i2p", "u@host:80", "host:0", "https://", ":80"] {
        assert!(check(bad).is_err(), "{bad}");
    }
}
fn routed() -> Policy {
    Policy {
        revision: 1,
        policy: Mode::RoundRobin,
        order: ["a", "b", "c", "d"].map(String::from).to_vec(),
        disabled: vec![],
        tuning: Tuning {
            passes: 1,
            ..Default::default()
        },
        pools: vec![
            pool_def("Clear", Mode::RoundRobin, &["a", "b"]),
            pool_def("Tor", Mode::Failover, &["c", "d"]),
        ],
        rules: vec![
            rule("Onion", &["*.onion"], Route::Pool("Tor".into())),
            rule("Bad", &["*.bad"], Route::Block),
            Rule {
                fallback: true,
                ..rule("Pin", &["pin.example"], Route::Exit("b".into()))
            },
            rule("Strict", &["strict.example"], Route::Exit("b".into())),
            Rule {
                countries: vec!["de".into()],
                ..rule("German", &["de.example"], Route::Pool("Tor".into()))
            },
            rule("Skip", &["skip.example"], Route::Default),
            Rule {
                off: true,
                ..rule("Off", &[], Route::Block)
            },
        ],
        default_route: Route::Pool("Clear".into()),
    }
}
#[test]
fn routing_policies_are_checked() {
    let ids = ["a", "b", "c", "d"].map(String::from).to_vec();
    routed().validate(&ids).unwrap();
    type Change = fn(&mut Policy);
    let broken: Vec<(&str, Change)> = vec![
        ("duplicate pool", |p| p.pools[1].name = "Clear".into()),
        ("blank pool name", |p| p.pools[1].name = " Tor".into()),
        ("exit in two pools", |p| p.pools[1].exits.push("a".into())),
        ("exit in no pool", |p| {
            p.pools[1].exits.pop();
        }),
        ("unknown member", |p| p.pools[1].exits.push("zz".into())),
        ("too many pools", |p| {
            p.pools
                .extend((0..31).map(|i| pool_def(&format!("p{i}"), Mode::Random, &[])))
        }),
        ("bad pool probe", |p| {
            p.pools[0].probes = vec!["nope".into()]
        }),
        ("too many pool probes", |p| {
            p.pools[0].probes = vec!["h:1".into(); 9]
        }),
        ("bad pool range", |p| p.pools[0].rotation.min = 0),
        ("all exits with pools", |p| p.default_route = Route::Default),
        ("default to one exit", |p| {
            p.default_route = Route::Exit("a".into())
        }),
        ("default to missing pool", |p| {
            p.default_route = Route::Pool("Nope".into())
        }),
        ("unknown rule pool", |p| {
            p.rules[0].to = Route::Pool("Nope".into())
        }),
        ("unknown rule exit", |p| {
            p.rules[2].to = Route::Exit("zz".into())
        }),
        ("country on an exit", |p| {
            p.rules[2].countries = vec!["de".into()]
        }),
        ("blocked fallback", |p| p.rules[1].fallback = true),
        ("bad rule name", |p| p.rules[0].name = String::new()),
        ("bad pattern", |p| p.rules[0].hosts = vec!["a b".into()]),
        ("too many patterns", |p| {
            p.rules[0].ports = vec!["1".into(); 17]
        }),
        ("too many rules", |p| {
            p.rules = vec![rule("r", &[], Route::Block); 65]
        }),
    ];
    for (name, change) in broken {
        let mut p = routed();
        change(&mut p);
        assert!(p.validate(&ids).is_err(), "{name}");
    }
    // Without pools only every exit can be the default route, and Block is refused.
    let mut p = routed();
    p.pools.clear();
    p.rules.clear();
    p.default_route = Route::Block;
    assert!(p.validate(&ids).is_err());
    p.default_route = Route::Default;
    p.validate(&ids).unwrap();
    // Older state has none of these fields and loads with no pools or rules.
    let p: Policy = serde_json::from_str(
        r#"{"revision":1,"policy":"failover","tuning":{},"order":[],"disabled":[]}"#,
    )
    .unwrap();
    assert!(p.pools.is_empty() && p.rules.is_empty() && p.default_route == Route::Default);
    // Startup configuration takes the same settings.
    let c: Settings = toml::from_str("listen='127.0.0.1:1080'\nallow_anonymous=true\nprobe_urls=['https://example.org/']\ndefault_route={pool='Tor'}\n[[exits]]\nid='t'\nsocks='127.0.0.1:9050'\n[[pools]]\nname='Tor'\nexits=['t']\nprobes=['example.onion:80']\n[pools.rotation]\nmin='1m'\nmax='2m'\n[[rules]]\nname='Onions'\nhosts=['*.onion']\nto={pool='Tor'}\n[[rules]]\nname='Bad'\nto='block'").unwrap();
    let p = c.validate().unwrap();
    assert_eq!(
        (p.pools[0].rotation.min, p.rules[1].to.clone()),
        (60, Route::Block)
    );
}
fn live(policy: Policy, countries: &[&str]) -> Pool {
    let workers = policy
        .order
        .iter()
        .zip(countries)
        .map(|(id, cc)| Worker::new(id.clone(), String::new(), cc.to_string(), false))
        .collect();
    let mut p = Pool::new(policy, workers);
    for i in 0..p.workers.len() {
        p.observe(i, 0, Some(3), "fixture")
    }
    p
}
#[tokio::test]
async fn rules_choose_a_pool_or_an_exit() {
    let shared = Arc::new(Mutex::new(live(routed(), &["nl", "nl", "NL", "DE"])));
    let take = |host: &str| {
        let way = shared.lock().unwrap().decide(&target(host, 443), None)?;
        Lease::take(&shared, None, &way).map(|l| l.index)
    };
    // The default route rotates inside its pool only.
    assert_eq!(
        (take("x.org"), take("x.org"), take("x.org")),
        (Some(0), Some(1), Some(0))
    );
    // A failover pool keeps its own active exit.
    assert_eq!((take("a.onion"), take("b.onion")), (Some(2), Some(2)));
    assert_eq!(take("x.bad"), None);
    assert_eq!(take("pin.example"), Some(1));
    // A country filter borrows an exit without moving the pool's active one.
    assert_eq!(take("de.example"), Some(3));
    assert_eq!(take("a.onion"), Some(2));
    // Default skips later rules, and an off rule never matches.
    assert_eq!(take("skip.example"), Some(1));
    {
        let p = shared.lock().unwrap();
        assert_eq!(p.hits, vec![3, 1, 1, 0, 1, 1, 0, 3]);
        assert_eq!(p.workers[p.active()[0]].id, "c");
    }
    // A pinned exit that is down refuses, unless the rule falls back to the default route.
    {
        let mut p = shared.lock().unwrap();
        let generation = p.workers[1].generation;
        p.fail(1, generation, "stopped");
    }
    assert_eq!(take("strict.example"), None);
    assert_eq!(take("pin.example"), Some(0));
    // A down failover exit hands over inside its pool.
    {
        let mut p = shared.lock().unwrap();
        let generation = p.workers[2].generation;
        p.fail(2, generation, "stopped");
    }
    assert_eq!(take("a.onion"), Some(3));
    // Blocking everything else still lets rules through.
    let mut policy = routed();
    policy.default_route = Route::Block;
    let mut p = live(policy, &["nl", "nl", "nl", "de"]);
    assert!(p.decide(&target("x.org", 1), None).is_none());
    assert!(p.decide(&target("a.onion", 1), None).is_some());
    assert!(p.route(&Route::Default).is_none());
    let shared = Arc::new(Mutex::new(p));
    assert!(Lease::acquire(&shared, None).is_none());
}
#[test]
fn pools_have_their_own_rotation_and_health() {
    let mut policy = routed();
    policy.pools[0].policy = Mode::Random;
    policy.pools[0].rotation.schedule = true;
    policy.pools[0].rotation.slow = 2;
    policy.pools[1].rotation.passes = 3;
    let p = live(policy, &["nl"; 4]);
    // Clear marks 3 ms as slow, and Tor needs three passes.
    assert_eq!(p.state(0), Health::Degraded);
    assert_eq!(p.state(2), Health::Recovering);
    assert!(p.probes(0).is_none());
    let way = p.route(&Route::Pool("Clear".into())).unwrap();
    assert!(p.lifetime(0, &way).is_some());
    let pinned = p.route(&Route::Exit("a".into())).unwrap();
    assert!(p.lifetime(0, &pinned).is_none());
    let way = p.route(&Route::Pool("Tor".into())).unwrap();
    assert!(p.lifetime(2, &way).is_none());
    // Random never repeats the last exit while another is eligible.
    let shared = Arc::new(Mutex::new(p));
    let way = shared
        .lock()
        .unwrap()
        .route(&Route::Pool("Clear".into()))
        .unwrap();
    let mut last = None;
    for _ in 0..50 {
        let i = Lease::take(&shared, None, &way).unwrap().index;
        assert_ne!(Some(i), last);
        last = Some(i);
    }
    // A pool's own probes replace the gateway's.
    let mut policy = routed();
    policy.pools[1].probes = vec!["stats.i2p:80".into()];
    let p = live(policy, &["nl"; 4]);
    assert!(p.probes(2).is_some() && p.probes(0).is_none());
}
#[test]
fn warm_limits_apply_per_pool() {
    let mut policy = routed();
    policy.rules.retain(|r| r.name == "Onion");
    policy.pools[0].rotation.warm = 1;
    policy.pools[1].rotation.warm = 1;
    let mut p = live(policy.clone(), &["nl"; 4]);
    let warm = |p: &Pool| p.workers.iter().map(|w| w.warm).collect::<Vec<_>>();
    assert_eq!(warm(&p), [true, false, true, false]);
    // A rule that names an exit keeps it warm, unless it is disabled.
    policy.revision += 1;
    policy.rules.push(rule("Pin", &[], Route::Exit("b".into())));
    p.install(policy.clone());
    assert_eq!(warm(&p), [true, true, true, false]);
    policy.disabled.push("b".into());
    p.install(policy.clone());
    assert_eq!(warm(&p), [true, false, true, false]);
    // Hit counts survive revisions that keep the rules.
    p.decide(&target("a.onion", 1), None);
    policy.disabled.clear();
    p.install(policy.clone());
    assert_eq!(p.hits[0], 1);
    policy.rules.pop();
    p.install(policy);
    assert_eq!(p.hits, vec![0, 0]);
}
#[test]
fn pools_keep_their_place_across_edits() {
    let shared = Arc::new(Mutex::new(live(routed(), &["nl"; 4])));
    let way = shared
        .lock()
        .unwrap()
        .route(&Route::Pool("Tor".into()))
        .unwrap();
    assert_eq!(Lease::take(&shared, None, &way).unwrap().index, 2);
    let mut p = shared.lock().unwrap();
    let settings: Settings = toml::from_str(
        "listen='127.0.0.1:1080'\nprobe_urls=['https://example.net']\nallow_anonymous=true\n[[exits]]\nid='a'\nsocks='127.0.0.1:9'",
    )
    .unwrap();
    let rt = tokio::runtime::Runtime::new().unwrap();
    for w in p.workers.iter_mut() {
        w.backend = Some(Arc::new(
            rt.block_on(wirepivot::worker::Backend::prepare(&settings, 0))
                .unwrap(),
        ));
    }
    let mut workers = p.workers.clone();
    workers.reverse();
    let mut policy = p.policy.clone();
    policy.revision += 1;
    p.reconfigure(workers, policy.clone());
    assert_eq!(p.workers[p.active()[0]].id, "c");
    // A changed strategy starts without an active exit, and a renamed pool starts fresh.
    policy.pools[1].policy = Mode::RoundRobin;
    p.install(policy.clone());
    assert!(p.active().is_empty());
    policy.pools[1].policy = Mode::Failover;
    p.install(policy.clone());
    drop(p);
    assert_eq!(Lease::take(&shared, None, &way).unwrap().index, 1);
    let mut p = shared.lock().unwrap();
    policy.pools[1].name = "Onion".into();
    policy.rules.clear();
    let workers = p.workers.clone();
    p.reconfigure(workers, policy.clone());
    assert!(p.active().is_empty());
    policy.pools[1].name = "Hidden".into();
    p.install(policy);
    assert_eq!(p.groups[1].name, "Hidden");
}
#[tokio::test]
async fn new_exits_join_a_pool() {
    use wirepivot::inventory::{Inventory, Saved};
    let settings = |exits: &[&str]| -> Settings {
        let mut text =
            "listen='127.0.0.1:1080'\nprobe_urls=['https://example.net']\nallow_anonymous=true\n"
                .to_string();
        for (n, id) in exits.iter().enumerate() {
            text += &format!("[[exits]]\nid='{id}'\nsocks='127.0.0.1:{}'\n", 20000 + n);
        }
        toml::from_str(&text).unwrap()
    };
    let mut policy = routed();
    policy.rules.clear();
    let saved = |policy: &Policy| Saved {
        policy: policy.clone(),
        client_endpoint: String::new(),
        web_exits: vec![],
        client_labels: vec![],
    };
    // A removed exit leaves its pool, and a new one joins the default route's pool.
    let (inv, plan) =
        Inventory::prepare(settings(&["a", "c", "d", "e"]), Some(saved(&policy)), None)
            .await
            .unwrap();
    assert_eq!(plan.policy.pools[0].exits, ["a", "e"]);
    drop(inv);
    // When everything else is blocked, it joins the first pool.
    policy.default_route = Route::Block;
    let (_, plan) = Inventory::prepare(
        settings(&["a", "b", "c", "d", "f"]),
        Some(saved(&policy)),
        None,
    )
    .await
    .unwrap();
    assert_eq!(plan.policy.pools[0].exits, ["a", "b", "f"]);
}
#[tokio::test]
async fn pools_probe_with_their_own_targets() {
    use tokio::net::TcpListener;
    use wirepivot::worker::{Backend, Runtime, connector};
    // A SOCKS exit that accepts the first CONNECT and refuses the rest.
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let mut code = 0;
        while let Ok((mut s, _)) = listener.accept().await {
            let mut greeting = [0; 3];
            if s.read_exact(&mut greeting).await.is_err() {
                continue;
            }
            s.write_all(&[5, 0]).await.unwrap();
            let mut cmd = [0; 4];
            s.read_exact(&mut cmd).await.unwrap();
            let mut rest = vec![0; s.read_u8().await.unwrap() as usize + 2];
            s.read_exact(&mut rest).await.unwrap();
            s.write_all(&[5, code, 0, 1, 0, 0, 0, 0, 0, 0])
                .await
                .unwrap();
            code = 5;
        }
    });
    let settings: Settings = toml::from_str(&format!(
        "listen='127.0.0.1:1080'\nprobe_urls=['https://example.net']\nallow_anonymous=true\n[[exits]]\nid='i2p'\nsocks='{addr}'"
    ))
    .unwrap();
    let backend = Arc::new(Backend::prepare(&settings, 0).await.unwrap());
    let mut def = pool_def("I2P", Mode::Failover, &["i2p"]);
    def.probes = vec!["stats.i2p:80".into()];
    def.rotation.interval = 1;
    def.rotation.timeout = 0;
    def.rotation.failures = 1;
    def.rotation.timeout = 1;
    def.rotation.interval = 2;
    let policy = Policy {
        revision: 1,
        policy: Mode::RoundRobin,
        order: vec!["i2p".into()],
        disabled: vec![],
        tuning: Tuning::default(),
        pools: vec![def],
        rules: vec![],
        default_route: Route::Pool("I2P".into()),
    };
    let mut w = Worker::new("i2p".into(), String::new(), String::new(), false);
    w.backend = Some(backend.clone());
    let p = Arc::new(Mutex::new(Pool::new(policy, vec![w])));
    let runtime = Arc::new(Runtime {
        urls: vec![probe("https://example.net").unwrap()],
        tls: connector(&settings).unwrap(),
        drain: Duration::from_millis(100),
    });
    let failed = Arc::new(tokio::sync::Notify::new());
    tokio::spawn(backend.clone().run(p.clone(), vec![], runtime, failed));
    let events = || {
        p.lock()
            .unwrap()
            .events
            .iter()
            .map(|e| e.3.clone())
            .collect::<Vec<_>>()
    };
    for _ in 0..100 {
        if events().iter().any(|e| e.contains("Pool probe failed")) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
        backend.wake.notify_one();
    }
    let seen = events();
    assert!(
        seen.iter().any(|e| e == "Ready · Pool probe passed"),
        "{seen:?}"
    );
    assert!(
        seen.iter().any(|e| e.contains("Pool probe failed")),
        "{seen:?}"
    );
    backend.retire();
    backend.stopped().await;
}
#[tokio::test]
async fn blocked_destinations_are_refused() {
    use tokio::net::{TcpListener, TcpStream};
    use wirepivot::gateway::Gateway;
    let mut policy = routed();
    policy.rules = vec![rule("Bad", &["*.bad"], Route::Block)];
    let p = Arc::new(Mutex::new(live(policy, &["nl"; 4])));
    let svc = Gateway::new(
        p.clone(),
        Access {
            domains: true,
            ..open()
        },
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut c = TcpStream::connect(listener.local_addr().unwrap())
        .await
        .unwrap();
    let (s, _) = listener.accept().await.unwrap();
    c.write_all(b"CONNECT x.bad:80 HTTP/1.1\r\nHost: x.bad:80\r\n\r\n")
        .await
        .unwrap();
    svc.serve(s).await.unwrap();
    let mut r = String::new();
    c.read_to_string(&mut r).await.unwrap();
    assert!(r.starts_with("HTTP/1.1 403"));
    assert_eq!(p.lock().unwrap().hits, vec![1, 0]);
    let seen = svc.clients.list(&[]);
    assert_eq!((seen[0].blocked, seen[0].sessions), (1, 0));
    assert_eq!(seen[0].route, "Bad");
}

#[test]
fn clients_are_listed_active_first_with_their_labels() {
    use std::net::IpAddr;
    use wirepivot::clients::*;
    let ip = |s: &str| s.parse::<IpAddr>().unwrap();
    let c = Clients::default();
    let gone = c.visit(ip("10.0.0.1"), String::new());
    drop(gone);
    // An IPv4-mapped address is the same client as the plain one.
    let open = c.visit(ip("::ffff:10.0.0.2"), "Tor".into());
    let labels = relabel(vec![], ip("10.0.0.2"), "laptop").unwrap();
    let labels = relabel(labels, ip("10.0.0.9"), "phone").unwrap();
    let list = c.list(&labels);
    let row = |i: usize| (list[i].address, list[i].name.as_str(), list[i].sessions);
    assert_eq!(row(0), (ip("10.0.0.2"), "laptop", 1));
    assert_eq!(row(1), (ip("10.0.0.1"), "", 0));
    // Labelled but not seen since the gateway started.
    assert_eq!(row(2), (ip("10.0.0.9"), "phone", 0));
    assert_eq!((list[2].connections, list[2].last), (0, 0));
    drop(open);
    // Renaming keeps one label per address, and an empty name removes it.
    let labels = relabel(labels, ip("10.0.0.2"), "desk").unwrap();
    assert_eq!(labels.len(), 2);
    let labels = relabel(labels, ip("10.0.0.9"), "").unwrap();
    assert_eq!(labels.len(), 1);
    for bad in ["desk", " pad", "", &"x".repeat(33), "a\u{7}"] {
        if !bad.is_empty() {
            assert!(
                relabel(labels.clone(), ip("10.0.0.3"), bad).is_err(),
                "{bad}"
            );
        }
    }
    let many: Vec<_> = (0..MAX_LABELS)
        .map(|i| Label {
            address: IpAddr::from([10, 1, (i / 256) as u8, i as u8]),
            name: format!("c{i}"),
        })
        .collect();
    assert!(check(&many).is_ok());
    assert!(relabel(many, ip("10.9.9.9"), "one more").is_err());
    let mapped = Label {
        address: ip("::ffff:10.0.0.2"),
        name: "x".into(),
    };
    assert!(check(&[mapped]).is_err());
}

#[test]
fn idle_clients_are_forgotten_beyond_the_limit() {
    use std::net::IpAddr;
    use wirepivot::clients::*;
    let c = Clients::default();
    let first = c.visit(IpAddr::from([10, 0, 0, 0]), String::new());
    for i in 1..KEEP {
        c.visit(
            IpAddr::from([10, 0, (i / 256) as u8, i as u8]),
            String::new(),
        );
    }
    assert_eq!(c.list(&[]).len(), KEEP);
    // A new client replaces an idle one. A client with an open session stays.
    let _new = c.visit(IpAddr::from([10, 9, 0, 0]), String::new());
    let list = c.list(&[]);
    assert_eq!(list.len(), KEEP);
    assert!(
        list.iter()
            .any(|l| l.address == IpAddr::from([10, 0, 0, 0]))
    );
    drop(first);
}

#[test]
fn client_labels_are_saved_and_checked() {
    use std::io::Write;
    let mut file = tempfile::NamedTempFile::new().unwrap();
    let base = r#"{"revision":3,"policy":"round_robin","tuning":{},"order":["a"],"disabled":[]"#;
    file.write_all(
        format!(r#"{base},"client_labels":[{{"address":"10.0.0.2","name":"laptop"}}]}}"#)
            .as_bytes(),
    )
    .unwrap();
    let saved = wirepivot::inventory::Saved::load(file.path())
        .unwrap()
        .unwrap();
    assert_eq!(saved.client_labels[0].name, "laptop");
    let text = serde_json::to_string(&saved).unwrap();
    assert!(text.contains("client_labels"));
    let mut file = tempfile::NamedTempFile::new().unwrap();
    file.write_all(
        format!(r#"{base},"client_labels":[{{"address":"10.0.0.2","name":""}}]}}"#).as_bytes(),
    )
    .unwrap();
    assert!(wirepivot::inventory::Saved::load(file.path()).is_err());
    // Without labels the field is left out, so older releases still load the state.
    let mut file = tempfile::NamedTempFile::new().unwrap();
    file.write_all(format!("{base}}}").as_bytes()).unwrap();
    let saved = wirepivot::inventory::Saved::load(file.path())
        .unwrap()
        .unwrap();
    assert!(
        !serde_json::to_string(&saved)
            .unwrap()
            .contains("client_labels")
    );
}

#[test]
fn mullvad_profiles_reuse_one_device_key() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    use wirepivot::mullvad::*;
    let (secret, public) = keypair();
    let seed = STANDARD.decode(&secret).unwrap();
    let derived =
        aws_lc_rs::agreement::PrivateKey::from_private_key(&aws_lc_rs::agreement::X25519, &seed)
            .unwrap()
            .compute_public_key()
            .unwrap();
    assert_eq!(STANDARD.encode(derived.as_ref()), public);
    assert_ne!(keypair().0, secret);
    let device = Device {
        key: secret.clone(),
        address: "10.64.0.2/32,fc00:bbbb:bbbb:bb01::2/128".into(),
    };
    let peer = STANDARD.encode([7; 32]);
    let text = device.profile(&peer, "192.0.2.7").unwrap();
    assert!(text.contains("DNS = 10.64.0.1\n") && text.contains("Endpoint = 192.0.2.7:51820\n"));
    assert!(device.profile("short", "192.0.2.7").is_err());
    assert!(device.profile(&peer, "2001:db8::1").is_err());
    let again = Device::from_profile(&text).unwrap();
    assert_eq!((again.key, again.address), (secret.clone(), device.address));
    // Only profiles that resolve through Mullvad's DNS count as Mullvad devices.
    assert!(Device::from_profile(&text.replace("10.64.0.1", "10.88.0.1")).is_none());
    assert!(Device::from_profile(&text.replace("Address", "# Address")).is_none());
    assert!(Device::from_profile("[Peer]\nDNS = 10.64.0.1").is_none());
    assert!(Device::from_profile(&text.replace("DNS", "MTU = 1280\nDNS")).is_some());
    // A key typed into the console: tidied, and nothing that could add a line.
    let own = Device::given(&secret, " 10.64.0.9/32 , fc00:bbbb:bbbb:bb01::9/128").unwrap();
    assert_eq!(own.address, "10.64.0.9/32,fc00:bbbb:bbbb:bb01::9/128");
    assert!(Device::given(&secret, "10.64.0.9/32").is_some());
    for (key, address) in [
        ("short", "10.64.0.9/32"),
        (&*format!("{secret}\nDNS = 1.1.1.1"), "10.64.0.9/32"),
        (&*secret, "fc00:bbbb:bbbb:bb01::9/128"),
        (&*secret, "10.64.0.9"),
        (&*secret, "10.64.0.9/32\nDNS = 1.1.1.1"),
        (&*secret, "10.64.0.9/32,"),
        (&*secret, ""),
    ] {
        assert!(Device::given(key, address).is_none(), "{address}");
    }
}

#[test]
fn mullvad_inputs_are_checked() {
    use axum::http::StatusCode;
    use serde_json::json;
    use wirepivot::mullvad::*;
    assert_eq!(number("1234567890123456"), Ok("1234567890123456"));
    for bad in ["1234 5678 9012 3456", "123456789012345", "123456789012345a"] {
        assert_eq!(number(bad), Err(StatusCode::BAD_REQUEST));
    }
    assert!(network("10.64.0.2/32", false) && network("fc00::2/128", true));
    assert!(!network("fc00::2/128", false) && !network("10.64.0.2", false));
    assert!(ensure_key("AAAA").is_err());
    let good = json!({"type": "wireguard", "hostname": "se-sto-wg-001",
        "pubkey": "ofyfRvMPB0PPIGGItNL+5tNdvTKXuWye5CfjPgPNvQ8=", "ipv4_addr_in": "192.0.2.1",
        "active": true, "network_port_speed": 10});
    let r = relay(&good).unwrap();
    assert_eq!(
        (r["active"].clone(), r["owned"].clone(), r["speed"].clone()),
        (json!(true), json!(false), json!(10))
    );
    assert_eq!(r["provider"], "");
    for (field, value) in [
        ("type", json!("openvpn")),
        ("hostname", json!("SE-STO")),
        ("hostname", json!("x".repeat(49))),
        ("pubkey", json!(null)),
        ("ipv4_addr_in", json!("2001:db8::1")),
    ] {
        let mut bad = good.clone();
        bad[field] = value;
        assert!(relay(&bad).is_none(), "{field}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn handover_standby_takes_sessions_until_the_successor_is_ready() {
    use wirepivot::{
        pool::Lease,
        worker::{Backend, Runtime, connector},
    };
    let settings: Settings = toml::from_str(
        "listen='127.0.0.1:1080'\nprobe_urls=['https://example.net']\nallow_anonymous=true\n[[exits]]\nid='a'\nsocks='127.0.0.1:9'",
    )
    .unwrap();
    let tuning = Tuning {
        passes: 1,
        handover: true,
        ..Default::default()
    };
    let p = tokio::task::spawn_blocking(move || tuned(&["a", "b"], Mode::Failover, tuning, true))
        .await
        .unwrap();
    let old = Arc::new(Backend::prepare(&settings, 0).await.unwrap());
    up(&p, 1);
    p.lock().unwrap().workers[0].standby = Some(old.clone());
    // The successor is still warming, so new sessions go to the old tunnel.
    assert_eq!(states(&p), [Health::Warming, Health::Ready]);
    {
        let lease = Lease::acquire(&p, None).unwrap();
        assert_eq!(lease.index, 0);
        assert!(Arc::ptr_eq(lease.backend.as_ref().unwrap(), &old));
        assert_eq!(p.lock().unwrap().workers[0].count, 1);
    }
    assert_eq!(p.lock().unwrap().workers[0].count, 0);
    // A session from the standby still counts against the exit after the switch.
    let held = Lease::acquire(&p, None).unwrap();
    up(&p, 0);
    assert!(p.lock().unwrap().standby(0).is_none());
    let lease = Lease::acquire(&p, None).unwrap();
    assert!(!Arc::ptr_eq(lease.backend.as_ref().unwrap(), &old));
    drop(lease);
    assert_eq!(p.lock().unwrap().workers[0].count, 1);
    drop(held);
    assert_eq!(p.lock().unwrap().workers[0].count, 0);
    // Without handover, or once the exit is disabled, the standby lets go.
    let reset = |p: &Shared, f: &dyn Fn(&mut Policy)| {
        let mut p = p.lock().unwrap();
        let generation = p.workers[0].generation;
        p.fail(0, generation, "fixture");
        p.workers[0].standby = Some(old.clone());
        let mut policy = p.policy.clone();
        f(&mut policy);
        p.install(policy);
        p.workers[0].standby.is_some()
    };
    // A new tunnel that fails a probe while it starts still has its stand-in.
    assert!(reset(&p, &|_| ()));
    assert!(p.lock().unwrap().standby(0).is_some());
    // It is not treated as failed, so failover stays on it.
    assert_eq!(Lease::acquire(&p, None).unwrap().index, 0);
    assert!(!reset(&p, &|q| q.tuning.handover = false));
    assert!(!reset(&p, &|q| {
        q.tuning.handover = true;
        q.disabled = vec!["a".into()]
    }));
    // A held tunnel keeps running after it retires, until it is released.
    let runtime = Arc::new(Runtime {
        urls: vec![],
        tls: connector(&settings).unwrap(),
        drain: Duration::from_secs(5),
    });
    tokio::spawn(old.clone().run(
        p.clone(),
        vec![],
        runtime,
        Arc::new(tokio::sync::Notify::new()),
    ));
    old.hold();
    old.retire();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!old.is_cut());
    old.release();
    tokio::time::timeout(Duration::from_secs(3), old.stopped())
        .await
        .unwrap();
}

#[test]
fn handover_is_off_by_default_and_left_out_of_state() {
    let off = serde_json::to_value(Tuning::default()).unwrap();
    assert!(off.get("handover").is_none());
    let on = Tuning {
        handover: true,
        ..Default::default()
    };
    assert_eq!(serde_json::to_value(on).unwrap()["handover"], true);
    let parsed: Settings = toml::from_str(
        "listen='127.0.0.1:1080'\nprobe_urls=['https://example.net']\n[tuning]\nhandover=true",
    )
    .unwrap();
    assert!(parsed.tuning.handover);
}

// Exits at (id, city, country), all ready, under one strategy and tuning.
fn placed(exits: &[(&str, &str, &str)], mode: Mode, tuning: Tuning) -> Shared {
    let order: Vec<String> = exits.iter().map(|e| e.0.to_string()).collect();
    let workers = exits
        .iter()
        .map(|(id, city, cc)| Worker::new(id.to_string(), city.to_string(), cc.to_string(), false))
        .collect();
    let policy = Policy {
        revision: 1,
        policy: mode,
        order,
        disabled: vec![],
        tuning: Tuning {
            passes: 1,
            ..tuning
        },
        pools: vec![],
        rules: vec![],
        default_route: Route::Default,
    };
    let p = Arc::new(Mutex::new(Pool::new(policy, workers)));
    for i in 0..exits.len() {
        if p.lock().unwrap().workers[i].warm {
            up(&p, i)
        }
    }
    p
}
fn spread(level: Level) -> Tuning {
    Tuning {
        select: Select::Spread,
        spread: level,
        ..Default::default()
    }
}
fn picks(p: &Shared, n: usize) -> Vec<usize> {
    (0..n).map(|_| next(p)).collect()
}
const PLACES: [(&str, &str, &str); 4] = [
    ("a", "Berlin", "de"),
    ("b", "Munich", "DE"),
    ("c", "Paris", "fr"),
    ("d", "Tokyo", "jp"),
];

#[test]
fn places_and_continents() {
    use wirepivot::places::{apart, continent, place};
    assert_eq!(continent("DE"), Some("Europe"));
    assert_eq!(continent("jp"), Some("Asia"));
    for unknown in ["", "xx", "deu", "e"] {
        assert_eq!(continent(unknown), None);
    }
    let w = |city: &str, cc: &str| Worker::new("x".into(), city.into(), cc.into(), false);
    let (berlin, munich, paris, tokyo) = (
        w("Berlin", "de"),
        w(" munich ", "DE"),
        w("Paris", "fr"),
        w("Tokyo", "jp"),
    );
    assert_eq!(place(&munich, Level::City).unwrap(), "de/munich");
    assert_eq!(place(&w("", "de"), Level::City), None);
    assert_eq!(place(&w("", ""), Level::Country), None);
    assert!(apart(&berlin, &munich, Level::City));
    assert!(!apart(&berlin, &munich, Level::Country));
    assert!(apart(&berlin, &paris, Level::Country));
    assert!(!apart(&berlin, &paris, Level::Continent));
    assert!(apart(&paris, &tokyo, Level::Continent));
    // Missing cities still count as apart when the countries differ.
    assert!(apart(&w("", "de"), &paris, Level::City));
    assert!(!apart(&w("", "de"), &munich, Level::City));
    // Nothing is known about an exit without a country.
    assert!(!apart(&w("", ""), &tokyo, Level::City));
    assert!(!apart(
        &w("Lab City", "zz"),
        &w("Lab City", "zz"),
        Level::City
    ));
}

#[test]
fn diverse_round_robin_moves_between_places() {
    let country = |p: &Shared, i: usize| p.lock().unwrap().workers[i].country.to_lowercase();
    let p = placed(&PLACES, Mode::RoundRobin, spread(Level::Country));
    let seq = picks(&p, 40);
    for pair in seq.windows(2) {
        assert_ne!(country(&p, pair[0]), country(&p, pair[1]), "{seq:?}");
    }
    // Every exit still gets turns: the preference never starves one.
    for i in 0..4 {
        assert!(seq.iter().filter(|&&s| s == i).count() >= 5, "{seq:?}");
    }
    // A continent apart: Europe and Asia alternate.
    let p = placed(&PLACES, Mode::RoundRobin, spread(Level::Continent));
    let seq = picks(&p, 12);
    for pair in seq.windows(2) {
        assert!(pair.contains(&3), "{seq:?}");
    }
    // A different city is enough, so the two German exits may follow each other.
    let p = placed(&PLACES[..2], Mode::RoundRobin, spread(Level::City));
    assert_eq!(picks(&p, 4), [0, 1, 0, 1]);
    // When every exit is in one place, any exit still serves.
    let p = placed(&PLACES[..2], Mode::RoundRobin, spread(Level::Country));
    assert_eq!(picks(&p, 4), [0, 1, 0, 1]);
    let p = placed(
        &[("a", "", ""), ("b", "", "")],
        Mode::RoundRobin,
        spread(Level::City),
    );
    assert_eq!(picks(&p, 3), [0, 1, 0]);
}

#[test]
fn diverse_random_and_failover() {
    let p = placed(&PLACES, Mode::Random, spread(Level::Country));
    let seq = picks(&p, 300);
    for pair in seq.windows(2) {
        let germany = |i: usize| i < 2;
        assert!(!(germany(pair[0]) && germany(pair[1])), "{seq:?}");
        assert_ne!(pair[0], pair[1]);
    }
    // Failover stays put, and on failure moves to another country first.
    let p = placed(&PLACES, Mode::Failover, spread(Level::Country));
    assert_eq!(picks(&p, 3), [0, 0, 0]);
    down(&p, 0);
    assert_eq!(picks(&p, 3), [2, 2, 2]);
    // The old exit's recovery does not move it back.
    up(&p, 0);
    assert_eq!(next(&p), 2);
    // Another continent, when there is one.
    let p = placed(&PLACES, Mode::Failover, spread(Level::Continent));
    assert_eq!(next(&p), 0);
    down(&p, 0);
    assert_eq!(next(&p), 3);
    down(&p, 3);
    assert_eq!(next(&p), 1);
}

#[test]
fn diverse_warm_pool_starts_exits_elsewhere() {
    let tuning = Tuning {
        warm: 2,
        ..spread(Level::Country)
    };
    let p = placed(&PLACES, Mode::RoundRobin, tuning.clone());
    use Health::*;
    assert_eq!(states(&p), [Ready, Cold, Ready, Cold]);
    // The replacement for a failed exit is apart from the exits still serving.
    down(&p, 2);
    assert_eq!(states(&p), [Ready, Cold, Down, Warming]);
    let p = placed(
        &PLACES,
        Mode::RoundRobin,
        Tuning {
            warm: 2,
            ..spread(Level::Continent)
        },
    );
    assert_eq!(states(&p), [Ready, Cold, Cold, Ready]);
    // Without a place apart, the next cold exit in order starts.
    let germany = [PLACES[0], PLACES[1], ("e", "Hamburg", "de")];
    let p = placed(&germany, Mode::RoundRobin, tuning);
    down(&p, 0);
    assert_eq!(states(&p), [Down, Ready, Warming]);
}

#[test]
fn diversity_swaps_idle_warm_exits_one_at_a_time() {
    use Health::*;
    let order = Tuning {
        warm: 2,
        ..Default::default()
    };
    let germany = [PLACES[0], PLACES[1], ("e", "Hamburg", "de")];
    let places = [germany[0], germany[1], germany[2], PLACES[2], PLACES[3]];
    let p = placed(&places, Mode::RoundRobin, order);
    assert_eq!(states(&p), [Ready, Ready, Cold, Cold, Cold]);
    let turn_on = |p: &Shared| {
        let mut p = p.lock().unwrap();
        let mut policy = p.policy.clone();
        policy.tuning.select = Select::Spread;
        policy.tuning.spread = Level::Country;
        p.install(policy);
    };
    // Both warm exits are busy, so neither moves.
    let a = Lease::acquire(&p, None).unwrap();
    let b = Lease::acquire(&p, None).unwrap();
    assert_eq!((a.index, b.index), (0, 1));
    turn_on(&p);
    assert_eq!(states(&p), [Ready, Ready, Cold, Cold, Cold]);
    // Once one is idle, a cold exit in another country starts in its place,
    // and the idle one goes cold when the newcomer is ready.
    drop(b);
    assert_eq!(states(&p), [Ready, Ready, Cold, Warming, Cold]);
    up(&p, 3);
    assert_eq!(states(&p), [Ready, Cold, Cold, Ready, Cold]);
    assert!(
        p.lock()
            .unwrap()
            .events
            .iter()
            .any(|e| e.2 == "b" && e.3 == "Cold · made way for an exit in another place")
    );
    // The pool is spread now, so the busy exit keeps its place when it is idle.
    drop(a);
    assert_eq!(states(&p), [Ready, Cold, Cold, Ready, Cold]);
    // A yielding exit that is busy when its replacement is ready stays until idle.
    let p = placed(
        &places,
        Mode::RoundRobin,
        Tuning {
            warm: 2,
            ..Default::default()
        },
    );
    turn_on(&p);
    assert_eq!(states(&p), [Ready, Ready, Cold, Warming, Cold]);
    let way = p.lock().unwrap().route(&Route::Default).unwrap();
    let b = Lease::take(&p, Some(0), &way).unwrap();
    assert_eq!(b.index, 1);
    up(&p, 3);
    assert_eq!(states(&p), [Ready, Ready, Cold, Ready, Cold]);
    drop(b);
    assert_eq!(states(&p), [Ready, Cold, Cold, Ready, Cold]);
    // A yielding exit takes no new sessions, and a busy one does not hold up the
    // next swap once its replacement is ready.
    let p = placed(
        &places,
        Mode::RoundRobin,
        Tuning {
            warm: 3,
            ..Default::default()
        },
    );
    turn_on(&p);
    assert_eq!(states(&p), [Ready, Ready, Ready, Warming, Cold]);
    let leases: Vec<Lease> = (0..6).map(|_| Lease::acquire(&p, None).unwrap()).collect();
    assert!(leases.iter().all(|l| l.index != 2));
    drop(leases);
    let pin = Way {
        pick: Pick::Exit(2),
        countries: vec![],
        fallback: false,
    };
    let e = Lease::take(&p, None, &pin).unwrap();
    up(&p, 3);
    assert_eq!(states(&p), [Ready, Ready, Ready, Ready, Warming]);
    up(&p, 4);
    assert_eq!(states(&p), [Ready, Cold, Ready, Ready, Ready]);
    drop(e);
    assert_eq!(states(&p), [Ready, Cold, Cold, Ready, Ready]);
    // Turning diversity off while a swap is pending keeps every exit.
    let p = placed(
        &places,
        Mode::RoundRobin,
        Tuning {
            warm: 2,
            ..Default::default()
        },
    );
    turn_on(&p);
    {
        let mut p = p.lock().unwrap();
        let mut policy = p.policy.clone();
        policy.tuning.select = Select::Order;
        p.install(policy);
        assert!(p.workers.iter().all(|w| !w.yields));
    }
}

#[test]
fn drained_exits_go_cold_until_resumed() {
    use Health::*;
    let p = placed(
        &PLACES,
        Mode::RoundRobin,
        Tuning {
            warm: 2,
            ..Default::default()
        },
    );
    assert_eq!(states(&p), [Ready, Ready, Cold, Cold]);
    let a = Lease::acquire(&p, None).unwrap();
    assert_eq!(a.index, 0);
    // Draining stops new sessions at once and starts the next cold exit.
    p.lock().unwrap().drain(0, true).unwrap();
    assert_eq!(states(&p), [Draining, Ready, Warming, Cold]);
    assert!(!p.lock().unwrap().workers[0].warm);
    assert_eq!(next(&p), 1);
    // Its last stream ending leaves it drained, and it stays out of rotation.
    drop(a);
    assert_eq!(states(&p), [Drained, Ready, Warming, Cold]);
    up(&p, 2);
    assert_eq!(states(&p), [Drained, Ready, Ready, Cold]);
    assert_eq!(picks(&p, 4), [2, 1, 2, 1]);
    {
        let p = p.lock().unwrap();
        let reasons: Vec<_> = p
            .events
            .iter()
            .filter(|e| e.2 == "a")
            .map(|e| e.3.as_str())
            .collect();
        assert!(reasons.contains(&"Drained"));
        assert!(reasons.contains(&"Draining · open streams close after the drain window"));
    }
    // An idle exit is drained at once. Resuming puts an exit back in line.
    p.lock().unwrap().drain(1, true).unwrap();
    assert_eq!(states(&p), [Drained, Drained, Ready, Warming]);
    p.lock().unwrap().drain(0, false).unwrap();
    assert_eq!(states(&p), [Cold, Drained, Ready, Warming]);
    // With every exit warm, a drained one stays cold too.
    let p = placed(&PLACES, Mode::RoundRobin, Tuning::default());
    p.lock().unwrap().drain(3, true).unwrap();
    assert_eq!(states(&p), [Ready, Ready, Ready, Drained]);
    p.lock().unwrap().drain(3, false).unwrap();
    assert_eq!(states(&p), [Ready, Ready, Ready, Warming]);
}

fn timed(speeds: &[Option<f64>], mode: Mode, tuning: Tuning) -> Shared {
    let exits: Vec<(String, &str, &str)> = (0..speeds.len())
        .map(|i| (((b'a' + i as u8) as char).to_string(), "", ""))
        .collect();
    let exits: Vec<(&str, &str, &str)> = exits.iter().map(|e| (e.0.as_str(), e.1, e.2)).collect();
    let p = placed(&exits, mode, Tuning { warm: 0, ..tuning });
    for (i, s) in speeds.iter().enumerate() {
        p.lock().unwrap().workers[i].speed = *s;
    }
    p
}
fn speed(prefer: Prefer, floor: u64) -> Tuning {
    Tuning {
        select: Select::Speed,
        speed: Speed {
            prefer,
            floor,
            ..Default::default()
        },
        ..Default::default()
    }
}
fn shares(p: &Shared, n: usize) -> Vec<usize> {
    let mut out = vec![0; p.lock().unwrap().workers.len()];
    for i in picks(p, n) {
        out[i] += 1
    }
    out
}

#[test]
fn speed_selection() {
    let fast = [Some(10.), Some(50.), Some(100.)];
    // Fastest sends everything to the fastest usable exit.
    for mode in [Mode::RoundRobin, Mode::Random, Mode::Failover] {
        let p = timed(&fast, mode, speed(Prefer::Fastest, 0));
        assert_eq!(picks(&p, 3), [2, 2, 2]);
        down(&p, 2);
        assert_eq!(next(&p), 1);
    }
    // Weighted round robin shares in proportion to speed.
    let p = timed(&fast, Mode::RoundRobin, speed(Prefer::Weighted, 0));
    assert_eq!(shares(&p, 160), [10, 50, 100]);
    let p = timed(&fast, Mode::Random, speed(Prefer::Weighted, 0));
    let s = shares(&p, 1600);
    assert!(s[0] < s[1] && s[1] < s[2] && s[0] > 30, "{s:?}");
    // Failover picks the fastest, then the next fastest on failure, and stays.
    let p = timed(&fast, Mode::Failover, speed(Prefer::Weighted, 0));
    assert_eq!(next(&p), 2);
    down(&p, 2);
    assert_eq!(next(&p), 1);
    up(&p, 2);
    assert_eq!(next(&p), 1);
    // A floor keeps slow exits out while faster ones are usable.
    let p = timed(&fast, Mode::RoundRobin, speed(Prefer::Weighted, 20));
    assert_eq!(shares(&p, 150)[0], 0);
    down(&p, 1);
    down(&p, 2);
    assert_eq!(next(&p), 0);
    // Untested exits share like the average and rank after tested ones.
    let p = timed(
        &[None, Some(30.), Some(10.)],
        Mode::RoundRobin,
        speed(Prefer::Weighted, 0),
    );
    assert_eq!(shares(&p, 60), [20, 30, 10]);
    let p = timed(&[None, None], Mode::RoundRobin, speed(Prefer::Weighted, 0));
    assert_eq!(shares(&p, 4), [2, 2]);
    let p = timed(&[None, Some(1.)], Mode::Random, speed(Prefer::Fastest, 0));
    assert_eq!(next(&p), 1);
    // Weighted turns survive a slower exit dropping out and returning.
    let p = timed(&fast, Mode::RoundRobin, speed(Prefer::Weighted, 0));
    down(&p, 0);
    shares(&p, 100);
    up(&p, 0);
    let s = shares(&p, 160);
    for (got, want) in s.iter().zip([10, 50, 100]) {
        assert!(got.abs_diff(want) <= 2, "{s:?}");
    }
}

#[test]
fn added_exits_join_weighted_turns() {
    let p = timed(
        &[Some(10.), Some(50.), Some(100.)],
        Mode::RoundRobin,
        speed(Prefer::Weighted, 0),
    );
    shares(&p, 300);
    {
        let mut p = p.lock().unwrap();
        let mut workers = p.workers.clone();
        let mut added = Worker::new("d".into(), String::new(), String::new(), false);
        added.speed = Some(100.);
        workers.push(added);
        let mut policy = p.policy.clone();
        policy.order.push("d".into());
        p.reconfigure(workers, policy);
        p.observe(3, 0, Some(5), "fixture");
    }
    let s = shares(&p, 260);
    for (got, want) in s.iter().zip([10, 50, 100, 100]) {
        assert!(got.abs_diff(want) <= 2, "{s:?}");
    }
}

#[test]
fn speed_tests_and_warm_starts() {
    let p = timed(&[None, None], Mode::RoundRobin, Tuning::default());
    assert!(p.lock().unwrap().speed_test(0).is_none());
    let p = timed(&[None, None], Mode::RoundRobin, speed(Prefer::Weighted, 0));
    {
        let mut p = p.lock().unwrap();
        assert_eq!(p.speed_test(0).unwrap().every, 1800);
        p.measured(0, Ok(100.));
        p.measured(0, Ok(50.));
        assert_eq!(p.workers[0].speed, Some(75.));
        assert!(p.speed_test(0).is_none());
        // A failed test keeps the last result and waits for the next turn.
        p.measured(1, Err(anyhow::anyhow!("timed out")));
        assert_eq!(
            (p.workers[1].speed, p.speed_test(1).is_none()),
            (None, true)
        );
        p.workers[0].tested = Some(now() - 1800);
        assert!(p.speed_test(0).is_some());
        let generation = p.workers[0].generation;
        p.fail(0, generation, "down");
        assert!(p.speed_test(0).is_none());
    }
    // The warm pool starts the fastest measured exits first.
    let order: Vec<String> = ["a", "b", "c"].map(String::from).to_vec();
    let workers = order
        .iter()
        .zip([Some(5.), None, Some(80.)])
        .map(|(id, s)| {
            let mut w = Worker::new(id.clone(), String::new(), String::new(), false);
            w.speed = s;
            w
        })
        .collect();
    let policy = Policy {
        revision: 1,
        policy: Mode::RoundRobin,
        order,
        disabled: vec![],
        tuning: Tuning {
            warm: 2,
            ..speed(Prefer::Weighted, 0)
        },
        pools: vec![],
        rules: vec![],
        default_route: Route::Default,
    };
    let p = Pool::new(policy, workers);
    let warm: Vec<bool> = p.workers.iter().map(|w| w.warm).collect();
    assert_eq!(warm, [true, false, true]);
}

#[test]
fn selection_settings_are_checked_and_left_out_of_state() {
    let off = serde_json::to_value(Tuning::default()).unwrap();
    for key in ["select", "spread", "speed"] {
        assert!(off.get(key).is_none(), "{key}");
    }
    let rotation = serde_json::to_value(Rotation::default()).unwrap();
    assert!(rotation.get("select").is_none());
    let on = serde_json::to_value(speed(Prefer::Fastest, 5)).unwrap();
    assert_eq!(on["select"], "speed");
    assert_eq!(on["speed"]["prefer"], "fastest");
    let parsed: Settings = toml::from_str(
        "listen='127.0.0.1:1080'\nprobe_urls=['https://example.net']\nallow_anonymous=true\n\
         [tuning]\nselect='spread'\nspread='continent'\n[tuning.speed]\nevery='1h'\n\
         [[pools]]\nname='p'\n[pools.rotation]\nselect='speed'\n[pools.rotation.speed]\nsize=50",
    )
    .unwrap();
    assert_eq!(parsed.tuning.select, Select::Spread);
    assert_eq!(parsed.tuning.spread, Level::Continent);
    assert_eq!(parsed.tuning.speed.every, 3600);
    let pool = parsed.pools[0].rotation.apply(&parsed.tuning);
    assert_eq!((pool.select, pool.speed.size), (Select::Speed, 50));
    let mut policy = Policy {
        revision: 1,
        policy: Mode::RoundRobin,
        order: vec![],
        disabled: vec![],
        tuning: Tuning::default(),
        pools: vec![],
        rules: vec![],
        default_route: Route::Default,
    };
    assert!(policy.validate(&[]).is_ok());
    for (every, size, floor, url) in [
        (59, 10, 0, SPEED_URL),
        (1800, 0, 0, SPEED_URL),
        (1800, 1001, 0, SPEED_URL),
        (1800, 10, 100_001, SPEED_URL),
        (1800, 10, 0, "http://speed.example/file"),
    ] {
        policy.tuning.speed = Speed {
            every,
            size,
            floor,
            url: url.into(),
            prefer: Prefer::Weighted,
        };
        assert!(
            policy.validate(&[]).is_err(),
            "{every} {size} {floor} {url}"
        );
    }
}
#[tokio::test]
async fn dedicated_proxies_get_a_pool_and_a_rule() {
    use wirepivot::inventory::{Definition, Edit, Inventory, Saved};
    let settings: Settings = toml::from_str(
        "listen='127.0.0.1:1080'\nprobe_urls=['https://example.net']\nallow_anonymous=true\n[admin]\nlisten='127.0.0.1:9090'\ntoken_file='/t'\nstate_file='/s'",
    )
    .unwrap();
    let exit = |id: &str, port: u16| Definition {
        id: id.into(),
        city: String::new(),
        country: String::new(),
        socks: format!("127.0.0.1:{port}"),
        managed: false,
        isolate: Isolate::Off,
        secret: String::new(),
    };
    let base = Policy {
        revision: 1,
        policy: Mode::Random,
        order: vec!["b".into(), "a".into()],
        disabled: vec![],
        tuning: Tuning::default(),
        pools: vec![],
        rules: vec![],
        default_route: Route::Default,
    };
    let mut policy = base.clone();
    let mut add: Edit = serde_json::from_str(
        r#"{"action":"add","exit":{"id":"tor","city":"","country":"","socks":"127.0.0.1:9050","managed":false},
            "route":{"pool":"Tor","hosts":["*.onion"],"rotation":{"budget":30,"timeout":15,"interval":30}}}"#,
    )
    .unwrap();
    let (route, id) = add.dedicate().unwrap();
    assert!(add.dedicate().is_none());
    route.apply(&mut policy, &id).unwrap();
    // Everything else keeps its order and strategy in a pool of its own.
    assert_eq!(policy.pools[0].name, MAIN_POOL);
    assert_eq!(policy.pools[0].exits, ["b", "a"]);
    assert_eq!(policy.pools[0].policy, Mode::Random);
    assert_eq!(policy.default_route, Route::Pool(MAIN_POOL.into()));
    assert_eq!(policy.pools[1].exits, ["tor"]);
    assert_eq!(policy.pools[1].rotation.apply(&policy.tuning).budget, 30);
    assert_eq!(policy.rules[0].hosts, ["*.onion"]);
    assert_eq!(policy.rules[0].to, Route::Pool("Tor".into()));
    assert!(!policy.rules[0].fallback);
    // A second proxy for the same names joins that pool without a second rule.
    let again: Dedicate = serde_json::from_str(r#"{"pool":"Tor","hosts":["*.onion"]}"#).unwrap();
    again.apply(&mut policy, "tor2").unwrap();
    assert_eq!(policy.pools[1].exits, ["tor", "tor2"]);
    assert_eq!(policy.rules.len(), 1);
    // A pool is needed, and the name of the pool for everything else is taken.
    for bad in [
        r#"{"pool":"I2P","hosts":[]}"#,
        r#"{"pool":"Main","hosts":["*.i2p"]}"#,
    ] {
        let d: Dedicate = serde_json::from_str(bad).unwrap();
        assert!(d.apply(&mut base.clone(), "x").is_err());
    }
    // The whole revision validates with the exits in place.
    let mut policy = base.clone();
    policy.order = vec![];
    let d: Dedicate =
        serde_json::from_str(r#"{"pool":"I2P","hosts":["*.i2p"],"probes":["stats.i2p:80"]}"#)
            .unwrap();
    d.apply(&mut policy, "i2p").unwrap();
    let saved = Saved {
        policy,
        client_endpoint: String::new(),
        web_exits: vec![exit("clear", 20001), exit("i2p", 20002)],
        client_labels: vec![],
    };
    let (_, plan) = Inventory::prepare(settings, Some(saved), None)
        .await
        .unwrap();
    assert_eq!(plan.policy.pools[0].exits, ["clear"]);
    assert_eq!(plan.policy.pools[1].exits, ["i2p"]);
    assert_eq!(plan.policy.pools[1].probes, ["stats.i2p:80"]);
}
#[test]
fn pools_set_their_own_connect_budget() {
    let base = Tuning::default();
    let mut r = Rotation::default();
    assert_eq!(r.apply(&base).budget, base.budget);
    // Left out of state files while unset, so older releases still load them.
    assert!(!serde_json::to_string(&r).unwrap().contains("budget"));
    r.budget = 45;
    assert_eq!(r.apply(&base).budget, 45);
    let mut policy = routed();
    policy.pools[1].rotation.budget = 121;
    assert!(policy.validate(&policy.order.clone()).is_err());
    policy.pools[1].rotation.budget = 120;
    policy.validate(&policy.order.clone()).unwrap();
}
#[tokio::test]
async fn isolated_exits_send_their_own_logins() {
    use tokio::net::{TcpListener, TcpStream};
    use wirepivot::{gateway::Gateway, worker::Backend};
    // Credentials or a managed tunnel cannot be combined with isolation.
    for extra in ["auth_file='/tmp/x'\n", "wg_config='/tmp/x.conf'\n"] {
        let s: Settings = toml::from_str(&format!(
            "listen='127.0.0.1:1080'\nprobe_urls=['https://example.net']\nwireproxy='/bin/true'\nallow_anonymous=true\n[[exits]]\nid='t'\nsocks='127.0.0.1:9050'\nisolate='client'\n{extra}"
        ))
        .unwrap();
        assert!(s.validate().is_err());
    }
    // A SOCKS exit like Tor: it accepts any login and records the usernames.
    let upstream = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = upstream.local_addr().unwrap();
    let users = Arc::new(Mutex::new(Vec::new()));
    let seen = users.clone();
    tokio::spawn(async move {
        while let Ok((mut s, _)) = upstream.accept().await {
            let mut greeting = [0; 3];
            s.read_exact(&mut greeting).await.unwrap();
            s.write_all(&[5, greeting[2]]).await.unwrap();
            if greeting[2] == 2 {
                assert_eq!(s.read_u8().await.unwrap(), 1);
                let mut user = vec![0; s.read_u8().await.unwrap() as usize];
                s.read_exact(&mut user).await.unwrap();
                let mut pass = vec![0; s.read_u8().await.unwrap() as usize];
                s.read_exact(&mut pass).await.unwrap();
                s.write_all(&[1, 0]).await.unwrap();
                seen.lock().unwrap().push(String::from_utf8(user).unwrap());
            } else {
                seen.lock().unwrap().push(String::new());
            }
            let mut cmd = [0; 4];
            s.read_exact(&mut cmd).await.unwrap();
            let mut rest = vec![0; s.read_u8().await.unwrap() as usize + 2];
            s.read_exact(&mut rest).await.unwrap();
            s.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).await.unwrap();
        }
    });
    let backend = |isolate: &str| {
        let s: Settings = toml::from_str(&format!(
            "listen='127.0.0.1:1080'\nprobe_urls=['https://example.net']\nallow_anonymous=true\nallow_domains=true\n[[exits]]\nid='a'\nsocks='{addr}'\nisolate='{isolate}'"
        ))
        .unwrap();
        s.validate().unwrap();
        async move { Arc::new(Backend::prepare(&s, 0).await.unwrap()) }
    };
    let host = |h: &str| Target {
        host: h.into(),
        port: 443,
    };
    let (one, two) = (Some([10, 0, 0, 1].into()), Some([10, 0, 0, 2].into()));
    let b = backend("client").await;
    assert_eq!(
        b.credentials(one, &host("x")),
        b.credentials(one, &host("y"))
    );
    assert_ne!(
        b.credentials(one, &host("x")),
        b.credentials(two, &host("x"))
    );
    // The login reveals neither the client address nor the destination.
    assert!(!b.credentials(one, &host("x")).unwrap().contains("10.0.0.1"));
    let b = backend("host").await;
    assert_eq!(
        b.credentials(one, &host("x")),
        b.credentials(two, &host("X"))
    );
    assert_ne!(
        b.credentials(one, &host("x")),
        b.credentials(one, &host("y"))
    );
    assert!(b.key != backend("client").await.key);
    let b = backend("off").await;
    assert_eq!(b.credentials(one, &host("x")), None);
    // Through the gateway each connection gets a new login.
    let b = backend("connection").await;
    let p = pool(Mode::Failover);
    {
        let mut p = p.lock().unwrap();
        p.policy.disabled = vec!["b".into(), "c".into()];
        p.workers[0].backend = Some(b);
    }
    let access = Access {
        domains: true,
        ..open()
    };
    let g = Arc::new(Gateway::new(p, access));
    let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
    for _ in 0..2 {
        let mut c = TcpStream::connect(server.local_addr().unwrap())
            .await
            .unwrap();
        c.write_all(b"CONNECT example.onion:80 HTTP/1.1\r\nHost: example.onion:80\r\n\r\n")
            .await
            .unwrap();
        let g = g.clone();
        let (s, _) = server.accept().await.unwrap();
        tokio::spawn(async move { g.serve(s).await });
        let mut head = [0; 12];
        c.read_exact(&mut head).await.unwrap();
        assert_eq!(&head, b"HTTP/1.1 200");
    }
    let users = users.lock().unwrap().clone();
    assert_eq!(users.len(), 2);
    assert!(users.iter().all(|u| u.starts_with("wirepivot-")));
    assert_ne!(users[0], users[1]);
}
