//! RDP 接続(Linux:xrdp・FreeRDP shadow)
//!
//! Remo Frost(Host)が RDP のクライアントとして同じ PC 内の RDP サーバーにつなぎ、
//! 受け取った画面を内蔵の画面サーバー(RFB)の形で見る側に渡す。
//! 見る側(ブラウザ)は VNC のときと同じしくみのまま使える。
use crate::rfb::{Capture, Control, Factory, Frame};
use anyhow::{anyhow, bail, Context, Result};
use ironrdp_blocking::Framed;
use ironrdp_connector::{ClientConnector, ConnectionResult, Credentials, DesktopSize};
use ironrdp_graphics::image_processing::PixelFormat;
use ironrdp_input::{Database, MouseButton, MousePosition, Operation, Scancode, WheelRotations};
use ironrdp_pdu::gcc::{ConnectionType, KeyboardType};
use ironrdp_pdu::rdp::capability_sets::MajorPlatformType;
use ironrdp_pdu::rdp::client_info::{PerformanceFlags, TimezoneInfo};
use ironrdp_session::image::DecodedImage;
use ironrdp_session::{ActiveStage, ActiveStageBuilder, ActiveStageOutput};
use std::io::Write;
use std::net::TcpStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

type Tls = rustls::StreamOwned<rustls::ClientConnection, TcpStream>;

/// 同じ PC 内の RDP サーバーにログインし、画面の受け渡しを始める
pub fn connect(target: &str, user: &str, pass: &str, w: u16, h: u16) -> Result<Factory> {
    let tcp = TcpStream::connect(target).with_context(|| format!("RDP サーバー({target})に接続できません"))?;
    tcp.set_nodelay(true).ok();
    let client_addr = tcp.local_addr()?;
    let mut framed = Framed::new(tcp);
    let mut connector = ClientConnector::new(config(user, pass, w, h), client_addr);
    let should = ironrdp_blocking::connect_begin(&mut framed, &mut connector).map_err(|e| anyhow!("RDP の接続を始められません: {e}"))?;
    let tcp = framed.into_inner_no_leftover();
    let (tls, key) = tls_upgrade(tcp)?;
    let upgraded = ironrdp_blocking::mark_as_upgraded(should, &mut connector);
    let mut framed = Framed::new(tls);
    let host = target.rsplit_once(':').map(|(h, _)| h).unwrap_or(target).to_string();
    let result = ironrdp_blocking::connect_finalize(upgraded, connector, &mut framed, &mut NoNetwork, host.into(), key, None)
        .map_err(|e| {
            let s = e.to_string();
            if s.to_lowercase().contains("logon") || s.to_lowercase().contains("credssp") || s.contains("auth") {
                anyhow!("RDP サーバーでログインできませんでした(ユーザー名・パスワードを確認してください): {s}")
            } else {
                anyhow!("RDP の接続に失敗しました: {s}")
            }
        })?
        .into_connected()
        .map_err(|_| anyhow!("RDP サーバーが別の接続先へ転送しようとしました(未対応)"))?;
    Session::start(result, framed)
}

#[allow(deprecated)]
fn config(user: &str, pass: &str, w: u16, h: u16) -> ironrdp_connector::Config {
    ironrdp_connector::Config {
        credentials: Credentials::UsernamePassword { username: user.to_string(), password: pass.to_string() },
        domain: None,
        enable_tls: true,
        enable_credssp: true,
        enable_standard_rdp_security: false,
        keyboard_type: KeyboardType::IBM_ENHANCED,
        keyboard_subtype: 0,
        keyboard_layout: 0x0409,
        keyboard_functional_keys_count: 12,
        connection_type: ConnectionType::Lan,
        ime_file_name: String::new(),
        dig_product_id: String::new(),
        desktop_size: DesktopSize { width: w, height: h },
        monitor_layout: None,
        bitmap: None,
        client_build: 0,
        client_name: "Remo Frost".to_string(),
        client_dir: "C:\\Windows\\System32\\mstscax.dll".to_string(),
        platform: MajorPlatformType::UNIX,
        enable_server_pointer: false,
        request_data: None,
        autologon: true,
        enable_audio_playback: false,
        enable_audio_capture: false,
        compression_type: None,
        pointer_software_rendering: true,
        multitransport_flags: None,
        support_dyn_vc_gfx_protocol: false,
        performance_flags: PerformanceFlags::default(),
        desktop_scale_factor: 0,
        desktop_physical_size: None,
        desktop_orientation: None,
        device_scale_factor: None,
        monitor_extended_layout: None,
        relative_mouse_input: false,
        hardware_id: None,
        license_cache: None,
        timezone_info: TimezoneInfo::default(),
        alternate_shell: String::new(),
        work_dir: String::new(),
        remote_application_mode: false,
        rail_support_level: ironrdp_pdu::rdp::capability_sets::RailSupportLevel::empty(),
    }
}

