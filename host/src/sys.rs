//! PC 名・IP アドレス・名前の告知(mDNS)・画面サーバーの検出・モニター情報
use crate::config::Config;
use serde::Serialize;
use std::collections::BTreeSet;
use std::net::{IpAddr, SocketAddr, TcpStream};
use std::time::Duration;

/// PC 名(.local で使える形に整えたもの)
static NAME_OVERRIDE: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// 端末の名前を決める(Android 版:端末の機種名など。ホスト名が使えないため)
pub fn set_pc_name(name: &str) {
    let _ = NAME_OVERRIDE.set(name.to_string());
}

pub fn pc_name() -> String {
    let raw = NAME_OVERRIDE.get().cloned().unwrap_or_else(|| gethostname::gethostname().to_string_lossy().to_string());
    let first = raw.split('.').next().unwrap_or("remo").to_string();
    let s: String = first
        .to_ascii_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '-' })
        .collect();
    if s.is_empty() { "remo".into() } else { s }
}

/// LAN 側の IPv4 アドレス(ループバック・リンクローカル以外)
pub fn lan_ips() -> Vec<IpAddr> {
    let mut v: BTreeSet<IpAddr> = BTreeSet::new();
    if let Ok(ifs) = if_addrs::get_if_addrs() {
        for i in ifs {
            let ip = i.ip();
            if ip.is_loopback() || !matches!(i.oper_status, if_addrs::IfOperStatus::Up) {
                continue;
            }
            match ip {
                IpAddr::V4(a) if !a.is_link_local() => {
                    // Docker・Hyper-V・VirtualBox・VPN などの仮想アダプターは除く
                    let n = i.name.to_ascii_lowercase();
                    const SKIP: [&str; 12] = ["docker", "br-", "veth", "virbr", "vethernet", "virtualbox", "vmware", "hyper-v", "wsl", "bluetooth", "tailscale", "zerotier"];
                    if SKIP.iter().any(|k| n.starts_with(k) || n.contains(k)) {
                        continue;
                    }
                    v.insert(ip);
                }
                _ => {}
            }
        }
    }
    // 家庭の LAN でよく使うアドレスを先にする(192.168 → 10 → 172.16〜31 → その他)
    let mut out: Vec<IpAddr> = v.into_iter().collect();
    out.sort_by_key(|ip| match ip {
        IpAddr::V4(a) => {
            let o = a.octets();
            if o[0] == 192 && o[1] == 168 { 0 } else if o[0] == 10 { 1 } else if o[0] == 172 && (16..32).contains(&o[1]) { 2 } else { 3 }
        }
        _ => 4,
    });
    out
}

/// 接続用アドレスの一覧(別名・PC名・IP)
#[derive(Serialize, Clone)]
pub struct Address {
    pub kind: &'static str,
    pub label: String,
    pub url: String,
}

pub fn addresses(cfg: &Config) -> Vec<Address> {
    let port = cfg.https_port;
    let mut out = vec![];
    if !cfg.alias.is_empty() {
        out.push(Address { kind: "alias", label: "別名".into(), url: format!("https://{}.local:{port}", cfg.alias) });
    }
    out.push(Address { kind: "pc", label: "PC名".into(), url: format!("https://{}.local:{port}", pc_name()) });
    for ip in lan_ips() {
        out.push(Address { kind: "ip", label: "IP".into(), url: format!("https://{ip}:{port}") });
    }
    out
}

/// 証明書の導入ページ(HTTP)のアドレス。スマホの QR コードはこちらを指す
pub fn setup_url(cfg: &Config) -> Option<String> {
    lan_ips().first().map(|ip| format!("http://{ip}:{}", cfg.http_port))
}

/// 名前の告知(mDNS)。別名と PC 名の両方を告知する
pub struct Announcer {
    daemon: Option<mdns_sd::ServiceDaemon>,
}

