//! Web アプリの配信(HTTPS)、ログイン、画面の橋渡し(WebSocket)、証明書の導入ページ(HTTP)
use crate::auth::{self, Sessions};
use crate::certs::{Ca, Resolver};
use crate::config::Config;
use crate::sys;
use axum::body::Body;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{ConnectInfo, Query, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use futures_util::{SinkExt, StreamExt};
use rust_embed::RustEmbed;
use serde::Deserialize;
use serde_json::json;
use std::net::SocketAddr;
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

#[derive(RustEmbed)]
#[folder = "../web/dist"]
struct Assets;

pub struct App {
    pub cfg: Config,
    pub sessions: Sessions,
    pub ca: Ca,
    pub resolver: Arc<Resolver>,
    /// ファイル転送の保存先(空なら既定)と1ファイルの上限(MB)。画面から変えられる
    pub xfer: std::sync::Mutex<(String, u64)>,
    pub home: std::path::PathBuf,
    /// 画面接続に失敗した理由(ユーザーごと、見る側に伝えるため)
    pub last_error: std::sync::Mutex<std::collections::HashMap<String, String>>,
}
type S = State<Arc<App>>;

const COOKIE: &str = "remo_s";

fn token_from(h: &HeaderMap) -> Option<String> {
    let c = h.get(header::COOKIE)?.to_str().ok()?;
    c.split(';').map(str::trim).find_map(|kv| kv.strip_prefix(&format!("{COOKIE}=")).map(str::to_string))
}

fn current_user(app: &App, h: &HeaderMap) -> Option<String> {
    token_from(h).and_then(|t| app.sessions.user(&t))
}

fn no_store(mut r: Response) -> Response {
    r.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

fn err(code: StatusCode, msg: &str) -> Response {
    no_store((code, Json(json!({ "ok": false, "error": msg }))).into_response())
}

/// 同じページからの接続かを確かめる(他サイトからの乗っ取り対策)
fn same_origin(h: &HeaderMap) -> bool {
    let Some(host) = h.get(header::HOST).and_then(|v| v.to_str().ok()) else { return false };
    match h.get(header::ORIGIN).and_then(|v| v.to_str().ok()) {
        Some(o) => o.strip_prefix("https://").map(|rest| rest == host).unwrap_or(false),
        None => true,
    }
}

pub fn https_router(app: Arc<App>) -> Router {
    Router::new()
        .route("/api/info", get(info))
        .route("/api/login", post(login))
        .route("/api/logout", post(logout))
        .route("/api/session", get(session))
        .route("/api/monitors", get(monitors))
        .route("/ws/vnc", get(ws_vnc))
        .route("/ws/aux", get(ws_aux))
        .route("/api/last-error", get(last_error))
        .route("/api/files", get(files_list))
        .route("/api/files/settings", post(files_settings))
        .route("/api/files/upload", post(files_upload))
        .route("/api/files/get", get(files_get))
        .route("/remo-ca.crt", get(ca_der))
        .route("/remo-ca.pem", get(ca_pem))
        .route("/remo-ca.mobileconfig", get(ca_profile))
        .route("/qr.svg", get(qr_svg))
        .fallback(get(static_file))
        .with_state(app)
}

pub fn http_router(app: Arc<App>) -> Router {
    Router::new()
        .route("/", get(setup_page))
        .route("/api/info", get(info))
        .route("/remo-ca.crt", get(ca_der))
        .route("/remo-ca.pem", get(ca_pem))
        .route("/remo-ca.mobileconfig", get(ca_profile))
        .route("/qr.svg", get(qr_svg))
        .fallback(get(static_file))
        .with_state(app)
}

async fn info(State(app): S) -> Response {
    let cfg = &app.cfg;
    no_store(
        Json(json!({
            "app": "Remo Frost(Host)",
            "version": env!("CARGO_PKG_VERSION"),
            "pc": sys::pc_name(),
            "alias": cfg.alias,
            "addresses": sys::addresses(cfg),
            "setup": sys::setup_url(cfg),
            "https_port": cfg.https_port,
            "update": crate::update::newer(),
            "login_user": cfg!(target_os = "android").then(|| cfg.local_user.clone()),
            "os": std::env::consts::OS,
        }))
        .into_response(),
    )
}

#[derive(Deserialize)]
struct LoginReq {
    user: String,
    pass: String,
}

async fn login(State(app): S, ConnectInfo(peer): ConnectInfo<SocketAddr>, h: HeaderMap, Json(r): Json<LoginReq>) -> Response {
    if !same_origin(&h) {
        return err(StatusCode::FORBIDDEN, "不正なアクセスです");
    }
    let ip = peer.ip();
    if let Some(s) = app.sessions.locked(ip) {
        return err(StatusCode::TOO_MANY_REQUESTS, &format!("失敗が続いたため、{s} 秒後にもう一度お試しください"));
    }
    let user = r.user.trim().to_string();
    let local = !app.cfg.local_password.is_empty() && user.eq_ignore_ascii_case(&app.cfg.local_user);
    if !local && !app.cfg.allowed_users.is_empty() && !app.cfg.allowed_users.iter().any(|u| u.eq_ignore_ascii_case(&user)) {
        app.sessions.record(ip, false);
        return err(StatusCode::UNAUTHORIZED, "ユーザー名かパスワードが違います");
    }
    let (u2, p2, c2) = (user.clone(), r.pass.clone(), app.cfg.clone());
    let res = tokio::task::spawn_blocking(move || auth::verify(&c2, &u2, &p2)).await.unwrap_or(Err("照合に失敗しました".into()));
    match res {
        Ok(true) => {
            app.sessions.record(ip, true);
            // OS のアカウントで入ったときだけ、RDP 用にパスワードを覚えておく
            let t = app.sessions.create(&user, (!local && cfg!(target_os = "linux")).then(|| r.pass.clone()));
            tracing::info!("ログイン: {user} ({ip})");
            let mut resp = Json(json!({ "ok": true, "user": user })).into_response();
            let c = format!("{COOKIE}={t}; Path=/; HttpOnly; Secure; SameSite=Strict; Max-Age=43200");
            resp.headers_mut().insert(header::SET_COOKIE, HeaderValue::from_str(&c).unwrap());
            no_store(resp)
        }
        Ok(false) => {
            app.sessions.record(ip, false);
            tracing::warn!("ログイン失敗: {user} ({ip})");
            tokio::time::sleep(std::time::Duration::from_millis(600)).await;
            err(StatusCode::UNAUTHORIZED, "ユーザー名かパスワードが違います")
        }
        Err(e) => {
            tracing::error!("ログイン照合エラー: {e}");
            err(StatusCode::INTERNAL_SERVER_ERROR, &format!("ログインを照合できません: {e}"))
        }
    }
}

async fn logout(State(app): S, h: HeaderMap) -> Response {
    if let Some(t) = token_from(&h) {
        app.sessions.remove(&t);
    }
    let mut resp = Json(json!({ "ok": true })).into_response();
    let c = format!("{COOKIE}=; Path=/; HttpOnly; Secure; SameSite=Strict; Max-Age=0");
    resp.headers_mut().insert(header::SET_COOKIE, HeaderValue::from_str(&c).unwrap());
    no_store(resp)
}

async fn session(State(app): S, h: HeaderMap) -> Response {
    let Some(user) = current_user(&app, &h) else { return err(StatusCode::UNAUTHORIZED, "ログインしてください") };
    let cfg = app.cfg.clone();
    let (probe, mons) = tokio::task::spawn_blocking(move || (sys::probe(&cfg), sys::monitors(&cfg))).await.unwrap_or_default();
    no_store(Json(json!({ "ok": true, "user": user, "probe": probe, "monitors": mons, "pc": sys::pc_name(), "alias": app.cfg.alias })).into_response())
}

async fn monitors(State(app): S, h: HeaderMap) -> Response {
    if current_user(&app, &h).is_none() {
        return err(StatusCode::UNAUTHORIZED, "ログインしてください");
    }
    let cfg = app.cfg.clone();
    let m = tokio::task::spawn_blocking(move || sys::monitors(&cfg)).await.unwrap_or_default();
    no_store(Json(json!({ "ok": true, "monitors": m })).into_response())
}

#[derive(Deserialize, Default)]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
struct ScreenQ {
    mode: Option<String>,
    w: Option<u16>,
    h: Option<u16>,
}

async fn ws_vnc(State(app): S, h: HeaderMap, Query(q): Query<ScreenQ>, ws: WebSocketUpgrade) -> Response {
    if !same_origin(&h) {
        return err(StatusCode::FORBIDDEN, "不正なアクセスです");
    }
    let Some(user) = current_user(&app, &h) else { return err(StatusCode::UNAUTHORIZED, "ログインしてください") };
    app.last_error.lock().unwrap().remove(&user);
    if q.mode.as_deref() == Some("rdp") {
        let secret = token_from(&h).and_then(|t| app.sessions.secret(&t));
        return ws.protocols(["binary"]).on_upgrade(move |sock| async move { rdp_session(app, user, secret, q, sock).await });
    }
    let target = app.cfg.vnc.clone();
    ws.protocols(["binary"]).on_upgrade(move |sock| async move {
        tracing::info!("画面接続開始: {user} → {target}");
        if let Err(e) = bridge(sock, &target).await {
            tracing::warn!("画面接続エラー: {e}");
        }
        tracing::info!("画面接続終了: {user}");
    })
}

async fn last_error(State(app): S, h: HeaderMap) -> Response {
    let Some(user) = current_user(&app, &h) else { return err(StatusCode::UNAUTHORIZED, "ログインしてください") };
    let e = app.last_error.lock().unwrap().remove(&user);
    no_store(Json(json!({ "ok": true, "error": e })).into_response())
}

/// RDP サーバーに Remo Frost(Host)からログインし、内蔵の画面サーバーの形で中継する
#[cfg(target_os = "linux")]
async fn rdp_session(app: Arc<App>, user: String, secret: Option<String>, q: ScreenQ, mut sock: WebSocket) {
    let fail = |app: &App, msg: String| {
        tracing::warn!("RDP 接続エラー: {user}: {msg}");
        app.last_error.lock().unwrap().insert(user.clone(), msg);
    };
    let Some(pass) = secret else {
        fail(&app, "RDP では、接続先の OS のアカウント(ユーザー名とパスワード)でログインし直してください".into());
        let _ = sock.send(Message::Close(None)).await;
        return;
    };
    let w = q.w.unwrap_or(1600).clamp(640, 3840) & !1;
    let hh = q.h.unwrap_or(900).clamp(480, 2160) & !1;
    let (target, u2) = (app.cfg.rdp.clone(), user.clone());
    let r = tokio::task::spawn_blocking(move || -> anyhow::Result<u16> {
        let f = crate::rdp::connect(&target, &u2, &pass, w, hh)?;
        crate::rfb::serve_once(f)
    })
    .await
    .map_err(anyhow::Error::from)
    .and_then(|r| r);
    match r {
        Ok(port) => {
            tracing::info!("画面接続開始(RDP): {user}");
            if let Err(e) = bridge(sock, &format!("127.0.0.1:{port}")).await {
                tracing::warn!("画面接続エラー: {e}");
            }
            tracing::info!("画面接続終了(RDP): {user}");
        }
        Err(e) => {
            fail(&app, format!("{e:#}"));
            let _ = sock.send(Message::Close(None)).await;
        }
    }
}

#[cfg(not(target_os = "linux"))]
async fn rdp_session(app: Arc<App>, user: String, _: Option<String>, _: ScreenQ, mut sock: WebSocket) {
    app.last_error.lock().unwrap().insert(user, "この OS の Remo Frost(Host)は RDP 接続に対応していません".into());
    let _ = sock.send(Message::Close(None)).await;
}

/// WebSocket ⇔ TCP(同じ PC 内の画面サーバー)をそのまま中継する
async fn bridge(sock: WebSocket, target: &str) -> anyhow::Result<()> {
    let (mut ws_tx, mut ws_rx) = sock.split();
    let tcp = match TcpStream::connect(target).await {
        Ok(t) => t,
        Err(e) => {
            let _ = ws_tx
                .send(Message::Close(Some(axum::extract::ws::CloseFrame { code: 4001, reason: "画面サーバーに接続できません".into() })))
                .await;
            return Err(e.into());
        }
    };
    tcp.set_nodelay(true)?;
    let (mut rd, mut wr) = tcp.into_split();
    let up = async {
        let mut buf = vec![0u8; 256 * 1024];
        loop {
            let n = rd.read(&mut buf).await?;
            if n == 0 {
                break;
            }
            ws_tx.send(Message::Binary(bytes::Bytes::copy_from_slice(&buf[..n]))).await?;
        }
        let _ = ws_tx.send(Message::Close(None)).await;
        anyhow::Ok(())
    };
    let down = async {
        while let Some(m) = ws_rx.next().await {
            match m? {
                Message::Binary(b) => wr.write_all(&b).await?,
                Message::Text(t) => wr.write_all(t.as_bytes()).await?,
                Message::Close(_) => break,
                _ => {}
            }
        }
        let _ = wr.shutdown().await;
        anyhow::Ok(())
    };
    tokio::select! {
        r = up => r?,
        r = down => r?,
    }
    Ok(())
}

async fn ca_der(State(app): S) -> Response {
    let mut r = Response::new(Body::from(app.ca.cert_der.clone()));
    let h = r.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/x-x509-ca-cert"));
    h.insert(header::CONTENT_DISPOSITION, HeaderValue::from_static("attachment; filename=\"remo-ca.crt\""));
    r
}

async fn ca_pem(State(app): S) -> Response {
    let mut r = Response::new(Body::from(app.ca.cert_pem.clone()));
    r.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("application/x-pem-file"));
    r.headers_mut().insert(header::CONTENT_DISPOSITION, HeaderValue::from_static("attachment; filename=\"remo-ca.pem\""));
    r
}

async fn ca_profile(State(app): S) -> Response {
    let mut r = Response::new(Body::from(app.ca.mobileconfig(&sys::pc_name())));
    r.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("application/x-apple-aspen-config"));
    r.headers_mut().insert(header::CONTENT_DISPOSITION, HeaderValue::from_static("attachment; filename=\"remo-ca.mobileconfig\""));
    r
}