/// CredSSP の Kerberos 用(同じ PC 内への NTLM ログインでは使わない)
struct NoNetwork;
impl ironrdp_connector::sspi::network_client::NetworkClient for NoNetwork {
    fn send(&self, _: &ironrdp_connector::sspi::generator::NetworkRequest) -> ironrdp_connector::sspi::Result<Vec<u8>> {
        Err(ironrdp_connector::sspi::Error::new(ironrdp_connector::sspi::ErrorKind::NoAuthenticatingAuthority, "network is not used"))
    }
}

/// 同じ PC 内の RDP サーバーの証明書は自己署名なので、中身は確かめずに受け入れる
#[derive(Debug)]
struct AcceptAny(Arc<rustls::crypto::CryptoProvider>);
impl rustls::client::danger::ServerCertVerifier for AcceptAny {
    fn verify_server_cert(
        &self,
        _: &rustls::pki_types::CertificateDer<'_>,
        _: &[rustls::pki_types::CertificateDer<'_>],
        _: &rustls::pki_types::ServerName<'_>,
        _: &[u8],
        _: rustls::pki_types::UnixTime,
    ) -> std::result::Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        Ok(rustls::client::danger::ServerCertVerified::assertion())
    }
    fn verify_tls12_signature(
        &self,
        m: &[u8],
        c: &rustls::pki_types::CertificateDer<'_>,
        d: &rustls::DigitallySignedStruct,
    ) -> std::result::Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(m, c, d, &self.0.signature_verification_algorithms)
    }
    fn verify_tls13_signature(
        &self,
        m: &[u8],
        c: &rustls::pki_types::CertificateDer<'_>,
        d: &rustls::DigitallySignedStruct,
    ) -> std::result::Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(m, c, d, &self.0.signature_verification_algorithms)
    }
    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

fn tls_upgrade(tcp: TcpStream) -> Result<(Tls, Vec<u8>)> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut cfg = rustls::ClientConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(AcceptAny(provider)))
        .with_no_client_auth();
    // CredSSP は TLS の鍵を使うので、セッションの再利用はしない
    cfg.resumption = rustls::client::Resumption::disabled();
    let conn = rustls::ClientConnection::new(Arc::new(cfg), "localhost".try_into()?)?;
    let mut tls = rustls::StreamOwned::new(conn, tcp);
    tls.flush()?;
    while tls.conn.is_handshaking() {
        tls.conn.complete_io(&mut tls.sock)?;
    }
    let cert = tls.conn.peer_certificates().and_then(|c| c.first()).context("RDP サーバーの証明書がありません")?;
    let (_, x) = x509_parser::parse_x509_certificate(cert).map_err(|e| anyhow!("RDP サーバーの証明書を読めません: {e}"))?;
    let key = x.public_key().subject_public_key.data.to_vec();
    Ok((tls, key))
}

/* ---------------- 接続中の受け渡し ---------------- */

struct Shared {
    frame: Mutex<Option<(u32, u32, Vec<u8>)>>,
    alive: AtomicBool,
    tx: Mutex<Sender<Vec<Operation>>>,
    mask: Mutex<u8>,
    shift: AtomicBool,
}

