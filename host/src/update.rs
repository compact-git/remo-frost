//! 新しい版のお知らせ(GitHub の最新リリースを 1 日 1 回確かめる)
use std::io::{Read, Write};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub const PAGE: &str = "https://github.com/compact-git/remo-frost/releases/latest";

static LATEST: Mutex<Option<String>> = Mutex::new(None);

/// この版より新しい版があれば、その版番号
pub fn newer() -> Option<String> {
    LATEST.lock().unwrap().clone().filter(|v| is_newer(v, env!("CARGO_PKG_VERSION")))
}

/// 見張りを始める。新しい版が見つかったら on_found を 1 回呼ぶ
pub fn watch(on_found: fn(&str)) {
    std::thread::Builder::new()
        .name("update".into())
        .spawn(move || {
            std::thread::sleep(Duration::from_secs(60));
            let mut told = String::new();
            loop {
                match latest() {
                    Ok(v) => {
                        *LATEST.lock().unwrap() = Some(v.clone());
                        if is_newer(&v, env!("CARGO_PKG_VERSION")) && told != v {
                            tracing::info!("新しい版があります: v{v}({PAGE})");
                            on_found(&v);
                            told = v;
                        }
                    }
                    Err(e) => tracing::debug!("新しい版を確かめられません: {e}"),
                }
                std::thread::sleep(Duration::from_secs(24 * 3600));
            }
        })
        .ok();
}

fn parse(v: &str) -> Vec<u64> {
    v.trim_start_matches('v').split(['.', '-']).take(3).map(|p| p.parse().unwrap_or(0)).collect()
}

fn is_newer(a: &str, b: &str) -> bool {
    parse(a) > parse(b)
}

fn tls() -> anyhow::Result<Arc<rustls::ClientConfig>> {
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    Ok(Arc::new(
        rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_safe_default_protocol_versions()?
            .with_root_certificates(roots)
            .with_no_client_auth(),
    ))
}

struct Resp {
    status: u16,
    location: Option<String>,
    body: Vec<u8>,
}

/// HTTPS で 1 回だけ取りに行く(転送はたどらない)。head_only なら中身は読まない
fn fetch_once(url: &str, head_only: bool) -> anyhow::Result<Resp> {
    let rest = url.strip_prefix("https://").ok_or_else(|| anyhow::anyhow!("https のアドレスではありません"))?;
    let (host, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    let conn = rustls::ClientConnection::new(tls()?, host.to_string().try_into()?)?;
    let tcp = std::net::TcpStream::connect((host, 443))?;
    tcp.set_read_timeout(Some(Duration::from_secs(30)))?;
    let mut s = rustls::StreamOwned::new(conn, tcp);
    let method = if head_only { "HEAD" } else { "GET" };
    write!(s, "{method} {path} HTTP/1.1\r\nHost: {host}\r\nUser-Agent: remo-frost/{}\r\nAccept: */*\r\nConnection: close\r\n\r\n", env!("CARGO_PKG_VERSION"))?;
    let mut buf = Vec::new();
    let mut chunk = vec![0u8; 64 * 1024];
    loop {
        match s.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                if head_only && buf.windows(4).any(|w| w == b"\r\n\r\n") {
                    break;
                }
                if buf.len() > 200 * 1024 * 1024 {
                    anyhow::bail!("大きすぎます");
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(e) => return Err(e.into()),
        }
    }
    let end = buf.windows(4).position(|w| w == b"\r\n\r\n").ok_or_else(|| anyhow::anyhow!("応答が正しくありません"))?;
    let head = String::from_utf8_lossy(&buf[..end]).to_string();
    let status = head.split_whitespace().nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
    let header = |name: &str| {
        head.lines().find_map(|l| l.split_once(':').filter(|(k, _)| k.trim().eq_ignore_ascii_case(name)).map(|(_, v)| v.trim().to_string()))
    };
    let mut body = buf[end + 4..].to_vec();
    if header("transfer-encoding").is_some_and(|v| v.eq_ignore_ascii_case("chunked")) {
        body = unchunk(&body);
    }
    Ok(Resp { status, location: header("location"), body })
}

fn unchunk(mut b: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    while let Some(i) = b.windows(2).position(|w| w == b"\r\n") {
        let n = usize::from_str_radix(String::from_utf8_lossy(&b[..i]).split(';').next().unwrap_or("").trim(), 16).unwrap_or(0);
        if n == 0 || b.len() < i + 2 + n {
            break;
        }
        out.extend_from_slice(&b[i + 2..i + 2 + n]);
        b = &b[(i + 4 + n).min(b.len())..];
    }
    out
}

/// 最新リリースの版番号(releases/latest の転送先 …/tag/vX.Y.Z から読む)
fn latest() -> anyhow::Result<String> {
    let r = fetch_once(PAGE, true)?;
    let loc = r.location.ok_or_else(|| anyhow::anyhow!("転送先がありません"))?;
    let tag = loc.rsplit("/tag/").next().filter(|t| !t.contains('/')).ok_or_else(|| anyhow::anyhow!("版番号を読めません: {loc}"))?;
    Ok(tag.trim_start_matches('v').to_string())
}

/// 新しい版の Windows 用 exe を、指定のフォルダ(本体のあるフォルダ)に remo-host.exe.new として取ってくる
#[cfg_attr(not(windows), allow(dead_code))]
pub fn download_windows(version: &str, dir: &std::path::Path) -> anyhow::Result<std::path::PathBuf> {
    let name = format!("remo-host-v{version}-windows-x64.exe");
    let mut url = format!("https://github.com/compact-git/remo-frost/releases/download/v{version}/{name}");
    for _ in 0..6 {
        let r = fetch_once(&url, false)?;
        match r.status {
            200 => {
                if r.body.len() < 1_000_000 || !r.body.starts_with(b"MZ") {
                    anyhow::bail!("取ってきたファイルが正しくありません");
                }
                let path = dir.join("remo-host.exe.new");
                std::fs::write(&path, &r.body)?;
                return Ok(path);
            }
            301 | 302 | 303 | 307 | 308 => url = r.location.ok_or_else(|| anyhow::anyhow!("転送先がありません"))?,
            404 => anyhow::bail!("この版の Windows 用ファイルが見つかりません"),
            c => anyhow::bail!("ダウンロードできません(応答 {c})"),
        }
    }
    anyhow::bail!("転送が多すぎます")
}

#[cfg(test)]
mod tests {
    #[test]
    fn compare() {
        assert!(super::is_newer("0.10.0", "0.9.9"));
        assert!(super::is_newer("v1.0.0", "0.5.0"));
        assert!(!super::is_newer("0.5.0", "0.5.0"));
        assert!(!super::is_newer("0.4.9", "0.5.0"));
    }
}

#[cfg(test)]
mod net {
    #[test]
    #[ignore]
    fn fetch_latest() {
        println!("latest = {:?}", super::latest().map_err(|e| e.to_string()));
    }
}
