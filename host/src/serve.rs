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
            r = axum_server::bind_rustls(https_addr, tls).handle(handle.clone()).serve(https_app) => r.context("HTTPS サーバーが停止しました")?,
            _ = stop => {
                handle.shutdown();
                tracing::info!("Remo Frost を停止しました");
                drop(announcer);
            }
        }
        anyhow::Ok(())
    })
}
