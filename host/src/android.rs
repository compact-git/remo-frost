//! Android 版 Remo Frost(端末の画面を見せる側)
//!
//! 画面の取り込み・タップなどの操作・クリップボード・音声は Kotlin(アプリ側)が受け持ち、
//! ここ(Rust)は PC 版と同じ Web 配信・ログイン・画面サーバー・ファイル転送を動かす。
//! 両者は JNI の関数(android/rust の remo_jni)でつながる。
use crate::config;
use crate::rfb::{self, Capture, Control, Frame};
use crate::sidech::Audio;
use anyhow::Result;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{channel, sync_channel, Receiver, Sender, SyncSender};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

const SCREEN_PORT: u16 = 15900;

struct State {
    frame: Mutex<Option<Arc<Frame>>>,
    events: Mutex<(Sender<String>, Option<Receiver<String>>)>,
    clip: Mutex<Option<String>>,
    clip_seq: AtomicU64,
    audio_tx: Mutex<Option<SyncSender<Vec<u8>>>>,
    audio_ok: AtomicBool,
    running: AtomicBool,
    screen_started: AtomicBool,
    error: Mutex<String>,
    home: Mutex<Option<PathBuf>>,
    viewers: AtomicU64,
}

static S: LazyLock<State> = LazyLock::new(|| {
    let (tx, rx) = channel();
    State {
        frame: Mutex::new(None),
        events: Mutex::new((tx, Some(rx))),
        clip: Mutex::new(None),
        clip_seq: AtomicU64::new(0),
        audio_tx: Mutex::new(None),
        audio_ok: AtomicBool::new(false),
        running: AtomicBool::new(false),
        screen_started: AtomicBool::new(false),
        error: Mutex::new(String::new()),
        home: Mutex::new(None),
        viewers: AtomicU64::new(0),
    }
});

fn home() -> PathBuf {
    S.home.lock().unwrap().clone().unwrap_or_else(|| PathBuf::from("/data/local/tmp/remo"))
}

/// 最初に1回呼ぶ:設定などを置くフォルダ(アプリ専用の領域)と端末の名前
pub fn init(home_dir: &str, device_name: &str) {
    let h = PathBuf::from(home_dir);
    let _ = std::fs::create_dir_all(&h);
    // SAFETY: アプリの起動直後、他のスレッドが環境変数を読む前に1回だけ設定する
    unsafe { std::env::set_var("REMO_HOME", &h) };
    *S.home.lock().unwrap() = Some(h.clone());
    crate::sys::set_pc_name(device_name);
    static LOG: std::sync::Once = std::sync::Once::new();
    LOG.call_once(|| {
        if let Ok(f) = std::fs::OpenOptions::new().create(true).append(true).open(h.join("remo-host.log")) {
            let _ = tracing_subscriber::fmt().with_target(false).with_ansi(false).with_writer(Mutex::new(f)).try_init();
        }
    });
}

/// サーバーを動かし始める(すでに動いていれば何もしない)。downloads は受け取ったファイルの既定の保存先
pub fn start(downloads: &str) -> Result<()> {
    if S.running.swap(true, Ordering::SeqCst) {
        return Ok(());
    }
    *S.error.lock().unwrap() = String::new();
    let home = home();
    let mut cfg = match config::load(&home) {
        Ok(c) => c,
        Err(e) => {
            S.running.store(false, Ordering::SeqCst);
            return Err(e);
        }
    };
    cfg.vnc = format!("127.0.0.1:{SCREEN_PORT}");
    if cfg.transfer_dir.is_empty() && !downloads.is_empty() {
        cfg.transfer_dir = downloads.to_string();
    }
    if !S.screen_started.swap(true, Ordering::SeqCst) {
        if let Err(e) = rfb::spawn(SCREEN_PORT, factory()) {
            S.screen_started.store(false, Ordering::SeqCst);
            S.running.store(false, Ordering::SeqCst);
            return Err(e);
        }
    }
    std::thread::Builder::new().name("remo-server".into()).spawn(move || {
        if let Err(e) = crate::serve::run_server(home, cfg, || {}) {
            tracing::error!("停止しました: {e:#}");
            *S.error.lock().unwrap() = format!("{e:#}");
        }
        S.running.store(false, Ordering::SeqCst);
    })?;
    Ok(())
}

pub fn stop() {
    crate::serve::request_stop();
}

pub fn running() -> bool {
    S.running.load(Ordering::SeqCst)
}

/// アプリの画面に出す情報(JSON)
pub fn status() -> String {
    let cfg = config::load(&home()).unwrap_or_default();
    let addrs: Vec<serde_json::Value> = crate::sys::addresses(&cfg).into_iter().map(|a| serde_json::json!({"label": a.label, "url": a.url})).collect();
    serde_json::json!({
        "running": running(),
        "error": S.error.lock().unwrap().clone(),
        "version": env!("CARGO_PKG_VERSION"),
        "name": crate::sys::pc_name(),
        "addresses": addrs,
        "setup": crate::sys::setup_url(&cfg),
        "password": !cfg.local_password.is_empty(),
        "user": cfg.local_user,
        "viewers": S.viewers.load(Ordering::SeqCst),
        "audio_wanted": S.audio_tx.lock().unwrap().is_some(),
    })
    .to_string()
}

