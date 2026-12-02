//! Remo Host — Remo Frost Web の接続先に入れる補助プログラム
mod auth;
mod certs;
mod config;
mod server;
mod sys;

use anyhow::{bail, Context, Result};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

const HELP: &str = "Remo Host — Remo Frost Web の接続先に入れる補助プログラム

使い方:
  remo-host status            接続用アドレス(別名・PC名・IP)と QR コードを表示
  remo-host set-name <名前>   分かりやすい別名を付ける(例: remo → https://remo.local:8443)
  remo-host clear-name        別名を消す(PC名と IP はそのまま使えます)
  remo-host install           常駐サービスとして登録して起動(管理者権限が必要)
  remo-host uninstall         常駐サービスを止めて登録を外す
  remo-host run               手動で起動(通常は install で常駐させます)
  remo-host version           バージョンを表示

データフォルダ: 環境変数 REMO_HOME(初期値 /var/lib/remo-host)
";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cmd = args.first().map(String::as_str).unwrap_or("help");
    let r = match cmd {
        "run" => run(),
        "status" => status(),
        "set-name" => set_name(args.get(1).map(String::as_str)),
        "clear-name" => clear_name(),
        "install" => install(),
        "uninstall" => uninstall(),
        "version" | "--version" | "-V" => {
            println!("Remo Host {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        _ => {
            print!("{HELP}");
            Ok(())
        }
    };
    if let Err(e) = r {
        eprintln!("エラー: {e:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    tracing_subscriber::fmt().with_target(false).init();
    let _ = rustls::crypto::ring::default_provider().install_default();
    let home = config::home_dir();
    std::fs::create_dir_all(&home).with_context(|| format!("{} を作れません(管理者権限が必要です)", home.display()))?;
    let cfg = config::load(&home)?;
    let ca = certs::Ca::load_or_create(&home)?;
    let resolver = certs::Resolver::new(&ca, &cfg.alias)?;
    let app = Arc::new(server::App { cfg: cfg.clone(), sessions: auth::Sessions::new(), ca, resolver: resolver.clone() });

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

        tracing::info!("Remo Host {} を起動しました(PC名: {})", env!("CARGO_PKG_VERSION"), sys::pc_name());
        for a in sys::addresses(&cfg) {
            tracing::info!("接続用アドレス({}): {}", a.label, a.url);
        }
        if let Some(u) = sys::setup_url(&cfg) {
            tracing::info!("証明書の導入ページ: {u}");
        }

        let http_app = server::http_router(app.clone()).into_make_service_with_connect_info::<SocketAddr>();
        let https_app = server::https_router(app.clone()).into_make_service_with_connect_info::<SocketAddr>();
        tokio::select! {
            r = axum::serve(http, http_app) => r.context("HTTP サーバーが停止しました")?,
            r = axum_server::bind_rustls(https_addr, tls).serve(https_app) => r.context("HTTPS サーバーが停止しました")?,
        }
        anyhow::Ok(())
    })
}

/// ターミナル用の QR コード
fn terminal_qr(text: &str) -> String {
    match qrcode::QrCode::new(text.as_bytes()) {
        Ok(c) => c
            .render::<qrcode::render::unicode::Dense1x2>()
            .dark_color(qrcode::render::unicode::Dense1x2::Light)
            .light_color(qrcode::render::unicode::Dense1x2::Dark)
            .quiet_zone(true)
            .build(),
        Err(_) => String::new(),
    }
}

fn status() -> Result<()> {
    let home = config::home_dir();
    let cfg = config::load(&home)?;
    println!("Remo Host {}", env!("CARGO_PKG_VERSION"));
    println!("PC名: {}", sys::pc_name());
    println!("別名: {}", if cfg.alias.is_empty() { "(未設定)".to_string() } else { cfg.alias.clone() });
    let ips = sys::lan_ips();
    println!("いまの IP アドレス: {}", if ips.is_empty() { "(見つかりません)".into() } else { ips.iter().map(|i| i.to_string()).collect::<Vec<_>>().join(", ") });
    println!();
    println!("■ 接続用アドレス(ブラウザで開く)");
    for a in sys::addresses(&cfg) {
        println!("  {:<5} {}", a.label, a.url);
    }
    let p = sys::probe(&cfg);
    println!();
    println!("■ 画面サーバー");
    println!("  VNC({}): {}", cfg.vnc, if p.vnc { "動作中" } else { "見つかりません" });
    println!("  RDP({}): {}", cfg.rdp, if p.rdp { "動作中" } else { "見つかりません" });
    if !p.servers.is_empty() {
        println!("  検出: {}", p.servers.join(", "));
    }
    if let Some(u) = sys::setup_url(&cfg) {
        println!();
        println!("■ はじめて使う端末は、先に証明書を入れてください");
        println!("  {u}");
        println!("  スマホはこの QR コードを読み取ってください:");
        println!("{}", terminal_qr(&u));
    }
    Ok(())
}

fn restart_service() {
    #[cfg(target_os = "linux")]
    {
        let ok = std::process::Command::new("systemctl").args(["try-restart", "remo-host"]).status().map(|s| s.success()).unwrap_or(false);
        if ok {
            println!("Remo Host を再起動しました。");
            return;
        }
    }
    #[cfg(target_os = "macos")]
    {
        let ok = std::process::Command::new("launchctl").args(["kickstart", "-k", "system/tokyo.rider.remo-host"]).status().map(|s| s.success()).unwrap_or(false);
        if ok {
            println!("Remo Host を再起動しました。");
            return;
        }
    }
    println!("設定を反映するには Remo Host を再起動してください。");
}

fn set_name(name: Option<&str>) -> Result<()> {
    let Some(name) = name else { bail!("名前を指定してください(例: remo-host set-name remo)") };
    let name = name.trim().trim_end_matches(".local").to_ascii_lowercase();
    if !config::valid_alias(&name) {
        bail!("名前に使えるのは英小文字・数字・ハイフン(-)だけです(40文字まで)");
    }
    let home = config::home_dir();
    let mut cfg = config::load(&home)?;
    // 重複チェック
    let probe_cfg = config::Config { alias: String::new(), ..cfg.clone() };
    let a = sys::Announcer::start(&probe_cfg);
    if name != sys::pc_name() {
        if let Some(ips) = a.check_conflict(&name) {
            bail!("「{name}.local」はすでに LAN 内の別の機器({ips:?})が使っています。別の名前にしてください");
        }
    }
    drop(a);
    cfg.alias = name.clone();
    config::save(&home, &cfg)?;
    println!("別名を「{name}」にしました。");
    println!("  https://{name}.local:{} で開けます(PC名でも引き続き開けます)", cfg.https_port);
    restart_service();
    Ok(())
}

fn clear_name() -> Result<()> {
    let home = config::home_dir();
    let mut cfg = config::load(&home)?;
    cfg.alias.clear();
    config::save(&home, &cfg)?;
    println!("別名を消しました。PC名({}.local)と IP で開けます。", sys::pc_name());
    restart_service();
    Ok(())
}

#[cfg(target_os = "linux")]
fn install() -> Result<()> {
    use std::process::Command;
    let exe = std::env::current_exe()?;
    let dest = std::path::Path::new("/usr/local/bin/remo-host");
    if exe != dest {
        std::fs::copy(&exe, dest).context("/usr/local/bin に置けません(sudo で実行してください)")?;
    }
    let pam = if std::path::Path::new("/etc/pam.d/common-auth").exists() {
        "auth include common-auth\naccount include common-account\n"
    } else if std::path::Path::new("/etc/pam.d/system-auth").exists() {
        "auth include system-auth\naccount include system-auth\n"
    } else {
        "auth required pam_unix.so\naccount required pam_unix.so\n"
    };
    std::fs::write("/etc/pam.d/remo-host", format!("# Remo Host のログイン照合\n{pam}"))?;
    let unit = "[Unit]\nDescription=Remo Host (Remo Frost Web)\nAfter=network-online.target\nWants=network-online.target\n\n[Service]\nExecStart=/usr/local/bin/remo-host run\nRestart=always\nRestartSec=3\n\n[Install]\nWantedBy=multi-user.target\n";
    std::fs::write("/etc/systemd/system/remo-host.service", unit)?;
    let home = config::home_dir();
    std::fs::create_dir_all(&home)?;
    if !config::config_path(&home).exists() {
        config::save(&home, &config::Config::default())?;
    }
    Command::new("systemctl").arg("daemon-reload").status()?;
    let ok = Command::new("systemctl").args(["enable", "--now", "remo-host"]).status()?.success();
    if !ok {
        bail!("サービスを起動できませんでした(journalctl -u remo-host で確認してください)");
    }
    println!("Remo Host を常駐サービスとして登録しました。\n");
    std::thread::sleep(std::time::Duration::from_secs(1));
    status()
}

#[cfg(target_os = "macos")]
fn install() -> Result<()> {
    use std::process::Command;
    let exe = std::env::current_exe()?;
    let dest = std::path::Path::new("/usr/local/bin/remo-host");
    std::fs::create_dir_all("/usr/local/bin")?;
    if exe != dest {
        std::fs::copy(&exe, dest).context("/usr/local/bin に置けません(sudo で実行してください)")?;
    }
    let plist = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>Label</key><string>tokyo.rider.remo-host</string>
<key>ProgramArguments</key><array><string>/usr/local/bin/remo-host</string><string>run</string></array>
<key>RunAtLoad</key><true/><key>KeepAlive</key><true/>
<key>StandardErrorPath</key><string>/Library/Logs/remo-host.log</string>
</dict></plist>
"#;
    let p = "/Library/LaunchDaemons/tokyo.rider.remo-host.plist";
    std::fs::write(p, plist)?;
    let home = config::home_dir();
    std::fs::create_dir_all(&home)?;
    if !config::config_path(&home).exists() {
        let mut c = config::Config::default();
        c.vnc = "127.0.0.1:5900".into();
        config::save(&home, &c)?;
    }
    let _ = Command::new("launchctl").args(["bootout", "system", p]).status();
    Command::new("launchctl").args(["bootstrap", "system", p]).status()?;
    println!("Remo Host を常駐サービスとして登録しました。\n");
    status()
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn install() -> Result<()> {
    bail!("この OS ではインストーラーを使ってください")
}

#[cfg(target_os = "linux")]
fn uninstall() -> Result<()> {
    use std::process::Command;
    let _ = Command::new("systemctl").args(["disable", "--now", "remo-host"]).status();
    let _ = std::fs::remove_file("/etc/systemd/system/remo-host.service");
    let _ = std::fs::remove_file("/etc/pam.d/remo-host");
    let _ = Command::new("systemctl").arg("daemon-reload").status();
    println!("常駐サービスの登録を外しました。設定と証明書は {} に残っています。", config::home_dir().display());
    Ok(())
}

#[cfg(target_os = "macos")]
fn uninstall() -> Result<()> {
    let p = "/Library/LaunchDaemons/tokyo.rider.remo-host.plist";
    let _ = std::process::Command::new("launchctl").args(["bootout", "system", p]).status();
    let _ = std::fs::remove_file(p);
    println!("常駐サービスの登録を外しました。設定と証明書は {} に残っています。", config::home_dir().display());
    Ok(())
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn uninstall() -> Result<()> {
    bail!("この OS ではアンインストーラーを使ってください")
}
