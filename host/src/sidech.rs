//! 補助チャネル(画面とは別の通り道):音声とクリップボード
//!
//! - 音声:接続先で鳴っている音を、16bit・ステレオの PCM で送る
//! - クリップボード:画面サーバーが日本語を通せないとき(x11vnc や Mac の画面共有)に使う
//! Windows は内蔵の画面サーバーが日本語のコピペに対応しているので、ここでは音声だけ扱う。
use crate::config::Config;
use serde::Serialize;
use std::sync::mpsc::Receiver;

#[derive(Serialize, Clone, Default)]
pub struct Caps {
    pub audio: bool,
    pub clip: bool,
    /// 音声のサンプリング周波数(Hz)
    pub rate: u32,
    /// 使えないときの理由(画面に表示する)
    pub note: String,
}

/// 音声の取り込み。落とすと止まる
pub struct Audio {
    pub rate: u32,
    pub rx: Receiver<Vec<u8>>,
    _stop: Box<dyn Send>,
}

impl Audio {
    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn new(rate: u32, rx: Receiver<Vec<u8>>, stop: Box<dyn Send>) -> Self {
        Self { rate, rx, _stop: stop }
    }
}

pub fn caps(cfg: &Config) -> Caps {
    imp::caps(cfg)
}
pub fn clip_get(cfg: &Config) -> Option<String> {
    imp::clip_get(cfg)
}
pub fn clip_set(cfg: &Config, text: &str) {
    imp::clip_set(cfg, text)
}
pub fn audio_start(cfg: &Config) -> Option<Audio> {
    imp::audio_start(cfg)
}

/* ---------------- Linux ---------------- */
#[cfg(target_os = "linux")]
pub use imp::desktop_user;

#[cfg(target_os = "linux")]
mod imp {
    use super::*;
    use std::io::{Read, Write};
    use std::process::{Child, Command, Stdio};

    /// デスクトップを使っているユーザー(音声サーバーやデスクトップのプロセスの持ち主)
    pub fn desktop_user() -> Option<(String, u32)> {
        const KEYS: [&str; 12] = [
            "pipewire", "pulseaudio", "wireplumber", "xfce4-session", "lxsession", "lxqt-session", "gnome-session-b", "startplasma-x11", "mate-session", "cinnamon-sessio", "openbox", "budgie-desktop",
        ];
        let rd = std::fs::read_dir("/proc").ok()?;
        let mut best: Option<(usize, u32)> = None;
        for e in rd.flatten() {
            let Ok(comm) = std::fs::read_to_string(e.path().join("comm")) else { continue };
            let comm = comm.trim();
            let Some(rank) = KEYS.iter().position(|k| comm.starts_with(k)) else { continue };
            let Ok(st) = std::fs::read_to_string(e.path().join("status")) else { continue };
            let uid = st.lines().find(|l| l.starts_with("Uid:")).and_then(|l| l.split_whitespace().nth(1)).and_then(|u| u.parse::<u32>().ok());
            if let Some(uid) = uid.filter(|u| *u != 0) {
                if best.map(|(r, _)| rank < r).unwrap_or(true) {
                    best = Some((rank, uid));
                }
            }
        }
        let uid = best?.1;
        let passwd = std::fs::read_to_string("/etc/passwd").ok()?;
        let name = passwd.lines().find_map(|l| {
            let f: Vec<&str> = l.split(':').collect();
            (f.len() > 2 && f[2] == uid.to_string()).then(|| f[0].to_string())
        })?;
        Some((name, uid))
    }

    fn which(cmd: &str) -> bool {
        std::env::var_os("PATH")
            .map(|p| std::env::split_paths(&p).any(|d| d.join(cmd).is_file()))
            .unwrap_or(false)
    }

    fn clip_tool() -> Option<&'static str> {
        ["xclip", "xsel"].into_iter().find(|c| which(c))
    }

    fn x_cmd(cfg: &Config, tool: &str) -> Command {
        let mut c = Command::new(tool);
        c.env("DISPLAY", &cfg.display);
        if let Some(a) = crate::sys::find_xauthority(&cfg.display) {
            c.env("XAUTHORITY", a);
        }
        c
    }

    fn audio_tool() -> Option<&'static str> {
        ["parec", "pw-record"].into_iter().find(|c| which(c))
    }

    pub fn caps(_cfg: &Config) -> Caps {
        let mut notes = vec![];
        let clip = clip_tool().is_some();
        if !clip {
            notes.push("日本語のコピペには xclip が必要です(sudo apt install xclip)");
        }
        let audio = audio_tool().is_some() && desktop_user().is_some();
        if !audio {
            notes.push("音声には PulseAudio か PipeWire(parec / pw-record)が必要です");
        }
        Caps { audio, clip, rate: 48000, note: notes.join("。") }
    }

    pub fn clip_get(cfg: &Config) -> Option<String> {
        let tool = clip_tool()?;
        let mut c = x_cmd(cfg, tool);
        if tool == "xclip" {
            c.args(["-selection", "clipboard", "-o"]);
        } else {
            c.args(["--clipboard", "--output"]);
        }
        let out = c.stderr(Stdio::null()).output().ok()?;
        out.status.success().then(|| String::from_utf8_lossy(&out.stdout).to_string())
    }

    pub fn clip_set(cfg: &Config, text: &str) {
        let Some(tool) = clip_tool() else { return };
        let mut c = x_cmd(cfg, tool);
        if tool == "xclip" {
            c.args(["-selection", "clipboard", "-i"]);
        } else {
            c.args(["--clipboard", "--input"]);
        }
        if let Ok(mut ch) = c.stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() {
            if let Some(mut si) = ch.stdin.take() {
                let _ = si.write_all(text.as_bytes());
            }
            // xclip は貼り付け待ちのため裏で残る。終わりを待たない
            std::thread::spawn(move || {
                let _ = ch.wait();
            });
        }
    }

    struct Kill(Child);
    impl Drop for Kill {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    pub fn audio_start(_cfg: &Config) -> Option<Audio> {
        let tool = audio_tool()?;
        let (user, uid) = desktop_user()?;
        let rt = format!("/run/user/{uid}");
        let mut c = Command::new("runuser");
        c.args(["-u", &user, "--", tool]);
        if tool == "parec" {
            c.args(["--device=@DEFAULT_MONITOR@", "--format=s16le", "--rate=48000", "--channels=2", "--latency-msec=40"]);
        } else {
            c.args(["-P", "{ stream.capture.sink=true }", "--format=s16", "--rate=48000", "--channels=2", "-"]);
        }
        c.env("XDG_RUNTIME_DIR", &rt).env("PULSE_SERVER", format!("unix:{rt}/pulse/native"));
        let mut ch = c.stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
        let mut out = ch.stdout.take()?;
        let (tx, rx) = std::sync::mpsc::sync_channel::<Vec<u8>>(64);
        std::thread::spawn(move || {
            let mut buf = vec![0u8; 3840]; // 20ms 分
            while out.read_exact(&mut buf).is_ok() {
                match tx.try_send(buf.clone()) {
                    Ok(()) | Err(std::sync::mpsc::TrySendError::Full(_)) => {} // 詰まっていたら捨てる
                    Err(std::sync::mpsc::TrySendError::Disconnected(_)) => break,
                }
            }
        });
        Some(Audio { rate: 48000, rx, _stop: Box::new(Kill(ch)) })
    }
}