#[derive(Deserialize)]
struct QrQ {
    text: String,
}

/// 自分のアドレス用の QR コード(SVG)
async fn qr_svg(State(app): S, Query(q): Query<QrQ>) -> Response {
    let cfg = &app.cfg;
    let mut prefixes: Vec<String> = sys::addresses(cfg).into_iter().map(|a| a.url).collect();
    for ip in sys::lan_ips() {
        prefixes.push(format!("http://{ip}:{}", cfg.http_port));
    }
    for n in [sys::pc_name(), cfg.alias.clone()] {
        if !n.is_empty() {
            prefixes.push(format!("http://{n}.local:{}", cfg.http_port));
        }
    }
    let allowed = prefixes.iter().any(|p| q.text.starts_with(p.as_str()));
    if !allowed || q.text.len() > 200 {
        return err(StatusCode::BAD_REQUEST, "このアドレスの QR コードは作れません");
    }
    match qrcode::QrCode::new(q.text.as_bytes()) {
        Ok(code) => {
            let svg = code
                .render::<qrcode::render::svg::Color>()
                .min_dimensions(220, 220)
                .dark_color(qrcode::render::svg::Color("#0b1a2b"))
                .light_color(qrcode::render::svg::Color("#ffffff"))
                .build();
            ([(header::CONTENT_TYPE, "image/svg+xml")], svg).into_response()
        }
        Err(_) => err(StatusCode::BAD_REQUEST, "QR コードを作れません"),
    }
}