impl Announcer {
    pub fn start(cfg: &Config) -> Self {
        let daemon = match mdns_sd::ServiceDaemon::new() {
            Ok(d) => d,
            Err(e) => {
                tracing::warn!("名前の告知(mDNS)を開始できません: {e}");
                return Self { daemon: None };
            }
        };
        let ips = lan_ips();
        let mut names = vec![pc_name()];
        if !cfg.alias.is_empty() {
            names.insert(0, cfg.alias.clone());
        }
        for n in &names {
            let host = format!("{n}.local.");
            match mdns_sd::ServiceInfo::new("_https._tcp.local.", &format!("Remo Frost {n}"), &host, &ips[..], cfg.https_port, None::<std::collections::HashMap<String, String>>) {
                Ok(info) => {
                    let info = if ips.is_empty() { info.enable_addr_auto() } else { info };
                    if let Err(e) = daemon.register(info) {
                        tracing::warn!("{host} を告知できません: {e}");
                    }
                }
                Err(e) => tracing::warn!("{host} を告知できません: {e}"),
            }
        }
        Self { daemon: Some(daemon) }
    }

    /// 同じ名前の機器がほかにいないか調べる(自分以外の IP が返ってきたら重複)
    pub fn check_conflict(&self, name: &str) -> Option<Vec<IpAddr>> {
        let d = self.daemon.as_ref()?;
        let mine: BTreeSet<IpAddr> = lan_ips().into_iter().collect();
        let rx = d.resolve_hostname(&format!("{name}.local."), Some(1500)).ok()?;
        let mut others = BTreeSet::new();
        while let Ok(ev) = rx.recv_timeout(Duration::from_millis(1700)) {
            match ev {
                mdns_sd::HostnameResolutionEvent::AddressesFound(_, set) => {
                    for a in set {
                        let ip = a.to_ip_addr();
                        if !mine.contains(&ip) && !ip.is_loopback() {
                            others.insert(ip);
                        }
                    }
                }
                mdns_sd::HostnameResolutionEvent::SearchTimeout(_) | mdns_sd::HostnameResolutionEvent::SearchStopped(_) => break,
                _ => {}
            }
        }
        if others.is_empty() { None } else { Some(others.into_iter().collect()) }
    }
}

/// 画面サーバーの検出結果
#[derive(Serialize, Clone, Default)]
pub struct Probe {
    pub vnc: bool,
    pub rdp: bool,
    /// 動いているサーバーの名前(x11vnc / freerdp-shadow / xrdp など)
    pub servers: Vec<String>,
    /// 使う方式("vnc" / "rdp" / "")
    pub mode: String,
}

fn port_open(addr: &str) -> bool {
    addr.parse::<SocketAddr>()
        .ok()
        .and_then(|a| TcpStream::connect_timeout(&a, Duration::from_millis(400)).ok())
        .is_some()
}

pub fn probe(cfg: &Config) -> Probe {
    let mut p = Probe { vnc: port_open(&cfg.vnc), rdp: port_open(&cfg.rdp), ..Default::default() };
    #[cfg(target_os = "linux")]
    {
        if let Ok(rd) = std::fs::read_dir("/proc") {
            let mut names = BTreeSet::new();
            for e in rd.flatten() {
                if let Ok(c) = std::fs::read_to_string(e.path().join("comm")) {
                    let c = c.trim();
                    for k in ["x11vnc", "freerdp-shadow", "xrdp", "wayvnc", "Xvnc", "gnome-remote-de"] {
                        if c.starts_with(k) {
                            names.insert(k.to_string());
                        }
                    }
                }
            }
            p.servers = names.into_iter().collect();
        }
    }
    #[cfg(windows)]
    {
        p.servers = vec!["内蔵".into()];
    }
    #[cfg(target_os = "android")]
    {
        p.servers = vec!["Android".into()];
    }
    match std::env::var("REMO_DEMO").as_deref() {
        // 試験用:縦長の画面で Android 版のふりをする
        Ok("portrait") => p.servers = vec!["Android".into()],
        Ok(_) => p.servers = vec!["内蔵(デモ画面)".into()],
        Err(_) => {}
    }
    // 両方あるときは VNC(いまの画面)を既定にし、見る側で切り替えられる
    #[cfg(not(target_os = "linux"))]
    {
        p.rdp = false;
    }
    p.mode = if p.vnc { "vnc".into() } else if p.rdp { "rdp".into() } else { String::new() };
    p
}

/// モニター(実機の画面)の位置と大きさ
#[derive(Serialize, Clone, Debug)]
pub struct Monitor {
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub primary: bool,
}

