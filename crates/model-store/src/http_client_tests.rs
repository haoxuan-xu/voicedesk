use std::io::{self, BufRead, BufReader, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread;

use reqwest::{Proxy, StatusCode};

use super::{HttpClient, is_loopback_url};
use crate::ModelsConfig;

struct StubServer {
    addr: SocketAddr,
    hits: Arc<AtomicUsize>,
    stop: Arc<AtomicBool>,
}

impl StubServer {
    fn start(bind: &str, response: &'static [u8]) -> std::io::Result<Self> {
        let listener = TcpListener::bind(bind)?;
        let addr = listener.local_addr()?;
        let hits = Arc::new(AtomicUsize::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let (thread_hits, thread_stop) = (Arc::clone(&hits), Arc::clone(&stop));
        thread::spawn(move || {
            for stream in listener.incoming() {
                if thread_stop.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(mut stream) = stream else { continue };
                thread_hits.fetch_add(1, Ordering::SeqCst);
                let mut reader = BufReader::new(&mut stream);
                let mut line = String::new();
                while reader.read_line(&mut line).is_ok_and(|n| n > 0) {
                    if line == "\r\n" || line == "\n" {
                        break;
                    }
                    line.clear();
                }
                let _ = stream.write_all(response);
                let _ = stream.flush();
                let _ = stream.shutdown(Shutdown::Both);
            }
        });
        Ok(Self { addr, hits, stop })
    }

    fn hits(&self) -> usize {
        self.hits.load(Ordering::SeqCst)
    }
}

impl Drop for StubServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(self.addr);
    }
}

#[test]
fn loopback_addresses_are_recognized() {
    for url in [
        "http://127.0.0.1/model.bin",
        "http://127.0.0.1:8080/model.bin",
        "https://127.0.0.2/model.bin",
        "http://127.255.255.254:9000/model.bin",
        "http://127.1/model.bin",
        "http://[::1]/model.bin",
        "http://[::1]:8080/model.bin",
        "http://[0:0:0:0:0:0:0:1]:8080/model.bin",
        "http://[::ffff:127.0.0.1]:8080/model.bin",
        "http://localhost/model.bin",
        "https://localhost:8443/model.bin",
        "http://LOCALHOST:8080/model.bin",
        "http://localhost.:8080/model.bin",
        "http://mirror.localhost:8080/model.bin",
    ] {
        assert!(is_loopback_url(url), "{url} should be loopback");
    }

    for url in [
        "http://128.0.0.1/model.bin",
        "http://192.168.1.1/model.bin",
        "http://10.0.0.1/model.bin",
        "http://[::2]:8080/model.bin",
        "http://[::ffff:10.0.0.1]:8080/model.bin",
        "https://example.invalid/model.bin",
        "https://localhost.example.invalid/model.bin",
        "https://notlocalhost/model.bin",
        "https://notlocalhost.invalid/model.bin",
        "http://.localhost/model.bin",
        "not a url",
    ] {
        assert!(!is_loopback_url(url), "{url} should not be loopback");
    }
}

#[test]
fn loopback_requests_bypass_configured_proxy_while_remote_ones_use_it() {
    const OK_REPLY: &[u8] = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok";
    const BAD_GATEWAY: &[u8] =
        b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";

    let proxy_server = StubServer::start("127.0.0.1:0", BAD_GATEWAY).expect("bind stub proxy");
    let origin_v4 = StubServer::start("127.0.0.1:0", OK_REPLY).expect("bind origin");
    let origin_v6 = StubServer::start("[::1]:0", OK_REPLY).ok();

    let tuning = ModelsConfig::bundled().expect("bundled config").download;
    let proxy = Proxy::all(format!("http://{}", proxy_server.addr)).expect("valid proxy URL");
    let client =
        HttpClient::with_options(&tuning, |builder| builder.proxy(proxy)).expect("build client");

    let mut loopback_urls = vec![
        format!("http://{}/model.bin", origin_v4.addr),
        format!("http://localhost:{}/model.bin", origin_v4.addr.port()),
    ];
    if let Some(ref origin_v6) = origin_v6 {
        loopback_urls.push(format!("http://{}/model.bin", origin_v6.addr));
    }

    for url in loopback_urls {
        let mut response = client
            .get(&url)
            .expect("build loopback request")
            .send()
            .unwrap_or_else(|err| panic!("direct request to {url} failed: {err}"));
        assert_eq!(response.status(), StatusCode::OK, "{url}");
        assert_eq!(
            io::read_to_string(&mut response).expect("read body"),
            "ok",
            "{url}"
        );
        assert_eq!(proxy_server.hits(), 0, "{url} unexpectedly hit proxy");
    }

    let response = client
        .get("http://remote.invalid/model.bin")
        .expect("build remote request")
        .send()
        .expect("remote request should reach stub proxy");
    assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
    assert_eq!(
        proxy_server.hits(),
        1,
        "remote request should traverse configured proxy"
    );
}