struct Session;

impl Session {
    fn start(result: ConnectionResult, framed: Framed<Tls>) -> Result<Factory> {
        let w = result.desktop_size.width;
        let h = result.desktop_size.height;
        let stage = ActiveStageBuilder {
            static_channels: result.static_channels,
            user_channel_id: result.user_channel_id,
            io_channel_id: result.io_channel_id,
            message_channel_id: result.message_channel_id,
            share_id: result.share_id,
            compression_type: result.compression_type,
            enable_server_pointer: result.enable_server_pointer,
            pointer_software_rendering: result.pointer_software_rendering,
        }
        .build();
        let image = DecodedImage::new(PixelFormat::BgrA32, w, h);
        let (tx, rx) = channel();
        let shared = Arc::new(Shared {
            frame: Mutex::new(Some((w as u32, h as u32, image.data().to_vec()))),
            alive: AtomicBool::new(true),
            tx: Mutex::new(tx),
            mask: Mutex::new(0),
            shift: AtomicBool::new(false),
        });
        let s2 = shared.clone();
        std::thread::Builder::new().name("rdp".into()).spawn(move || {
            if let Err(e) = run(stage, framed, image, rx, &s2) {
                tracing::info!("RDP 接続終了: {e}");
            }
            s2.alive.store(false, Ordering::SeqCst);
        })?;
        tracing::info!("RDP 接続開始({w}×{h})");
        let taken = Mutex::new(Some(shared));
        Ok(Arc::new(move || {
            let s = taken.lock().unwrap().take().ok_or_else(|| anyhow!("RDP の接続は 1 回だけ使えます"))?;
            Ok((Box::new(RdpCap(s.clone())) as Box<dyn Capture>, Arc::new(RdpCtl(s)) as Arc<dyn Control>))
        }))
    }
}

fn run(mut stage: ActiveStage, mut framed: Framed<Tls>, mut image: DecodedImage, rx: Receiver<Vec<Operation>>, sh: &Shared) -> Result<()> {
    framed.get_inner_mut().0.sock.set_read_timeout(Some(Duration::from_millis(15)))?;
    let mut db = Database::new();
    let mut dirty = false;
    let mut last_pub = std::time::Instant::now();
    loop {
        if !sh.alive.load(Ordering::SeqCst) {
            if let Ok(outs) = stage.graceful_shutdown() {
                for o in outs {
                    if let ActiveStageOutput::ResponseFrame(f) = o {
                        let _ = framed.write_all(&f);
                    }
                }
            }
            return Ok(());
        }
        // 見る側からの入力を送る
        let mut ops = vec![];
        while let Ok(o) = rx.try_recv() {
            ops.extend(o);
        }
        if !ops.is_empty() {
            let ev = db.apply(ops);
            let outs = stage.process_fastpath_input(&mut image, &ev).map_err(|e| anyhow!("{e}"))?;
            handle(outs, &mut framed, &mut dirty)?;
        }
        // 画面の更新を受け取る
        match framed.read_pdu() {
            Ok((action, payload)) => {
                let outs = stage.process(&mut image, action, &payload, framed.last_read_at()).map_err(|e| anyhow!("{e}"))?;
                if handle(outs, &mut framed, &mut dirty)? {
                    bail!("RDP サーバーが接続を終了しました");
                }
            }
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
            Err(e) => bail!("RDP の通信が切れました: {e}"),
        }
        // 画面を渡す(細かい更新が続くときは 30ms ごとにまとめる)
        if dirty && last_pub.elapsed() >= Duration::from_millis(30) {
            *sh.frame.lock().unwrap() = Some((image.width() as u32, image.height() as u32, image.data().to_vec()));
            dirty = false;
            last_pub = std::time::Instant::now();
        }
    }
}

