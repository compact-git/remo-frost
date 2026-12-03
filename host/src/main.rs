//! Remo Frost(Host) — Remo Frost の見られる側に入れるプログラム
#![cfg_attr(windows, windows_subsystem = "windows")]
mod auth;
mod sidech;
mod transfer;
mod update;
#[cfg(target_os = "linux")]
mod rdp;
mod certs;
mod config;
mod rfb;
mod server;
mod sys;
#[cfg(windows)]
mod win;

use anyhow::{bail, Context, Result};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

const HELP: &str = "Remo Frost(Host) — Remo Frost の見られる側に入れるプログラム

使い方:
  remo-host status            接続用アドレス(別名・PC名・IP)と QR コードを表示
  remo-host set-name <名前>   分かりやすい別名を付ける(例: remo → https://remo.local:8443)
  remo-host clear-name        別名を消す(PC名と IP はそのまま使えます)
  remo-host set-password      Remo Frost 独自のパスワードを設定(ログイン名は remo)
  remo-host clear-password    独自のパスワードを消す
  remo-host install           常駐サービスとして登録して起動(管理者権限が必要)
  remo-host uninstall         常駐サービスを止めて登録を外す
  remo-host run               手動で起動(通常は install で常駐させます)
  remo-host version           バージョンを表示

データフォルダ: 環境変数 REMO_HOME(初期値 /var/lib/remo-host)
";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    #[cfg(windows)]
    {
        if args.is_empty() {
            // ダブルクリックで起動されたとき
            if let Err(e) = windows_double_click() {
                win::message_box(&format!("エラー: {e:#}"), false);
            }
            return;
        }
        if args[0] != "run" {
            win::attach_console();
        }
    }
    let cmd = args.first().map(String::as_str).unwrap_or("help");
    let r = match cmd {
        "run" => run().inspect_err(|e| tracing::error!("起動できませんでした: {e:#}")),
        "status" => status(),
        "set-name" => set_name(args.get(1).map(String::as_str)),
        "clear-name" => clear_name(),
        "set-password" => set_password(),
        "show-tray" => show_tray(),
        "clear-password" => clear_password(),
        "install" => install(),
        "uninstall" => uninstall(),
        "version" | "--version" | "-V" => {
            println!("Remo Frost(Host) {}", env!("CARGO_PKG_VERSION"));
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

/// ログファイル。2 MB を超えたら remo-host.old.log に回し(1 世代だけ残す)、新しく書き始める
struct RotLog {
    path: std::path::PathBuf,
    file: std::fs::File,
    size: u64,
}

impl RotLog {
    const MAX: u64 = 2 * 1024 * 1024;
    fn open(path: std::path::PathBuf) -> std::io::Result<Self> {
        let mut size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        if size > Self::MAX {
            let _ = std::fs::rename(&path, path.with_extension("old.log"));
            size = 0;
        }
        let file = std::fs::OpenOptions::new().create(true).append(true).open(&path)?;
        Ok(Self { path, file, size })
    }
}

impl std::io::Write for RotLog {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if self.size + buf.len() as u64 > Self::MAX {
            let _ = std::fs::rename(&self.path, self.path.with_extension("old.log"));
            if let Ok(f) = std::fs::OpenOptions::new().create(true).append(true).open(&self.path) {
                self.file = f;
                self.size = 0;
            }
        }
        let n = self.file.write(buf)?;
        self.size += n as u64;
        Ok(n)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.file.flush()
    }
}

fn run() -> Result<()> {
    let home = config::home_dir();
    std::fs::create_dir_all(&home).with_context(|| format!("{} を作れません(管理者権限が必要です)", home.display()))?;
    if cfg!(windows) {
        // Windows は画面のない常駐なので、ログはファイルへ
        let log = RotLog::open(home.join("remo-host.log"))?;
        tracing_subscriber::fmt().with_target(false).with_ansi(false).with_writer(Mutex::new(log)).init();
        // 予期しない停止も記録する
        std::panic::set_hook(Box::new(|i| tracing::error!("異常終了: {i}")));
        tracing::info!("Remo Frost {} を起動しています", env!("CARGO_PKG_VERSION"));
    } else {
        tracing_subscriber::fmt().with_target(false).init();
    }
    let _ = rustls::crypto::ring::default_provider().install_default();
    let cfg = config::load(&home)?;
    start_builtin_screen(&cfg)?;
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

        #[cfg(windows)]
        tray_watch();
        update::watch(|v| {
            #[cfg(windows)]
            win::tray::notify("Remo Frost の新しい版があります", &format!("v{v} が公開されています。タスクトレイのアイコンのメニューから、ダウンロードページを開けます。"));
            let _ = v;
        });
        tracing::info!("Remo Frost {} を起動しました(PC名: {})", env!("CARGO_PKG_VERSION"), sys::pc_name());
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

/// 内蔵の画面サーバー(Windows、またはデモ)
fn start_builtin_screen(cfg: &config::Config) -> Result<()> {
    let port: u16 = cfg.vnc.rsplit(':').next().and_then(|p| p.parse().ok()).unwrap_or(15900);
    if std::env::var("REMO_DEMO").is_ok() {
        return rfb::spawn(port, rfb::demo::factory());
    }
    #[cfg(windows)]
    {
        win::init_dpi();
        if win::monitors().is_empty() {
            tracing::warn!("モニターが見つかりません。モニターをつないでいない PC は、HDMI ダミープラグか仮想ディスプレイのドライバーを入れてください");
        }
        return rfb::spawn(port, win::factory());
    }
    #[allow(unreachable_code)]
    Ok(())
}

fn ask_password() -> Result<String> {
    let a = rpassword::prompt_password("新しいパスワード: ")?;
    if a.chars().count() < 8 {
        bail!("パスワードは 8 文字以上にしてください");
    }
    let b = rpassword::prompt_password("もう一度: ")?;
    if a != b {
        bail!("2 回の入力が一致しません");
    }
    Ok(a)
}

fn set_password() -> Result<()> {
    let home = config::home_dir();
    let mut cfg = config::load(&home)?;
    let p = ask_password()?;
    cfg.local_password = config::hash_password(&p);
    config::save(&home, &cfg)?;
    println!("独自のパスワードを設定しました。ログイン名「{}」とこのパスワードでも入れます。", cfg.local_user);
    restart_service();
    Ok(())
}

/// タスクトレイのアイコンを表示する設定に戻す(動いている Remo Frost が数秒で拾う)
fn show_tray() -> Result<()> {
    let home = config::home_dir();
    let mut c = config::load(&home)?;
    c.tray = true;
    config::save(&home, &c)
}

fn clear_password() -> Result<()> {
    let home = config::home_dir();
    let mut cfg = config::load(&home)?;
    cfg.local_password.clear();
    config::save(&home, &cfg)?;
    println!("独自のパスワードを消しました。");
    restart_service();
    Ok(())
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
    println!("Remo Frost(Host) {}", env!("CARGO_PKG_VERSION"));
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
    #[cfg(windows)]
    {
        let _ = hidden("schtasks", &["/End", "/TN", TASK]);
        std::thread::sleep(std::time::Duration::from_millis(800));
        let ok = hidden("schtasks", &["/Run", "/TN", TASK]);
        if ok {
            println!("Remo Frost を再起動しました。");
            return;
        }
    }
    #[cfg(target_os = "linux")]
    {
        let ok = std::process::Command::new("systemctl").args(["try-restart", "remo-host"]).status().map(|s| s.success()).unwrap_or(false);
        if ok {
            println!("Remo Frost を再起動しました。");
            return;
        }
    }
    #[cfg(target_os = "macos")]
    {
        let ok = std::process::Command::new("launchctl").args(["kickstart", "-k", "system/tokyo.rider.remo-host"]).status().map(|s| s.success()).unwrap_or(false);
        if ok {
            println!("Remo Frost を再起動しました。");
            return;
        }
    }
    println!("設定を反映するには Remo Frost を再起動してください。");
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

/// 動いている実行ファイルも置き換えられるよう、別名で書いてから入れ替える
#[cfg(unix)]
fn replace_binary(src: &std::path::Path, dest: &std::path::Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let tmp = dest.with_extension("new");
    std::fs::copy(src, &tmp)?;
    std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755))?;
    std::fs::rename(&tmp, dest)
}

#[cfg(target_os = "linux")]
fn install() -> Result<()> {
    use std::process::Command;
    let exe = std::env::current_exe()?;
    let dest = std::path::Path::new("/usr/local/bin/remo-host");
    if exe != dest {
        replace_binary(&exe, dest).context("/usr/local/bin に置けません(sudo で実行してください)")?;
    }
    let pam = if std::path::Path::new("/etc/pam.d/common-auth").exists() {
        "auth include common-auth\naccount include common-account\n"
    } else if std::path::Path::new("/etc/pam.d/system-auth").exists() {
        "auth include system-auth\naccount include system-auth\n"
    } else {
        "auth required pam_unix.so\naccount required pam_unix.so\n"
    };
    std::fs::write("/etc/pam.d/remo-host", format!("# Remo Frost のログイン照合\n{pam}"))?;
    let unit = "[Unit]\nDescription=Remo Frost(Host)\nAfter=network-online.target\nWants=network-online.target\n\n[Service]\nExecStart=/usr/local/bin/remo-host run\nRestart=always\nRestartSec=3\n\n[Install]\nWantedBy=multi-user.target\n";
    std::fs::write("/etc/systemd/system/remo-host.service", unit)?;
    let home = config::home_dir();
    std::fs::create_dir_all(&home)?;
    if !config::config_path(&home).exists() {
        config::save(&home, &config::Config::default())?;
    }
    Command::new("systemctl").arg("daemon-reload").status()?;
    // 動いている古い版があれば、新しい版で起動し直す
    let ok = Command::new("systemctl").args(["enable", "remo-host"]).status()?.success()
        && Command::new("systemctl").args(["restart", "remo-host"]).status()?.success();
    if !ok {
        bail!("サービスを起動できませんでした(journalctl -u remo-host で確認してください)");
    }
    println!("Remo Frost を常駐サービスとして登録しました。\n");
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
        replace_binary(&exe, dest).context("/usr/local/bin に置けません(sudo で実行してください)")?;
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
    println!("Remo Frost を常駐サービスとして登録しました。\n");
    status()
}

#[cfg(windows)]
const TASK: &str = "Remo Frost";
/// 以前の版で使っていた名前(入れ替え時に消す)
#[cfg(windows)]
const OLD_TASK: &str = "Remo Host";

/// 画面を出さずにコマンドを実行する
#[cfg(windows)]
fn hidden(cmd: &str, args: &[&str]) -> bool {
    use std::os::windows::process::CommandExt;
    std::process::Command::new(cmd).args(args).creation_flags(0x0800_0000).status().map(|s| s.success()).unwrap_or(false)
}

#[cfg(windows)]
fn install_dir() -> std::path::PathBuf {
    let pf = std::env::var("ProgramFiles").unwrap_or_else(|_| "C:\\Program Files".into());
    std::path::PathBuf::from(pf).join("RemoHost")
}

#[cfg(windows)]
fn installed_exe() -> std::path::PathBuf {
    install_dir().join("remo-host.exe")
}

/// 以前の版の名前(Remo Host)で登録したものを消す
#[cfg(windows)]
fn remove_old_names() {
    let _ = hidden("schtasks", &["/End", "/TN", OLD_TASK]);
    let _ = hidden("schtasks", &["/Delete", "/TN", OLD_TASK, "/F"]);
    let _ = hidden("netsh", &["advfirewall", "firewall", "delete", "rule", "name=Remo Host"]);
    let pd = std::env::var("ProgramData").unwrap_or_else(|_| "C:\\ProgramData".into());
    let _ = std::fs::remove_file(std::path::PathBuf::from(pd).join("Microsoft\\Windows\\Start Menu\\Programs\\Remo Host の接続先.url"));
}

/// ログの最後のエラーを、画面に出せる形で返す
#[cfg(windows)]
fn last_error(home: &std::path::Path) -> String {
    let log = home.join("remo-host.log");
    let text = std::fs::read_to_string(&log).unwrap_or_default();
    match text.lines().rev().take(30).find(|l| l.contains("ERROR")) {
        Some(l) => format!("理由: {}", l.split("ERROR").nth(1).unwrap_or(l).trim()),
        None => format!("詳しくは {} を確認してください。", log.display()),
    }
}

#[cfg(windows)]
fn task_exists() -> bool {
    hidden("schtasks", &["/Query", "/TN", TASK])
}

#[cfg(windows)]
fn create_task(exe: &std::path::Path) -> bool {
    let tr = format!("\"{}\" run", exe.display());
    hidden("schtasks", &["/Create", "/TN", TASK, "/TR", &tr, "/SC", "ONLOGON", "/RL", "HIGHEST", "/F"])
}

#[cfg(windows)]
fn delete_task() -> bool {
    hidden("schtasks", &["/Delete", "/TN", TASK, "/F"])
}

/// Remo Frost が動いているか(証明書の導入ページの待ち受けで判断)
#[cfg(windows)]
fn running(port: u16) -> bool {
    std::net::TcpStream::connect_timeout(&SocketAddr::from(([127, 0, 0, 1], port)), std::time::Duration::from_millis(500)).is_ok()
}

#[cfg(windows)]
fn shortcut_path() -> std::path::PathBuf {
    let pd = std::env::var("ProgramData").unwrap_or_else(|_| "C:\\ProgramData".into());
    std::path::PathBuf::from(pd).join("Microsoft\\Windows\\Start Menu\\Programs\\Remo Frost の接続先.url")
}

/// 設定で「表示する」になっていればトレイのアイコンを出す(あとから表示に戻したときも拾う)
#[cfg(windows)]
fn tray_watch() {
    std::thread::spawn(|| loop {
        if let Ok(cfg) = config::load(&config::home_dir()) {
            if cfg.tray && !win::tray::active() {
                let name = if cfg.alias.is_empty() { sys::pc_name() } else { format!("{}・{}", cfg.alias, sys::pc_name()) };
                win::tray::spawn(&format!("Remo Frost v{}({name})", env!("CARGO_PKG_VERSION")), tray_command, task_exists);
            }
        }
        std::thread::sleep(std::time::Duration::from_secs(3));
    });
}

#[cfg(windows)]
fn tray_command(cmd: u32) -> win::tray::After {
    use win::tray::*;
    let home = config::home_dir();
    match cmd {
        CMD_UPDATE => {
            win::open_url(update::PAGE);
            After::Keep
        }
        CMD_OPEN => {
            let port = config::load(&home).map(|c| c.http_port).unwrap_or(8480);
            win::open_url(&format!("http://localhost:{port}/"));
            After::Keep
        }
        CMD_AUTOSTART => {
            if task_exists() {
                if delete_task() {
                    win::message_box("Windows の起動時に自動で開始しないようにしました。\n\nいまの Remo Frost は動き続けます。止めるときはメニューの「Remo Frost を停止」を選んでください。", false);
                }
            } else {
                let exe = std::env::current_exe().unwrap_or_else(|_| installed_exe());
                if create_task(&exe) {
                    win::message_box("Windows の起動時(ログオン時)に自動で開始するようにしました。", false);
                } else {
                    win::message_box("自動で開始する設定にできませんでした。", false);
                }
            }
            After::Keep
        }
        CMD_TRAY => {
            if !win::message_box("タスクトレイのアイコンを消しますか?\n\nRemo Frost は動き続けます。もう一度アイコンを出すには、Remo Frost(remo-host.exe)をダブルクリックしてください。", true) {
                return After::Keep;
            }
            if let Ok(mut c) = config::load(&home) {
                c.tray = false;
                let _ = config::save(&home, &c);
            }
            After::Remove
        }
        CMD_STOP => {
            let auto = task_exists();
            let note = if auto { "次にログオンしたときに、また自動で開始します。" } else { "もう一度使うときは、Remo Frost(remo-host.exe)をダブルクリックしてください。" };
            if win::message_box(&format!("Remo Frost を停止しますか?\n接続中の画面は切断されます。\n\n{note}"), true) {
                tracing::info!("タスクトレイから停止しました");
                return After::Exit;
            }
            After::Keep
        }
        CMD_UNINSTALL => {
            if !win::message_box("Remo Frost をアンインストールしますか?\n\n自動で開始する設定、ファイアウォールの設定、スタートメニューの項目を消して、Remo Frost を停止します。設定と証明書は残ります。", true) {
                return After::Keep;
            }
            let _ = delete_task();
            remove_old_names();
            let _ = hidden("netsh", &["advfirewall", "firewall", "delete", "rule", "name=Remo Frost"]);
            let _ = std::fs::remove_file(shortcut_path());
            // 実行中の exe は自分では消せないので、終了後に消す
            let dir = install_dir();
            let cmdline = format!("ping -n 3 127.0.0.1 >nul & rmdir /s /q \"{}\"", dir.display());
            {
                use std::os::windows::process::CommandExt;
                let _ = std::process::Command::new("cmd").args(["/C", &cmdline]).creation_flags(0x0800_0000).spawn();
            }
            win::message_box("Remo Frost をアンインストールしました。", false);
            After::Exit
        }
        _ => After::Keep,
    }
}

#[cfg(windows)]
fn windows_double_click() -> Result<()> {
    let inst = installed_exe();
    if !inst.exists() {
        if win::message_box(
            "Remo Frost をこの PC にインストールしますか?\n\nインストールすると、ほかの端末のブラウザからこの PC の画面を操作できるようになります(同じ LAN 内のみ)。",
            true,
        ) && !win::run_as_admin("install")
        {
            bail!("管理者として実行できませんでした");
        }
        return Ok(());
    }
    // インストール済みのものと違う exe を開いたときは、置き換えるか確かめる
    let me = std::env::current_exe()?;
    let same = std::fs::canonicalize(&me).ok() == std::fs::canonicalize(&inst).ok();
    if !same && std::fs::read(&me).ok() != std::fs::read(&inst).ok() {
        if win::message_box(
            &format!("この PC には別の版の Remo Frost が入っています。\n\nこの版(v{})に置き換えますか?\n設定と証明書はそのまま引き継ぎます。", env!("CARGO_PKG_VERSION")),
            true,
        ) {
            if !win::run_as_admin("install") {
                bail!("管理者として実行できませんでした");
            }
            return Ok(());
        }
    }
    let home = config::home_dir();
    let mut cfg = config::load(&home)?;
    // タスクトレイのアイコンを消していたら、出すか確かめる(動いている Remo Frost が数秒で拾う)
    if !cfg.tray && win::message_box("タスクトレイに Remo Frost のアイコンを表示しますか?", true) {
        cfg.tray = true;
        if config::save(&home, &cfg).is_err() {
            // 設定ファイルは管理者でないと書けないことがある
            let _ = win::run_exe_as_admin(&inst, "show-tray");
        }
    }
    // 止まっていたら起動する
    if !running(cfg.http_port) {
        if task_exists() {
            let _ = hidden("schtasks", &["/Run", "/TN", TASK]);
        } else if !win::run_exe_as_admin(&inst, "run") {
            bail!("Remo Frost を起動できませんでした");
        }
        for _ in 0..40 {
            if running(cfg.http_port) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(300));
        }
        if !running(cfg.http_port) {
            bail!("Remo Frost を起動できませんでした。\n\n{}", last_error(&home));
        }
    }
    win::open_url(&format!("http://localhost:{}/", cfg.http_port));
    Ok(())
}

#[cfg(windows)]
fn install() -> Result<()> {
    let dir = install_dir();
    // 管理者でなければ、管理者としてやり直す
    if std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(dir.join(".w"), b"")).is_err() {
        if win::run_as_admin("install") {
            return Ok(());
        }
        bail!("管理者権限が必要です");
    }
    let _ = std::fs::remove_file(dir.join(".w"));
    let dest = dir.join("remo-host.exe");
    let exe = std::env::current_exe()?;
    remove_old_names();
    let _ = hidden("schtasks", &["/End", "/TN", TASK]);
    if exe != dest {
        let me = std::process::id().to_string();
        let _ = hidden("taskkill", &["/F", "/IM", "remo-host.exe", "/FI", &format!("PID ne {me}")]);
        std::thread::sleep(std::time::Duration::from_millis(800));
        std::fs::copy(&exe, &dest).context("Program Files に置けません")?;
    }
    let d = dest.to_string_lossy().to_string();
    let _ = hidden("netsh", &["advfirewall", "firewall", "delete", "rule", "name=Remo Frost"]);
    hidden(
        "netsh",
        &["advfirewall", "firewall", "add", "rule", "name=Remo Frost", "dir=in", "action=allow", &format!("program={d}"), "remoteip=localsubnet", "enable=yes", "profile=any"],
    );
    let home = config::home_dir();
    std::fs::create_dir_all(&home)?;
    if !config::config_path(&home).exists() {
        config::save(&home, &config::Config::default())?;
    }
    if !create_task(&dest) {
        bail!("自動起動の登録に失敗しました");
    }
    let cfg = config::load(&home)?;
    let _ = std::fs::write(shortcut_path(), format!("[InternetShortcut]\r\nURL=http://localhost:{}/\r\n", cfg.http_port));
    hidden("schtasks", &["/Run", "/TN", TASK]);
    let mut ok = false;
    for _ in 0..40 {
        if running(cfg.http_port) {
            ok = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(300));
    }
    if !ok {
        bail!("インストールはできましたが、Remo Frost が起動しませんでした。\n\n{}", last_error(&home));
    }
    win::open_url(&format!("http://localhost:{}/", cfg.http_port));
    win::message_box(
        "Remo Frost をインストールしました。\n\nブラウザに接続用のアドレスと QR コードが表示されます。\nあとで見るときは、スタートメニューの「Remo Frost の接続先」を開いてください。",
        false,
    );
    Ok(())
}

#[cfg(windows)]
fn uninstall() -> Result<()> {
    remove_old_names();
    let _ = hidden("schtasks", &["/End", "/TN", TASK]);
    let ok = hidden("schtasks", &["/Delete", "/TN", TASK, "/F"]);
    let _ = hidden("netsh", &["advfirewall", "firewall", "delete", "rule", "name=Remo Frost"]);
    let _ = std::fs::remove_file(shortcut_path());
    let me = std::process::id().to_string();
    let _ = hidden("taskkill", &["/F", "/IM", "remo-host.exe", "/FI", &format!("PID ne {me}")]);
    if !ok {
        bail!("登録を外せませんでした(管理者として実行してください)");
    }
    println!("自動起動の登録を外しました。設定と証明書は {} に残っています。", config::home_dir().display());
    Ok(())
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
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

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn uninstall() -> Result<()> {
    bail!("この OS ではアンインストーラーを使ってください")
}
