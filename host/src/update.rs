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

/// 最新リリースの版番号(releases/latest の転送先 …/tag/vX.Y.Z から読む)
fn latest() -> anyhow::Result<String> {
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let cfg = rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .with_safe_default_protocol_versions()?
        .with_root_certificates(roots)
        .with_no_client_auth();
    let conn = rustls::ClientConnection::new(Arc::new(cfg), "github.com".try_into()?)?;
    let tcp = std::net::TcpStream::connect(("github.com", 443))?;
    tcp.set_read_timeout(Some(Duration::from_secs(15)))?;
    let mut tls = rustls::StreamOwned::new(conn, tcp);
    let path = PAGE.trim_start_matches("https://github.com");
    write!(tls, "HEAD {path} HTTP/1.1\r\nHost: github.com\r\nUser-Agent: remo-frost/{}\r\nConnection: close\r\n\r\n", env!("CARGO_PKG_VERSION"))?;
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        match tls.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                if buf.windows(4).any(|w| w == b"\r\n\r\n") {
                    break;
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(e) => return Err(e.into()),
        }
    }
    let head = String::from_utf8_lossy(&buf);
    let loc = head
        .lines()
        .find_map(|l| l.split_once(':').filter(|(k, _)| k.eq_ignore_ascii_case("location")).map(|(_, v)| v.trim().to_string()))
        .ok_or_else(|| anyhow::anyhow!("転送先がありません"))?;
    let tag = loc.rsplit("/tag/").next().filter(|t| !t.contains('/')).ok_or_else(|| anyhow::anyhow!("版番号を読めません: {loc}"))?;
    Ok(tag.trim_start_matches('v').to_string())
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
