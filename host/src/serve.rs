//! Web 配信(HTTPS・HTTP)と名前の告知を動かす(PC 版・Android 版で共通)
use crate::{auth, certs, config::Config, server, sys};
use anyhow::{Context, Result};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

static STOP: tokio::sync::Notify = tokio::sync::Notify::const_new();

/// 動いている run_server を止める(Android 版の「停止」用)
pub fn request_stop() {
    STOP.notify_waiters();
}

/// サーバーを動かす(止まるまで戻らない)。started は待ち受けを始める直前に呼ばれる
pub fn run_server(home: PathBuf, cfg: Config, started: impl FnOnce() + Send + 'static) -> Result<()> {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let ca = certs::Ca::load_or_create(&home)?;
    let resolver = certs::Resolver::new(&ca, &cfg.alias)?;
    let app = Arc::new(server::App {
        cfg: cfg.clone(),
        sessions: auth::Sessions::new(),
        ca,
        resolver: resolver.clone(),
        xfer: Mutex::new((cfg.transfer_dir.clone(), cfg.transfer_limit_mb)),
        home: home.clone(),
        last_error: Mutex::new(Default::default()),
    });

    let rt = tokio::runtime::Runtime::new()?;
    rt.block_on(async move {
        // 名前の告知(mDNS)と、別名の重複チェック
        let announcer = Arc::new(Mutex::new(sys::Announcer::start(&cfg)));
        if !cfg.alias.is_empty() {
            let (a, name) = (announcer.clone(), cfg.alias.clone());
            tokio::task::spawn_blocking(move || {
                if let Some(ips) = a.lock().unwrap().check_conflict(&name) {
                    tracing::warn!("同じ名前「{name}.local」の機器が LAN 内にあります({ips:?})。別の名前に変えてください: remo-host set-name <名前>");
                }
            });
        }
        // IP の変化を見張り、証明書と名前の告知を更新する
        {
            let (app, cfg, announcer) = (app.clone(), cfg.clone(), announcer.clone());
            tokio::spawn(async move {
                let mut last = sys::lan_ips();
                loop {
                    tokio::time::sleep(std::time::Duration::from_secs(20)).await;
                    let now = sys::lan_ips();
                    if now != last {
                        app.resolver.refresh(&app.ca, &cfg.alias);
                        let c2 = cfg.clone();
                        let a2 = announcer.clone();
                        let _ = tokio::task::spawn_blocking(move || {
                            *a2.lock().unwrap() = sys::Announcer::start(&c2);
                        })
                        .await;
                        for a in sys::addresses(&cfg) {
                            tracing::info!("接続用アドレス({}): {}", a.label, a.url);
                        }
                        last = now;
                    }
                }
            });
        }

        let mut tls = rustls::ServerConfig::builder().with_no_client_auth().with_cert_resolver(resolver);
        tls.alpn_protocols = vec![b"http/1.1".to_vec()];
        let tls = axum_server::tls_rustls::RustlsConfig::from_config(Arc::new(tls));

        let https_addr = SocketAddr::from(([0, 0, 0, 0], cfg.https_port));
        let http_addr = SocketAddr::from(([0, 0, 0, 0], cfg.http_port));
        let http = tokio::net::TcpListener::bind(http_addr).await.with_context(|| format!("ポート {} を使えません", cfg.http_port))?;

        started();
        tracing::info!("Remo Frost {} を起動しました(PC名: {})", env!("CARGO_PKG_VERSION"), sys::pc_name());
        for a in sys::addresses(&cfg) {
            tracing::info!("接続用アドレス({}): {}", a.label, a.url);
        }
        if let Some(u) = sys::setup_url(&cfg) {
            tracing::info!("証明書の導入ページ: {u}");
        }

        let http_app = server::http_router(app.clone()).into_make_service_with_connect_info::<SocketAddr>();
        let https_app = server::https_router(app.clone()).into_make_service_with_connect_info::<SocketAddr>();
        let handle = axum_server::Handle::new();
        let stop = STOP.notified();
        tokio::select! {
            r = axum::serve(http, http_app) => r.context("HTTP サーバーが停止しました")?,
            r = axum_server::bind(https_addr)
                .acceptor(axum_server::tls_rustls::RustlsAcceptor::new(tls).acceptor(HttpToHttps))
                .handle(handle.clone())
                .serve(https_app) => r.context("HTTPS サーバーが停止しました")?,
            _ = stop => {
                handle.shutdown();
                tracing::info!("Remo Frost を停止しました");
                drop(announcer);
            }
        }
        anyhow::Ok(())
    })
}

/// https のポートに http で来たとき、https のアドレスへ案内し直す
/// (最初の 1 バイトが TLS の始まり 0x16 なら、そのまま TLS に渡す)
#[derive(Clone, Copy)]
struct HttpToHttps;

impl<S: Send + 'static> axum_server::accept::Accept<tokio::net::TcpStream, S> for HttpToHttps {
    type Stream = tokio::net::TcpStream;
    type Service = S;
    type Future = std::pin::Pin<Box<dyn std::future::Future<Output = std::io::Result<(Self::Stream, S)>> + Send>>;

    fn accept(&self, stream: tokio::net::TcpStream, service: S) -> Self::Future {
        Box::pin(async move {
            let mut first = [0u8; 1];
            let n = tokio::time::timeout(std::time::Duration::from_secs(10), stream.peek(&mut first))
                .await
                .map_err(|_| std::io::Error::new(std::io::ErrorKind::TimedOut, "timeout"))??;
            if n == 0 || first[0] == 0x16 {
                return Ok((stream, service));
            }
            redirect(stream).await;
            Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "http を https に案内しました"))
        })
    }
}

async fn redirect(mut stream: tokio::net::TcpStream) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut buf = Vec::with_capacity(2048);
    let mut chunk = [0u8; 1024];
    // 要求の頭(空行まで)を読む
    let read = async {
        while buf.len() < 8192 && !buf.windows(4).any(|w| w == b"\r\n\r\n") {
            match stream.read(&mut chunk).await {
                Ok(0) | Err(_) => break,
                Ok(n) => buf.extend_from_slice(&chunk[..n]),
            }
        }
    };
    let _ = tokio::time::timeout(std::time::Duration::from_secs(5), read).await;
    let head = String::from_utf8_lossy(&buf);
    let path = head.lines().next().and_then(|l| l.split_whitespace().nth(1)).filter(|p| p.starts_with('/')).unwrap_or("/");
    let host = head
        .lines()
        .find_map(|l| l.split_once(':').filter(|(k, _)| k.trim().eq_ignore_ascii_case("host")).map(|(_, v)| v.trim().to_string()))
        .filter(|h| h.chars().all(|c| c.is_ascii_alphanumeric() || ".-:[]".contains(c)));
    let resp = match host {
        Some(h) => {
            // 安全のため、パスは英数字と一部の記号だけにする
            let path: String = path.chars().filter(|c| c.is_ascii_alphanumeric() || "/-._~?=&%".contains(*c)).collect();
            let loc = format!("https://{h}{path}");
            let body = format!("<!doctype html><meta charset=utf-8><title>Remo Frost</title><p>このアドレスは https で開いてください: <a href=\"{loc}\">{loc}</a></p>");
            format!("HTTP/1.1 301 Moved Permanently\r\nLocation: {loc}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())
        }
        None => "HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string(),
    };
    let _ = stream.write_all(resp.as_bytes()).await;
    let _ = stream.shutdown().await;
}
