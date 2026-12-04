//! 内蔵の画面サーバー(RFB / VNC 形式)
//!
//! Remo Frost の中で動き、同じ PC 内(127.0.0.1)からの接続だけを受け付ける。
//! ログインの関門は Remo Frost の HTTPS 側が受け持つので、ここでは認証しない。
//! 画面は変化したタイルだけを JPEG(Tight 形式)で送る。
//! クリップボードは拡張クリップボード(UTF-8)に対応し、日本語もそのまま通る。
use anyhow::{bail, Result};
use std::io::{BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// 画面 1 枚分(BGRA、左上から右下へ)
#[derive(Clone)]
pub struct Frame {
    pub w: u32,
    pub h: u32,
    pub bgra: Vec<u8>,
}

/// 画面の取り込み(接続ごとに 1 つ)
pub trait Capture: Send {
    fn grab(&mut self) -> Result<Frame>;
}

/// 入力とクリップボード(接続中の複数スレッドから使う)
pub trait Control: Send + Sync {
    fn pointer(&self, x: u16, y: u16, mask: u8);
    fn key(&self, keysym: u32, down: bool);
    fn set_clipboard(&self, text: &str);
    /// クリップボードが変わったら値が増える
    fn clipboard_seq(&self) -> u64;
    fn clipboard(&self) -> Option<String>;
    /// 接続が終わったら押しっぱなしのキーを離す
    fn release_all(&self) {}
}

pub type Factory = Arc<dyn Fn() -> Result<(Box<dyn Capture>, Arc<dyn Control>)> + Send + Sync>;

/// 127.0.0.1:port で待ち受ける(別スレッド)
pub fn spawn(port: u16, factory: Factory) -> Result<()> {
    let l = TcpListener::bind(("127.0.0.1", port))?;
    std::thread::Builder::new().name("rfb".into()).spawn(move || {
        for s in l.incoming().flatten() {
            let f = factory.clone();
            std::thread::spawn(move || {
                if let Err(e) = session(s, f) {
                    tracing::debug!("画面サーバー: 接続終了 {e}");
                }
            });
        }
    })?;
    tracing::info!("内蔵の画面サーバーを起動しました(127.0.0.1:{port})");
    Ok(())
}

/// 1 回だけ使う画面サーバーを 127.0.0.1 の空いているポートで開く(RDP の中継用)
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn serve_once(factory: Factory) -> Result<u16> {
    let l = TcpListener::bind(("127.0.0.1", 0))?;
    let port = l.local_addr()?.port();
    std::thread::Builder::new().name("rfb1".into()).spawn(move || {
        l.set_nonblocking(true).ok();
        let until = Instant::now() + Duration::from_secs(15);
        while Instant::now() < until {
            match l.accept() {
                Ok((s, _)) => {
                    s.set_nonblocking(false).ok();
                    if let Err(e) = session(s, factory) {
                        tracing::debug!("画面サーバー: 接続終了 {e}");
                    }
                    return;
                }
                Err(_) => std::thread::sleep(Duration::from_millis(20)),
            }
        }
        // 誰も来なかったときは RDP の接続を閉じる
        let _ = factory().map(|(c, _)| drop(c));
    })?;
    Ok(port)
}

const ENC_RAW: i32 = 0;
const ENC_TIGHT: i32 = 7;
const ENC_DESKTOP_SIZE: i32 = -223;
const ENC_EXT_CLIPBOARD: i32 = -1063131698; // 0xC0A1E5CE
const CB_TEXT: u32 = 1;
const CB_CAPS: u32 = 1 << 24;
const CB_REQUEST: u32 = 1 << 25;
const CB_PEEK: u32 = 1 << 26;
const CB_NOTIFY: u32 = 1 << 27;
const CB_PROVIDE: u32 = 1 << 28;
const TILE: u32 = 64;
const MIN_INTERVAL: Duration = Duration::from_millis(40);
/// noVNC の画質 0〜9 を JPEG 品質へ
const QUALITY: [u8; 10] = [15, 29, 41, 42, 62, 77, 79, 86, 92, 100];

enum Ev {
    Update { incremental: bool },
    Encodings(Vec<i32>),
    /// 相手から拡張クリップボードで「貼り付けたい内容がある」と来た
    ClipNotify,
    /// 相手から「こちらのクリップボードをください」と来た
    ClipRequest,
    Closed,
}

fn read_u8(r: &mut impl Read) -> Result<u8> {
    let mut b = [0u8; 1];
    r.read_exact(&mut b)?;
    Ok(b[0])
}
fn read_u16(r: &mut impl Read) -> Result<u16> {
    let mut b = [0u8; 2];
    r.read_exact(&mut b)?;
    Ok(u16::from_be_bytes(b))
}
fn read_u32(r: &mut impl Read) -> Result<u32> {
    let mut b = [0u8; 4];
    r.read_exact(&mut b)?;
    Ok(u32::from_be_bytes(b))
}
fn skip(r: &mut impl Read, n: usize) -> Result<()> {
    let mut b = vec![0u8; n];
    r.read_exact(&mut b)?;
    Ok(())
}

fn session(mut s: TcpStream, factory: Factory) -> Result<()> {
    s.set_nodelay(true)?;
    // 同じ PC 内からの接続だけ
    if !s.peer_addr()?.ip().is_loopback() {
        bail!("外部からの接続は受け付けません");
    }
    let (mut cap, ctl) = factory()?;
    let first = cap.grab()?;

    // ハンドシェイク(RFB 3.8、認証なし)
    s.write_all(b"RFB 003.008\n")?;
    let mut ver = [0u8; 12];
    s.read_exact(&mut ver)?;
    s.write_all(&[1, 1])?; // セキュリティ方式: None のみ
    let _ = read_u8(&mut s)?;
    s.write_all(&0u32.to_be_bytes())?;
    let _shared = read_u8(&mut s)?;
    let name = format!("Remo Frost ({})", crate::sys::pc_name());
    let mut init = vec![];
    init.extend((first.w as u16).to_be_bytes());
    init.extend((first.h as u16).to_be_bytes());
    // 32bpp, depth 24, little endian, true color, R=16 G=8 B=0
    init.extend([32, 24, 0, 1, 0, 255, 0, 255, 0, 255, 16, 8, 0, 0, 0, 0]);
    init.extend((name.len() as u32).to_be_bytes());
    init.extend(name.as_bytes());
    s.write_all(&init)?;

    let (tx, rx) = channel::<Ev>();
    let reader = s.try_clone()?;
    let ctl_r = ctl.clone();
    let rt = std::thread::spawn(move || {
        let _ = read_loop(reader, ctl_r, tx.clone());
        let _ = tx.send(Ev::Closed);
    });
    let r = write_loop(s, cap, &*ctl, rx, first);
    ctl.release_all();
    let _ = rt.join();
    r
}

/// クライアントからのメッセージを読む
fn read_loop(s: TcpStream, ctl: Arc<dyn Control>, tx: Sender<Ev>) -> Result<()> {
    let mut r = BufReader::new(s);
    loop {
        let t = read_u8(&mut r)?;
        match t {
            0 => skip(&mut r, 19)?, // SetPixelFormat(32bpp 前提で、色の並びは ServerInit のとおり)
            2 => {
                skip(&mut r, 1)?;
                let n = read_u16(&mut r)? as usize;
                let mut v = Vec::with_capacity(n);
                for _ in 0..n {
                    v.push(read_u32(&mut r)? as i32);
                }
                tx.send(Ev::Encodings(v))?;
            }
            3 => {
                let inc = read_u8(&mut r)? != 0;
                skip(&mut r, 8)?;
                tx.send(Ev::Update { incremental: inc })?;
            }
            4 => {
                let down = read_u8(&mut r)? != 0;
                skip(&mut r, 2)?;
                let k = read_u32(&mut r)?;
                ctl.key(k, down);
            }
            5 => {
                let mask = read_u8(&mut r)?;
                let x = read_u16(&mut r)?;
                let y = read_u16(&mut r)?;
                ctl.pointer(x, y, mask);
            }
            6 => {
                skip(&mut r, 3)?;
                let len = read_u32(&mut r)? as i32;
                if len >= 0 {
                    let mut b = vec![0u8; len.min(10 << 20) as usize];
                    r.read_exact(&mut b)?;
                    // 従来形式は Latin-1
                    let text: String = b.iter().map(|&c| c as char).collect();
                    ctl.set_clipboard(&text);
                } else {
                    let n = (-(len as i64)) as usize;
                    if n < 4 || n > (16 << 20) {
                        bail!("クリップボードのデータが不正です");
                    }
                    let mut b = vec![0u8; n];
                    r.read_exact(&mut b)?;
                    let flags = u32::from_be_bytes([b[0], b[1], b[2], b[3]]);
                    let action = flags & 0xFF00_0000;
                    if action & CB_CAPS != 0 {
                        // 相手の対応状況(特に使わない)
                    } else if action == CB_NOTIFY {
                        if flags & CB_TEXT != 0 {
                            tx.send(Ev::ClipNotify)?;
                        }
                    } else if action == CB_REQUEST {
                        tx.send(Ev::ClipRequest)?;
                    } else if action == CB_PEEK {
                        // 何もしない(変化時に Notify を送る)
                    } else if action == CB_PROVIDE && flags & CB_TEXT != 0 {
                        if let Some(t) = inflate_text(&b[4..]) {
                            ctl.set_clipboard(&t);
                        }
                    }
                }
            }
            150 => skip(&mut r, 9)?, // EnableContinuousUpdates(未使用)
            248 => skip(&mut r, 1)?, // ClientFence などは来ない想定だが念のため
            _ => bail!("未知のメッセージ {t}"),
        }
    }
}

fn inflate_text(z: &[u8]) -> Option<String> {
    use flate2::read::ZlibDecoder;
    let mut d = ZlibDecoder::new(z).take(16 << 20);
    let mut size = [0u8; 4];
    d.read_exact(&mut size).ok()?;
    let n = u32::from_be_bytes(size) as usize;
    let mut t = vec![0u8; n.min(16 << 20)];
    d.read_exact(&mut t).ok()?;
    while t.last() == Some(&0) {
        t.pop();
    }
    Some(String::from_utf8_lossy(&t).replace("\r\n", "\n"))
}

fn deflate_text(text: &str) -> Vec<u8> {
    use flate2::write::ZlibEncoder;
    let mut body = text.replace("\r\n", "\n").replace('\n', "\r\n").into_bytes();
    body.push(0);
    let mut e = ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    let _ = e.write_all(&(body.len() as u32).to_be_bytes());
    let _ = e.write_all(&body);
    e.finish().unwrap_or_default()
}

struct Opts {
    tight: bool,
    desktop_size: bool,
    ext_clip: bool,
    quality: u8,
}

fn write_loop(mut s: TcpStream, mut cap: Box<dyn Capture>, ctl: &dyn Control, rx: Receiver<Ev>, first: Frame) -> Result<()> {
    let mut o = Opts { tight: false, desktop_size: false, ext_clip: false, quality: QUALITY[6] };
    let (mut w, mut h) = (first.w, first.h);
    let mut prev: Option<Vec<u8>> = None;
    let mut cur = Some(first);
    let mut pending: Option<bool> = None; // Some(incremental)
    let mut last_send = Instant::now() - MIN_INTERVAL;
    let mut clip_seq = ctl.clipboard_seq();
    let mut caps_sent = false;

    loop {
        // イベントを待つ(更新要求があるときは短く待って画面を見に行く)
        let wait = if pending.is_some() { Duration::from_millis(15) } else { Duration::from_millis(250) };
        match rx.recv_timeout(wait) {
            Ok(Ev::Closed) => return Ok(()),
            Ok(Ev::Encodings(v)) => {
                o.tight = v.contains(&ENC_TIGHT);
                o.desktop_size = v.contains(&ENC_DESKTOP_SIZE);
                o.ext_clip = v.contains(&ENC_EXT_CLIPBOARD);
                if let Some(q) = v.iter().find(|e| (-32..=-23).contains(*e)) {
                    o.quality = QUALITY[(q + 32) as usize];
                }
                if o.ext_clip && !caps_sent {
                    caps_sent = true;
                    let flags = CB_TEXT | CB_CAPS | CB_REQUEST | CB_NOTIFY | CB_PROVIDE;
                    let mut m = vec![3, 0, 0, 0];
                    m.extend((-8i32).to_be_bytes());
                    m.extend(flags.to_be_bytes());
                    m.extend((10u32 << 20).to_be_bytes());
                    s.write_all(&m)?;
                }
            }
            Ok(Ev::Update { incremental }) => {
                pending = Some(pending.map(|p| p && incremental).unwrap_or(incremental));
            }
            Ok(Ev::ClipNotify) => {
                // 相手の内容を取りに行く
                let mut m = vec![3, 0, 0, 0];
                m.extend((-4i32).to_be_bytes());
                m.extend((CB_REQUEST | CB_TEXT).to_be_bytes());
                s.write_all(&m)?;
            }
            Ok(Ev::ClipRequest) => {
                if let Some(t) = ctl.clipboard() {
                    send_provide(&mut s, &t)?;
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return Ok(()),
        }

        // 接続先のクリップボードが変わったら知らせる
        let seq = ctl.clipboard_seq();
        if seq != clip_seq {
            clip_seq = seq;
            if o.ext_clip {
                let mut m = vec![3, 0, 0, 0];
                m.extend((-4i32).to_be_bytes());
                m.extend((CB_NOTIFY | CB_TEXT).to_be_bytes());
                s.write_all(&m)?;
            } else if let Some(t) = ctl.clipboard() {
                let latin: Vec<u8> = t.chars().map(|c| if (c as u32) < 256 { c as u8 } else { b'?' }).collect();
                let mut m = vec![3, 0, 0, 0];
                m.extend((latin.len() as u32).to_be_bytes());
                m.extend(latin);
                s.write_all(&m)?;
            }
        }

        let Some(incremental) = pending else { continue };
        if last_send.elapsed() < MIN_INTERVAL {
            continue;
        }
        let f = match cur.take() {
            Some(f) => f,
            None => match cap.grab() {
                Ok(f) => f,
                Err(e) => {
                    tracing::debug!("画面を取り込めません: {e}");
                    std::thread::sleep(Duration::from_millis(200));
                    continue;
                }
            },
        };
        let mut rects: Vec<Vec<u8>> = vec![];
        let mut full = !incremental || prev.is_none();
        if f.w != w || f.h != h {
            w = f.w;
            h = f.h;
            full = true;
            if o.desktop_size {
                let mut r = vec![];
                r.extend([0u8; 4]);
                r.extend((w as u16).to_be_bytes());
                r.extend((h as u16).to_be_bytes());
                r.extend(ENC_DESKTOP_SIZE.to_be_bytes());
                rects.push(r);
            }
        }
        let dirty = if full { vec![(0, 0, w, h)] } else { dirty_rects(prev.as_deref().unwrap(), &f) };
        if dirty.is_empty() {
            prev = Some(f.bgra);
            continue; // 変化なし。要求は保留のまま次の取り込みへ
        }
        for (x, y, rw, rh) in dirty {
            // 大きな領域はタイル単位に分けて送る(1 枚の JPEG が巨大にならないように)
            for (tx, ty, tw, th) in split(x, y, rw, rh, 256) {
                rects.push(encode_rect(&f, tx, ty, tw, th, &o));
            }
        }
        let mut m = vec![0u8, 0];
        m.extend((rects.len() as u16).to_be_bytes());
        for r in rects {
            m.extend(r);
        }
        s.write_all(&m)?;
        pending = None;
        last_send = Instant::now();
        prev = Some(f.bgra);
    }
}

fn send_provide(s: &mut TcpStream, text: &str) -> Result<()> {
    let z = deflate_text(text);
    let mut m = vec![3, 0, 0, 0];
    m.extend((-((4 + z.len()) as i32)).to_be_bytes());
    m.extend((CB_PROVIDE | CB_TEXT).to_be_bytes());
    m.extend(z);
    s.write_all(&m)?;
    Ok(())
}

/// 前の画面と比べて変わったタイルを、横につながる範囲ごとにまとめる
fn dirty_rects(prev: &[u8], f: &Frame) -> Vec<(u32, u32, u32, u32)> {
    let (w, h) = (f.w, f.h);
    let stride = (w * 4) as usize;
    let mut out = vec![];
    let mut ty = 0;
    while ty < h {
        let th = TILE.min(h - ty);
        let mut run: Option<(u32, u32)> = None;
        let mut tx = 0;
        while tx < w {
            let tw = TILE.min(w - tx);
            let mut changed = false;
            for row in ty..ty + th {
                let a = row as usize * stride + tx as usize * 4;
                let b = a + tw as usize * 4;
                if prev.get(a..b) != f.bgra.get(a..b) {
                    changed = true;
                    break;
                }
            }
            match (changed, run) {
                (true, None) => run = Some((tx, tw)),
                (true, Some((sx, sw))) => run = Some((sx, sw + tw)),
                (false, Some((sx, sw))) => {
                    out.push((sx, ty, sw, th));
                    run = None;
                }
                _ => {}
            }
            tx += TILE;
        }
        if let Some((sx, sw)) = run {
            out.push((sx, ty, sw, th));
        }
        ty += TILE;
    }
    out
}

fn split(x: u32, y: u32, w: u32, h: u32, max: u32) -> Vec<(u32, u32, u32, u32)> {
    let mut v = vec![];
    let mut yy = y;
    while yy < y + h {
        let hh = max.min(y + h - yy);
        let mut xx = x;
        while xx < x + w {
            let ww = max.min(x + w - xx);
            v.push((xx, yy, ww, hh));
            xx += max;
        }
        yy += max;
    }
    v
}

fn compact_len(n: usize, out: &mut Vec<u8>) {
    out.push((n & 0x7F) as u8 | if n > 0x7F { 0x80 } else { 0 });
    if n > 0x7F {
        out.push(((n >> 7) & 0x7F) as u8 | if n > 0x3FFF { 0x80 } else { 0 });
        if n > 0x3FFF {
            out.push((n >> 14) as u8);
        }
    }
}

fn encode_rect(f: &Frame, x: u32, y: u32, w: u32, h: u32, o: &Opts) -> Vec<u8> {
    let mut r = vec![];
    r.extend((x as u16).to_be_bytes());
    r.extend((y as u16).to_be_bytes());
    r.extend((w as u16).to_be_bytes());
    r.extend((h as u16).to_be_bytes());
    let stride = (f.w * 4) as usize;
    let px = |xx: u32, yy: u32| {
        let i = yy as usize * stride + xx as usize * 4;
        [f.bgra[i], f.bgra[i + 1], f.bgra[i + 2], f.bgra[i + 3]]
    };
    if !o.tight {
        // Raw(32bpp, little endian, R=16 G=8 B=0 → メモリ上は B,G,R,X)
        r.extend(ENC_RAW.to_be_bytes());
        for yy in y..y + h {
            let a = yy as usize * stride + x as usize * 4;
            r.extend(&f.bgra[a..a + w as usize * 4]);
        }
        return r;
    }
    r.extend(ENC_TIGHT.to_be_bytes());
    // 単色なら塗りつぶし
    let p0 = px(x, y);
    let solid = (y..y + h).all(|yy| {
        let a = yy as usize * stride + x as usize * 4;
        f.bgra[a..a + w as usize * 4].chunks_exact(4).all(|c| c[0] == p0[0] && c[1] == p0[1] && c[2] == p0[2])
    });
    if solid {
        r.push(0x80);
        r.extend([p0[2], p0[1], p0[0]]);
        return r;
    }
    let mut rgb = Vec::with_capacity((w * h * 3) as usize);
    for yy in y..y + h {
        let a = yy as usize * stride + x as usize * 4;
        for c in f.bgra[a..a + w as usize * 4].chunks_exact(4) {
            rgb.extend([c[2], c[1], c[0]]);
        }
    }
    let mut jpg = vec![];
    let enc = jpeg_encoder::Encoder::new(&mut jpg, o.quality);
    if enc.encode(&rgb, w as u16, h as u16, jpeg_encoder::ColorType::Rgb).is_err() {
        jpg.clear();
    }
    r.push(0x90);
    compact_len(jpg.len(), &mut r);
    r.extend(jpg);
    r
}

/// 動作確認用の画面(REMO_DEMO=1 のとき、どの OS でも使える)
pub mod demo {
    use super::*;
    use std::sync::Mutex;

    pub struct DemoCap {
        t: u32,
        state: Arc<DemoCtl>,
    }
    #[derive(Default)]
    pub struct DemoCtl {
        pub clip: Mutex<(u64, String)>,
        pub dots: Mutex<Vec<(u16, u16)>>,
        pub typed: Mutex<String>,
    }

    pub fn factory() -> Factory {
        let st = Arc::new(DemoCtl::default());
        Arc::new(move || {
            let c: Arc<dyn Control> = st.clone();
            Ok((Box::new(DemoCap { t: 0, state: st.clone() }) as Box<dyn Capture>, c))
        })
    }

    impl Capture for DemoCap {
        fn grab(&mut self) -> Result<Frame> {
            let (w, h) = if std::env::var("REMO_DEMO").as_deref() == Ok("portrait") { (720u32, 1600u32) } else { (1600u32, 900u32) };
            self.t = self.t.wrapping_add(1);
            let mut b = vec![0u8; (w * h * 4) as usize];
            for y in 0..h {
                for x in 0..w {
                    let i = ((y * w + x) * 4) as usize;
                    let left = x < 1000;
                    b[i] = if left { 120 } else { 60 };
                    b[i + 1] = (y * 255 / h) as u8 / 2;
                    b[i + 2] = if left { 30 } else { 140 };
                }
            }
            // 動く四角(更新の確認用)
            let bx = (self.t * 6) % (w - 80);
            for y in 20..80 {
                for x in bx..bx + 80 {
                    let i = ((y * w + x) * 4) as usize;
                    b[i..i + 3].copy_from_slice(&[255, 255, 255]);
                }
            }
            for &(dx, dy) in self.state.dots.lock().unwrap().iter() {
                for y in dy.saturating_sub(3)..(dy + 3).min(h as u16) {
                    for x in dx.saturating_sub(3)..(dx + 3).min(w as u16) {
                        let i = ((y as u32 * w + x as u32) * 4) as usize;
                        b[i..i + 3].copy_from_slice(&[0, 255, 255]);
                    }
                }
            }
            Ok(Frame { w, h, bgra: b })
        }
    }

    impl Control for DemoCtl {
        fn pointer(&self, x: u16, y: u16, mask: u8) {
            if mask & 1 != 0 {
                self.dots.lock().unwrap().push((x, y));
            }
        }
        fn key(&self, keysym: u32, down: bool) {
            if down && keysym == 0xff0d {
                // デモ: Enter で、それまでに打った文字を「接続先でコピーした」ことにする
                let t = format!("{}(コピー)", std::mem::take(&mut *self.typed.lock().unwrap()));
                self.local_copy(&t);
                return;
            }
            if down {
                let c = if keysym < 0x100 { char::from_u32(keysym) } else if keysym & 0xFF00_0000 == 0x0100_0000 { char::from_u32(keysym & 0xFF_FFFF) } else { None };
                if let Some(c) = c {
                    self.typed.lock().unwrap().push(c);
                }
                tracing::info!("デモ: キー {keysym:#x}");
            }
        }
        fn set_clipboard(&self, text: &str) {
            tracing::info!("デモ: クリップボード受信「{text}」");
            let mut c = self.clip.lock().unwrap();
            c.1 = text.to_string();
            // 受け取った内容は自分の変化として通知しない
        }
        fn clipboard_seq(&self) -> u64 {
            self.clip.lock().unwrap().0
        }
        fn clipboard(&self) -> Option<String> {
            Some(self.clip.lock().unwrap().1.clone())
        }
    }

    impl DemoCtl {
        /// テスト用: 接続先側でコピーしたことにする
        pub fn local_copy(&self, t: &str) {
            let mut c = self.clip.lock().unwrap();
            c.0 += 1;
            c.1 = t.to_string();
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn clip_roundtrip() {
        let z = super::deflate_text("こんにちは\n2行目");
        assert_eq!(super::inflate_text(&z).unwrap(), "こんにちは\n2行目");
    }
    #[test]
    fn compact() {
        let mut v = vec![];
        super::compact_len(10000, &mut v);
        assert_eq!(v, vec![0x90, 0x4E]);
    }
}