fn asset(path: &str) -> Option<Response> {
    let f = Assets::get(path)?;
    let mime = mime_guess::from_path(path).first_or_octet_stream();
    let mut r = Response::new(Body::from(f.data.into_owned()));
    r.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_str(mime.as_ref()).unwrap());
    // 版を上げたときに古いものが残らないよう、画面の部品は毎回確かめさせる(画像だけ 1 時間)
    let cache = if path.ends_with(".png") || path.ends_with(".svg") { "public, max-age=3600" } else { "no-cache" };
    r.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
    r.headers_mut().insert("x-frame-options", HeaderValue::from_static("DENY"));
    r.headers_mut().insert("x-content-type-options", HeaderValue::from_static("nosniff"));
    Some(r)
}

async fn static_file(uri: Uri) -> Response {
    let p = uri.path().trim_start_matches('/');
    let p = if p.is_empty() { "index.html" } else { p };
    asset(p).unwrap_or_else(|| (StatusCode::NOT_FOUND, "見つかりません").into_response())
}

async fn setup_page() -> Response {
    asset("setup.html").unwrap_or_else(|| (StatusCode::NOT_FOUND, "見つかりません").into_response())
}

/* ---------------- 補助チャネル(音声・クリップボード) ---------------- */

static DEMO_CLIP: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());
fn demo() -> bool {
    std::env::var("REMO_DEMO").is_ok()
}

