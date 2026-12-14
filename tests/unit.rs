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
    assert!(p.lock().unwrap().current.is_none());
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
    assert_eq!(p.workers[p.current.unwrap()].id, "b");
    // A removed choice is forgotten.
    let keep: Vec<_> = workers.into_iter().filter(|w| w.id != "b").collect();
    policy.order.retain(|id| keep.iter().any(|w| &w.id == id));
    policy.disabled.clear();
    p.reconfigure(keep, policy);
    assert!(p.current.is_none());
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
    a.enter();
    a.heat(false);
    b.heat(true);
    assert!(probed(&mut pb, 2000).await);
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