/// 戻り値: 接続を終えるべきなら true
fn handle(outs: Vec<ActiveStageOutput>, framed: &mut Framed<Tls>, dirty: &mut bool) -> Result<bool> {
    for o in outs {
        match o {
            ActiveStageOutput::ResponseFrame(f) => framed.write_all(&f)?,
            ActiveStageOutput::GraphicsUpdate(_) => *dirty = true,
            ActiveStageOutput::Terminate(_) => return Ok(true),
            ActiveStageOutput::DeactivateAll => bail!("RDP サーバーが画面の作り直しを求めました(未対応)。もう一度接続してください"),
            _ => {}
        }
    }
    Ok(false)
}

struct RdpCap(Arc<Shared>);
impl Capture for RdpCap {
    fn grab(&mut self) -> Result<Frame> {
        if !self.0.alive.load(Ordering::SeqCst) {
            bail!("RDP の接続が終わりました");
        }
        let g = self.0.frame.lock().unwrap();
        let (w, h, d) = g.as_ref().context("画面がありません")?;
        Ok(Frame { w: *w, h: *h, bgra: d.clone() })
    }
}

impl Drop for RdpCap {
    fn drop(&mut self) {
        self.0.alive.store(false, Ordering::SeqCst);
    }
}

struct RdpCtl(Arc<Shared>);


impl RdpCtl {
    fn send(&self, ops: Vec<Operation>) {
        let _ = self.0.tx.lock().unwrap().send(ops);
    }
}

impl Control for RdpCtl {
    fn pointer(&self, x: u16, y: u16, mask: u8) {
        let mut prev = self.0.mask.lock().unwrap();
        let mut ops = vec![Operation::MouseMove(MousePosition { x, y })];
        for (bit, b) in [(1u8, MouseButton::Left), (2, MouseButton::Middle), (4, MouseButton::Right)] {
            if mask & bit != 0 && *prev & bit == 0 {
                ops.push(Operation::MouseButtonPressed(b));
            } else if mask & bit == 0 && *prev & bit != 0 {
                ops.push(Operation::MouseButtonReleased(b));
            }
        }
        for (bit, units, vertical) in [(8u8, 120i16, true), (16, -120, true), (32, -120, false), (64, 120, false)] {
            if mask & bit != 0 && *prev & bit == 0 {
                ops.push(Operation::WheelRotations(WheelRotations { is_vertical: vertical, rotation_units: units }));
            }
        }
        *prev = mask;
        self.send(ops);
    }

    fn key(&self, keysym: u32, down: bool) {
        if matches!(keysym, 0xffe1 | 0xffe2) {
            self.0.shift.store(down, Ordering::SeqCst);
        }
        if let Some(sc) = scancode(keysym) {
            // スマホの文字入力などは Shift を押さずに大文字・記号が来るので、必要なら Shift を足す
            let need = (0x21..0x7f).contains(&keysym) && shifted(keysym as u8);
            if down && need && !self.0.shift.load(Ordering::SeqCst) {
                let sh = Scancode::from_u8(false, 0x2a);
                self.send(vec![Operation::KeyPressed(sh), Operation::KeyPressed(sc), Operation::KeyReleased(sc), Operation::KeyReleased(sh)]);
                return;
            }
            if !down && need && !self.0.shift.load(Ordering::SeqCst) {
                return;
            }
            self.send(vec![if down { Operation::KeyPressed(sc) } else { Operation::KeyReleased(sc) }]);
            return;
        }
        // 英数字以外(日本語など)は文字として送る
        let ch = if (0x20..0x100).contains(&keysym) {
            char::from_u32(keysym)
        } else if keysym & 0xff00_0000 == 0x0100_0000 {
            char::from_u32(keysym & 0x00ff_ffff)
        } else {
            None
        };
        if let Some(c) = ch {
            self.send(vec![if down { Operation::UnicodeKeyPressed(c) } else { Operation::UnicodeKeyReleased(c) }]);
        }
    }

    fn set_clipboard(&self, _text: &str) {}
    fn clipboard_seq(&self) -> u64 {
        0
    }
    fn clipboard(&self) -> Option<String> {
        None
    }
    fn release_all(&self) {
        // 押しっぱなしのボタン・キーを離す
        let mut ops = vec![];
        for b in [MouseButton::Left, MouseButton::Middle, MouseButton::Right] {
            ops.push(Operation::MouseButtonReleased(b));
        }
        for k in [0x1d, 0x38, 0x2a, 0x36] {
            ops.push(Operation::KeyReleased(Scancode::from_u8(false, k)));
        }
        self.send(ops);
    }
}