async fn ws_aux(State(app): S, h: HeaderMap, ws: WebSocketUpgrade) -> Response {
    if !same_origin(&h) {
        return err(StatusCode::FORBIDDEN, "不正なアクセスです");
    }
    if current_user(&app, &h).is_none() {
        return err(StatusCode::UNAUTHORIZED, "ログインしてください");
    }
    ws.on_upgrade(move |sock| async move {
        if let Err(e) = aux_session(app, sock).await {
            tracing::debug!("補助チャネル終了: {e}");
        }
    })
}

#[derive(Deserialize)]
struct AuxMsg {
    t: String,
    #[serde(default)]
    text: String,
    #[serde(default)]
    on: bool,
}

enum AuxOut {
    Rate(u32),
    Pcm(Vec<u8>),
}

async fn aux_session(app: Arc<App>, sock: WebSocket) -> anyhow::Result<()> {
    use std::sync::atomic::{AtomicBool, Ordering};
    let cfg = app.cfg.clone();
    let caps = if demo() {
        crate::sidech::Caps { audio: true, clip: true, rate: 48000, note: String::new() }
    } else {
        let c2 = cfg.clone();
        tokio::task::spawn_blocking(move || crate::sidech::caps(&c2)).await?
    };
    let (mut tx, mut rx) = sock.split();
    let mut hello = serde_json::to_value(&caps)?;
    hello["t"] = json!("caps");
    tx.send(Message::Text(hello.to_string().into())).await?;

    let (atx, mut arx) = tokio::sync::mpsc::channel::<AuxOut>(64);
    let mut audio_on: Option<Arc<AtomicBool>> = None;
    let mut tick = tokio::time::interval(std::time::Duration::from_millis(1500));
    let mut last_clip: Option<String> = None;
    let mut clip_seen = false;

    loop {
        tokio::select! {
            m = rx.next() => {
                let Some(m) = m else { break };
                let Message::Text(t) = m? else { continue };
                let Ok(msg) = serde_json::from_str::<AuxMsg>(&t) else { continue };
                match msg.t.as_str() {
                    "clip" if caps.clip => {
                        last_clip = Some(msg.text.clone());
                        if demo() {
                            tracing::info!("デモ: 補助チャネルでクリップボード受信「{}」", msg.text);
                            *DEMO_CLIP.lock().unwrap() = msg.text;
                        } else {
                            let c2 = cfg.clone();
                            tokio::task::spawn_blocking(move || crate::sidech::clip_set(&c2, &msg.text));
                        }
                    }
                    "audio" if caps.audio => {
                        if let Some(f) = audio_on.take() {
                            f.store(false, Ordering::SeqCst);
                        }
                        if msg.on {
                            let flag = Arc::new(AtomicBool::new(true));
                            audio_on = Some(flag.clone());
                            let (c2, atx2) = (cfg.clone(), atx.clone());
                            tokio::task::spawn_blocking(move || {
                                let a = if demo() { Some(crate::sidech::demo_audio()) } else { crate::sidech::audio_start(&c2) };
                                let Some(a) = a else {
                                    tracing::warn!("音声を開始できません");
                                    return;
                                };
                                tracing::info!("音声の送信を開始({} Hz)", a.rate);
                                // 最初に周波数を知らせる(4 バイト)
                                let _ = atx2.blocking_send(AuxOut::Rate(a.rate));
                                while flag.load(Ordering::SeqCst) {
                                    match a.rx.recv_timeout(std::time::Duration::from_millis(500)) {
                                        Ok(b) => {
                                            if atx2.blocking_send(AuxOut::Pcm(b)).is_err() {
                                                break;
                                            }
                                        }
                                        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                                        Err(_) => break,
                                    }
                                }
                                tracing::info!("音声の送信を終了");
                            });
                        }
                    }
                    _ => {}
                }
            }
            Some(o) = arx.recv() => match o {
                AuxOut::Rate(rate) => tx.send(Message::Text(json!({"t":"rate","rate":rate}).to_string().into())).await?,
                AuxOut::Pcm(b) => tx.send(Message::Binary(b.into())).await?,
            },
            _ = tick.tick(), if caps.clip => {
                let now = if demo() {
                    Some(DEMO_CLIP.lock().unwrap().clone())
                } else {
                    let c2 = cfg.clone();
                    tokio::task::spawn_blocking(move || crate::sidech::clip_get(&c2)).await.ok().flatten()
                };
                // 接続した時点の内容は送らない(空だったときも「空」として覚える。
                // そうしないと、接続後に初めてコピーした内容が送られない)
                if !clip_seen {
                    clip_seen = true;
                    last_clip = now;
                } else if let Some(now) = now {
                    if last_clip.as_deref() != Some(now.as_str()) {
                        last_clip = Some(now.clone());
                        tx.send(Message::Text(json!({"t":"clip","text":now}).to_string().into())).await?;
                    }
                }
            }
        }
    }
    if let Some(f) = audio_on {
        f.store(false, Ordering::SeqCst);
    }
    Ok(())
}