/// ログイン用のパスワードを決める(ログイン名は remo)
pub fn set_password(pass: &str) -> Result<()> {
    let home = home();
    let mut cfg = config::load(&home).unwrap_or_default();
    if pass.chars().count() < 6 {
        anyhow::bail!("パスワードは 6 文字以上にしてください");
    }
    cfg.local_password = config::hash_password(pass);
    config::save(&home, &cfg)
}

/* ---------------- 画面(アプリが取り込んだ絵を受け取る) ---------------- */

/// RGBA(1 行 stride バイト)の画面を受け取る
pub fn push_frame(rgba: &[u8], w: u32, h: u32, stride: usize) {
    if w == 0 || h == 0 || rgba.len() < stride * (h as usize - 1) + w as usize * 4 {
        return;
    }
    let mut bgra = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h as usize {
        let row = &rgba[y * stride..y * stride + w as usize * 4];
        for p in row.chunks_exact(4) {
            bgra.extend_from_slice(&[p[2], p[1], p[0], 255]);
        }
    }
    *S.frame.lock().unwrap() = Some(Arc::new(Frame { w, h, bgra }));
}

struct Cap;
impl Capture for Cap {
    fn grab(&mut self) -> Result<Frame> {
        // 最初の絵が届くまでは少し待つ。届かなければ黒い画面を出す
        for _ in 0..50 {
            if let Some(f) = S.frame.lock().unwrap().clone() {
                return Ok((*f).clone());
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        Ok(Frame { w: 720, h: 1280, bgra: vec![0; 720 * 1280 * 4] })
    }
}

impl Drop for Cap {
    fn drop(&mut self) {
        S.viewers.fetch_sub(1, Ordering::SeqCst);
    }
}

/* ---------------- 操作(アプリに渡す) ---------------- */

/// アプリが受け取る操作。timeout_ms まで待って何もなければ None
/// 形式:「p x y ボタン」「k キー番号 1/0」「c 文字列」「r」(すべて離す)
pub fn next_event(timeout_ms: u64) -> Option<String> {
    let rx = S.events.lock().unwrap().1.take()?;
    let r = rx.recv_timeout(Duration::from_millis(timeout_ms)).ok();
    S.events.lock().unwrap().1 = Some(rx);
    r
}

fn send(ev: String) {
    let _ = S.events.lock().unwrap().0.send(ev);
}

struct Ctl;
impl Control for Ctl {
    fn pointer(&self, x: u16, y: u16, mask: u8) {
        send(format!("p {x} {y} {mask}"));
    }
    fn key(&self, keysym: u32, down: bool) {
        send(format!("k {keysym} {}", down as u8));
    }
    fn set_clipboard(&self, text: &str) {
        *S.clip.lock().unwrap() = Some(text.to_string());
        send(format!("c {text}"));
    }
    fn clipboard_seq(&self) -> u64 {
        S.clip_seq.load(Ordering::SeqCst)
    }
    fn clipboard(&self) -> Option<String> {
        S.clip.lock().unwrap().clone()
    }
    fn release_all(&self) {
        send("r".into());
    }
}

fn factory() -> rfb::Factory {
    Arc::new(|| {
        S.viewers.fetch_add(1, Ordering::SeqCst);
        Ok((Box::new(Cap) as Box<dyn Capture>, Arc::new(Ctl) as Arc<dyn Control>))
    })
}

/// 端末でコピーされた文字を見る側に渡す
pub fn set_device_clipboard(text: &str) {
    let mut c = S.clip.lock().unwrap();
    if c.as_deref() == Some(text) {
        return;
    }
    *c = Some(text.to_string());
    S.clip_seq.fetch_add(1, Ordering::SeqCst);
}

/* ---------------- 音声 ---------------- */

pub fn set_audio_available(ok: bool) {
    S.audio_ok.store(ok, Ordering::SeqCst);
}

pub fn audio_available() -> bool {
    S.audio_ok.load(Ordering::SeqCst)
}

/// 48kHz・16bit・ステレオの音を受け取る
pub fn push_audio(pcm: &[u8]) {
    if let Some(tx) = S.audio_tx.lock().unwrap().as_ref() {
        let _ = tx.try_send(pcm.to_vec());
    }
}

struct AudioStop;
impl Drop for AudioStop {
    fn drop(&mut self) {
        *S.audio_tx.lock().unwrap() = None;
    }
}

pub fn audio_start() -> Option<Audio> {
    if !audio_available() {
        return None;
    }
    let (tx, rx) = sync_channel(64);
    *S.audio_tx.lock().unwrap() = Some(tx);
    Some(Audio::new(48000, rx, Box::new(AudioStop)))
}