/* ---------------- Mac ---------------- */
#[cfg(target_os = "macos")]
mod imp {
    use super::*;
    use std::io::Write;
    use std::process::{Command, Stdio};

    /// 画面の前でログインしているユーザーの uid
    fn console_uid() -> Option<String> {
        let out = Command::new("stat").args(["-f", "%u", "/dev/console"]).output().ok()?;
        let u = String::from_utf8_lossy(&out.stdout).trim().to_string();
        (!u.is_empty() && u != "0").then_some(u)
    }

    pub fn caps(_cfg: &Config) -> Caps {
        Caps { audio: false, clip: console_uid().is_some(), rate: 0, note: "Mac の音声は今後対応します".into() }
    }

    pub fn clip_get(_cfg: &Config) -> Option<String> {
        let uid = console_uid()?;
        let out = Command::new("launchctl").args(["asuser", &uid, "pbpaste"]).output().ok()?;
        out.status.success().then(|| String::from_utf8_lossy(&out.stdout).to_string())
    }

    pub fn clip_set(_cfg: &Config, text: &str) {
        let Some(uid) = console_uid() else { return };
        if let Ok(mut ch) = Command::new("launchctl").args(["asuser", &uid, "pbcopy"]).stdin(Stdio::piped()).spawn() {
            if let Some(mut si) = ch.stdin.take() {
                let _ = si.write_all(text.as_bytes());
            }
            let _ = ch.wait();
        }
    }

    pub fn audio_start(_cfg: &Config) -> Option<Audio> {
        None
    }
}

/* ---------------- Android ---------------- */
#[cfg(target_os = "android")]
mod imp {
    use super::*;

    pub fn caps(_cfg: &Config) -> Caps {
        // コピペは画面の通り道(日本語可)で運ぶ
        let audio = crate::android::audio_available();
        Caps { audio, clip: false, rate: 0, note: if audio { String::new() } else { "この端末では音声を取り込めません(Android 10 以降で、録音の許可が必要です)".into() } }
    }
    pub fn clip_get(_cfg: &Config) -> Option<String> {
        None
    }
    pub fn clip_set(_cfg: &Config, _text: &str) {}
    pub fn audio_start(_cfg: &Config) -> Option<Audio> {
        crate::android::audio_start()
    }
}

/* ---------------- Windows ---------------- */
#[cfg(windows)]
mod imp {
    use super::*;

    pub fn caps(_cfg: &Config) -> Caps {
        Caps { audio: true, clip: false, rate: 0, note: String::new() }
    }
    pub fn clip_get(_cfg: &Config) -> Option<String> {
        None
    }
    pub fn clip_set(_cfg: &Config, _text: &str) {}
    pub fn audio_start(_cfg: &Config) -> Option<Audio> {
        crate::win::audio::start()
    }
}

/* ---------------- デモ(REMO_DEMO=1) ---------------- */
/// 動作確認用:440Hz の音を出す
pub fn demo_audio() -> Audio {
    let (tx, rx) = std::sync::mpsc::channel();
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let s2 = stop.clone();
    std::thread::spawn(move || {
        let mut t = 0f32;
        while !s2.load(std::sync::atomic::Ordering::SeqCst) {
            let mut b = Vec::with_capacity(3840);
            for _ in 0..960 {
                let v = ((t * 440.0 * std::f32::consts::TAU / 48000.0).sin() * 6000.0) as i16;
                b.extend(v.to_le_bytes());
                b.extend(v.to_le_bytes());
                t += 1.0;
            }
            if tx.send(b).is_err() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    });
    struct Stop(std::sync::Arc<std::sync::atomic::AtomicBool>);
    impl Drop for Stop {
        fn drop(&mut self) {
            self.0.store(true, std::sync::atomic::Ordering::SeqCst);
        }
    }
    Audio { rate: 48000, rx, _stop: Box::new(Stop(stop)) }
}