/* ---------------- ファイル転送 ---------------- */

fn xfer_dest(app: &App) -> (crate::transfer::Dest, u64) {
    let (dir, limit) = app.xfer.lock().unwrap().clone();
    (crate::transfer::dest(&dir), limit)
}

async fn files_list(State(app): S, h: HeaderMap) -> Response {
    if current_user(&app, &h).is_none() {
        return err(StatusCode::UNAUTHORIZED, "ログインしてください");
    }
    let custom = !app.xfer.lock().unwrap().0.is_empty();
    let (d, limit) = xfer_dest(&app);
    let dir = d.dir.clone();
    let files = tokio::task::spawn_blocking(move || crate::transfer::list(&dir)).await.unwrap_or_default();
    no_store(Json(json!({ "ok": true, "dir": d.dir.display().to_string(), "custom": custom, "limit_mb": limit, "files": files })).into_response())
}

#[derive(Deserialize)]
struct XferSettings {
    dir: String,
    limit_mb: u64,
}

async fn files_settings(State(app): S, h: HeaderMap, Json(b): Json<XferSettings>) -> Response {
    if !same_origin(&h) {
        return err(StatusCode::FORBIDDEN, "不正なアクセスです");
    }
    let Some(user) = current_user(&app, &h) else { return err(StatusCode::UNAUTHORIZED, "ログインしてください") };
    let dir = b.dir.trim().to_string();
    if !dir.is_empty() && !std::path::Path::new(&dir).is_absolute() {
        return err(StatusCode::BAD_REQUEST, "保存先はフルパスで入力してください(例: C:\\Users\\名前\\Desktop)");
    }
    let limit = b.limit_mb.clamp(1, 1024 * 1024);
    let d = crate::transfer::dest(&dir);
    if let Err(e) = crate::transfer::prepare(&d) {
        return err(StatusCode::BAD_REQUEST, &format!("そのフォルダは使えません: {e}"));
    }
    *app.xfer.lock().unwrap() = (dir.clone(), limit);
    // 設定ファイルにも残す(次の起動でも同じにする)
    if let Ok(mut c) = crate::config::load(&app.home) {
        c.transfer_dir = dir;
        c.transfer_limit_mb = limit;
        if let Err(e) = crate::config::save(&app.home, &c) {
            tracing::warn!("設定を保存できません: {e}");
        }
    }
    tracing::info!("ファイルの保存先を変更: {user} → {}(上限 {limit} MB)", d.dir.display());
    no_store(Json(json!({ "ok": true })).into_response())
}