/// X サーバーの認証ファイル(-auth)を、動いている X のプロセスから探す
#[cfg(target_os = "linux")]
pub fn find_xauthority(display: &str) -> Option<String> {
    let rd = std::fs::read_dir("/proc").ok()?;
    for e in rd.flatten() {
        let Ok(raw) = std::fs::read(e.path().join("cmdline")) else { continue };
        let args: Vec<String> = raw.split(|b| *b == 0).map(|s| String::from_utf8_lossy(s).to_string()).collect();
        let Some(argv0) = args.first() else { continue };
        let base = argv0.rsplit('/').next().unwrap_or("");
        if !(base.starts_with("Xorg") || base.starts_with("Xvfb") || base == "X" || base.starts_with("Xwayland")) {
            continue;
        }
        if !args.iter().any(|a| a == display) {
            continue;
        }
        if let Some(i) = args.iter().position(|a| a == "-auth") {
            return args.get(i + 1).cloned();
        }
        return None;
    }
    None
}

pub fn monitors(cfg: &Config) -> Vec<Monitor> {
    if std::env::var("REMO_DEMO").is_ok_and(|v| v != "portrait") {
        return vec![
            Monitor { name: "DEMO1".into(), x: 0, y: 0, w: 1000, h: 900, primary: true },
            Monitor { name: "DEMO2".into(), x: 1000, y: 0, w: 600, h: 900, primary: false },
        ];
    }
    #[cfg(windows)]
    {
        let _ = cfg;
        return crate::win::monitors();
    }
    #[cfg(target_os = "linux")]
    {
        let mut cmd = std::process::Command::new("xrandr");
        cmd.arg("--listmonitors").env("DISPLAY", &cfg.display);
        if let Some(a) = find_xauthority(&cfg.display) {
            cmd.env("XAUTHORITY", a);
        }
        let Ok(out) = cmd.output() else { return vec![] };
        if !out.status.success() {
            return vec![];
        }
        return parse_listmonitors(&String::from_utf8_lossy(&out.stdout));
    }
    #[allow(unreachable_code)]
    {
        let _ = cfg;
        vec![]
    }
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
/// 例: " 0: +*HDMI-1 1920/530x1080/300+0+0  HDMI-1"
pub fn parse_listmonitors(s: &str) -> Vec<Monitor> {
    let mut v = vec![];
    for line in s.lines().skip(1) {
        let t: Vec<&str> = line.split_whitespace().collect();
        if t.len() < 3 {
            continue;
        }
        let flags = t[1];
        let primary = flags.contains('*');
        let name = flags.trim_start_matches(['+', '*']).to_string();
        let g = t[2];
        let Some((wpart, rest)) = g.split_once('x') else { continue };
        let w: i32 = wpart.split('/').next().unwrap_or("0").parse().unwrap_or(0);
        let mut it = rest.split('+');
        let h: i32 = it.next().unwrap_or("0").split('/').next().unwrap_or("0").parse().unwrap_or(0);
        let x: i32 = it.next().unwrap_or("0").parse().unwrap_or(0);
        let y: i32 = it.next().unwrap_or("0").parse().unwrap_or(0);
        if w > 0 && h > 0 {
            v.push(Monitor { name, x, y, w, h, primary });
        }
    }
    // 他のモニターをまるごと含む「全体」の枠は除く
    let inner = |a: &Monitor, b: &Monitor| b.x >= a.x && b.y >= a.y && b.x + b.w <= a.x + a.w && b.y + b.h <= a.y + a.h;
    let all = v.clone();
    v.retain(|m| !all.iter().any(|o| !std::ptr::eq(o, m) && (o.x, o.y, o.w, o.h) != (m.x, m.y, m.w, m.h) && inner(m, o)));
    if !v.iter().any(|m| m.primary) {
        if let Some(f) = v.iter_mut().min_by_key(|m| (m.y, m.x)) {
            f.primary = true;
        }
    }
    v
}

#[cfg(test)]
mod tests {
    #[test]
    fn listmonitors() {
        let s = "Monitors: 2\n 0: +*HDMI-1 1920/530x1080/300+0+0  HDMI-1\n 1: +DP-1 1280/340x1024/270+1920+0  DP-1\n";
        let m = super::parse_listmonitors(s);
        assert_eq!(m.len(), 2);
        assert!(m[0].primary);
        assert_eq!((m[1].x, m[1].w, m[1].h), (1920, 1280, 1024));
    }
}