/// X のキー番号(keysym)から、キーボードの位置(スキャンコード、US 配列)へ
fn scancode(k: u32) -> Option<Scancode> {
    let n = |c: u8| Some(Scancode::from_u8(false, c));
    let e = |c: u8| Some(Scancode::from_u8(true, c));
    match k {
        0xff1b => n(0x01),
        0xff08 => n(0x0e),
        0xff09 => n(0x0f),
        0xff0d | 0xff8d => n(0x1c),
        0xffe3 => n(0x1d),
        0xffe4 => e(0x1d),
        0xffe1 => n(0x2a),
        0xffe2 => n(0x36),
        0xffe9 | 0xffe7 => n(0x38),
        0xffea | 0xffe8 | 0xfe03 => e(0x38),
        0xffeb => e(0x5b),
        0xffec => e(0x5c),
        0xff67 => e(0x5d),
        0xffe5 => n(0x3a),
        0xff50 => e(0x47),
        0xff52 => e(0x48),
        0xff55 => e(0x49),
        0xff51 => e(0x4b),
        0xff53 => e(0x4d),
        0xff57 => e(0x4f),
        0xff54 => e(0x50),
        0xff56 => e(0x51),
        0xff63 => e(0x52),
        0xffff => e(0x53),
        0xff61 => e(0x37),
        0xff13 => n(0x45),
        0xff14 => n(0x46),
        0xffbe..=0xffc7 => n(0x3b + (k - 0xffbe) as u8),
        0xffc8 => n(0x57),
        0xffc9 => n(0x58),
        // 日本語キーボードのキー
        0xff2a => n(0x29),
        0xff23 => n(0x79),
        0xff22 => n(0x7b),
        0xff27 => n(0x70),
        0x20..=0x7e => ascii(k as u8).map(|c| Scancode::from_u8(false, c)),
        _ => None,
    }
}

/// US 配列で Shift が要る文字か
fn shifted(c: u8) -> bool {
    c.is_ascii_uppercase() || b"!@#$%^&*()_+{}:\"<>?~|".contains(&c)
}

/// US 配列で、その文字があるキー(Shift は見る側から別に届く)
fn ascii(c: u8) -> Option<u8> {
    const ROW1: &[u8] = b"1234567890-=";
    const ROW1S: &[u8] = b"!@#$%^&*()_+";
    const Q: &[u8] = b"qwertyuiop[]";
    const QS: &[u8] = b"QWERTYUIOP{}";
    const A: &[u8] = b"asdfghjkl;'";
    const AS: &[u8] = b"ASDFGHJKL:\"";
    const Z: &[u8] = b"zxcvbnm,./";
    const ZS: &[u8] = b"ZXCVBNM<>?";
    let find = |row: &[u8], base: u8| row.iter().position(|x| *x == c).map(|i| base + i as u8);
    match c {
        b' ' => Some(0x39),
        b'`' | b'~' => Some(0x29),
        b'\\' | b'|' => Some(0x2b),
        _ => find(ROW1, 0x02)
            .or_else(|| find(ROW1S, 0x02))
            .or_else(|| find(Q, 0x10))
            .or_else(|| find(QS, 0x10))
            .or_else(|| find(A, 0x1e))
            .or_else(|| find(AS, 0x1e))
            .or_else(|| find(Z, 0x2c))
            .or_else(|| find(ZS, 0x2c)),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn keys() {
        assert_eq!(super::ascii(b'a'), Some(0x1e));
        assert_eq!(super::ascii(b'A'), Some(0x1e));
        assert_eq!(super::ascii(b'!'), Some(0x02));
        assert_eq!(super::ascii(b'/'), Some(0x35));
        assert_eq!(super::ascii(b'm'), Some(0x32));
    }
}