#[derive(Deserialize)]
struct NameQ {
    name: String,
}

async fn files_upload(State(app): S, h: HeaderMap, Query(q): Query<NameQ>, body: Body) -> Response {
    if !same_origin(&h) {
        return err(StatusCode::FORBIDDEN, "不正なアクセスです");
    }
    let Some(user) = current_user(&app, &h) else { return err(StatusCode::UNAUTHORIZED, "ログインしてください") };
    let Some(name) = crate::transfer::clean_name(&q.name) else { return err(StatusCode::BAD_REQUEST, "ファイル名が正しくありません") };
    let (d, limit_mb) = xfer_dest(&app);
    let limit = limit_mb.saturating_mul(1024 * 1024);
    let declared = h.get(header::CONTENT_LENGTH).and_then(|v| v.to_str().ok()).and_then(|v| v.parse::<u64>().ok());
    if declared.is_some_and(|n| n > limit) {
        return err(StatusCode::PAYLOAD_TOO_LARGE, &format!("1ファイル {limit_mb} MB までです"));
    }
    if let Err(e) = crate::transfer::prepare(&d) {
        return err(StatusCode::INTERNAL_SERVER_ERROR, &format!("保存先のフォルダを作れません: {e}"));
    }
    let part = d.dir.join(format!(".{}.{}{}", name, std::process::id(), crate::transfer::PART));
    let r: Result<u64, (StatusCode, String)> = async {
        let mut f = tokio::fs::File::create(&part).await.map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, format!("保存できません: {e}")))?;
        let mut stream = body.into_data_stream();
        let mut n = 0u64;
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|_| (StatusCode::BAD_REQUEST, "送信が途中で止まりました".to_string()))?;
            n += chunk.len() as u64;
            if n > limit {
                return Err((StatusCode::PAYLOAD_TOO_LARGE, format!("1ファイル {limit_mb} MB までです")));
            }
            f.write_all(&chunk).await.map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, format!("保存できません(空き容量を確認してください): {e}")))?;
        }
        f.flush().await.map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, format!("保存できません: {e}")))?;
        Ok(n)
    }
    .await;
    match r {
        Ok(n) => {
            let fin = crate::transfer::unique(&d.dir, &name);
            if let Err(e) = tokio::fs::rename(&part, &fin).await {
                let _ = tokio::fs::remove_file(&part).await;
                return err(StatusCode::INTERNAL_SERVER_ERROR, &format!("保存できません: {e}"));
            }
            crate::transfer::give(&d, &fin);
            let saved = fin.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or(name);
            tracing::info!("ファイル受信: {user} → {}({n} バイト)", fin.display());
            no_store(Json(json!({ "ok": true, "name": saved, "dir": d.dir.display().to_string() })).into_response())
        }
        Err((code, msg)) => {
            let _ = tokio::fs::remove_file(&part).await;
            err(code, &msg)
        }
    }
}

async fn files_get(State(app): S, h: HeaderMap, Query(q): Query<NameQ>) -> Response {
    let Some(user) = current_user(&app, &h) else { return err(StatusCode::UNAUTHORIZED, "ログインしてください") };
    // 保存先フォルダの直下にあるファイルだけを出す
    let Some(name) = crate::transfer::clean_name(&q.name).filter(|n| *n == q.name) else { return err(StatusCode::BAD_REQUEST, "ファイル名が正しくありません") };
    let (d, _) = xfer_dest(&app);
    let path = d.dir.join(&name);
    let Ok(f) = tokio::fs::File::open(&path).await else { return err(StatusCode::NOT_FOUND, "ファイルが見つかりません") };
    let len = f.metadata().await.map(|m| m.len()).unwrap_or(0);
    tracing::info!("ファイル送信: {} → {user}", path.display());
    let stream = futures_util::stream::unfold(Some(f), |f| async move {
        let mut f = f?;
        let mut buf = vec![0u8; 256 * 1024];
        match f.read(&mut buf).await {
            Ok(0) => None,
            Ok(n) => {
                buf.truncate(n);
                Some((Ok::<_, std::io::Error>(bytes::Bytes::from(buf)), Some(f)))
            }
            Err(e) => Some((Err(e), None)),
        }
    });
    let enc: String = name.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect();
    let ascii: String = name.chars().map(|c| if c.is_ascii_graphic() && c != '"' && c != '\\' { c } else { '_' }).collect();
    let mut r = Response::new(Body::from_stream(stream));
    let hd = r.headers_mut();
    hd.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/octet-stream"));
    hd.insert(header::CONTENT_LENGTH, HeaderValue::from(len));
    if let Ok(v) = HeaderValue::from_str(&format!("attachment; filename=\"{ascii}\"; filename*=UTF-8''{enc}")) {
        hd.insert(header::CONTENT_DISPOSITION, v);
    }
    no_store(r)
}
