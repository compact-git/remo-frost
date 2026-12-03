//! ファイル転送:見る側から送られたファイルの保存と、保存先フォルダの一覧・取り出し
use std::path::{Path, PathBuf};

/// 保存先フォルダと、ファイルの持ち主(Linux・Mac で root 以外のユーザーに渡すため)
pub struct Dest {
    pub dir: PathBuf,
    #[allow(dead_code)]
    pub owner: Option<(u32, u32)>,
}

/// 保存先フォルダを決める(設定が空なら、画面を使っている人の「ダウンロード\Remo」)
pub fn dest(configured: &str) -> Dest {
    let owner = desktop_owner();
    if !configured.trim().is_empty() {
        return Dest { dir: PathBuf::from(configured.trim()), owner: owner.map(|o| (o.1, o.2)) };
    }
    let dir = match &owner {
        Some((home, _, _)) => downloads(home).join("Remo"),
        None => crate::config::home_dir().join("transfer"),
    };
    Dest { dir, owner: owner.map(|o| (o.1, o.2)) }
}

fn downloads(home: &Path) -> PathBuf {
    for n in ["Downloads", "ダウンロード"] {
        if home.join(n).is_dir() {
            return home.join(n);
        }
    }
    home.join("Downloads")
}

/// 画面を使っている人のホームフォルダと uid・gid
#[cfg(windows)]
fn desktop_owner() -> Option<(PathBuf, u32, u32)> {
    std::env::var_os("USERPROFILE").map(|h| (PathBuf::from(h), 0, 0))
}

#[cfg(target_os = "linux")]
fn desktop_owner() -> Option<(PathBuf, u32, u32)> {
    let (name, uid) = crate::sidech::desktop_user().or_else(|| {
        // 音のプロセスが見つからなくても、X の画面を使っている人を探す
        let uid = unsafe { libc::getuid() };
        (uid != 0).then(|| (String::new(), uid))
    })?;
    let passwd = std::fs::read_to_string("/etc/passwd").ok()?;
    passwd.lines().find_map(|l| {
        let f: Vec<&str> = l.split(':').collect();
        if f.len() > 5 && (f[2] == uid.to_string() || (!name.is_empty() && f[0] == name)) {
            Some((PathBuf::from(f[5]), uid, f[3].parse().ok()?))
        } else {
            None
        }
    })
}

#[cfg(target_os = "macos")]
fn desktop_owner() -> Option<(PathBuf, u32, u32)> {
    use std::os::unix::fs::MetadataExt;
    let m = std::fs::metadata("/dev/console").ok()?;
    if m.uid() == 0 {
        return std::env::var_os("HOME").map(|h| (PathBuf::from(h), 0, 0));
    }
    let out = std::process::Command::new("dscl").args([".", "-search", "/Users", "UniqueID", &m.uid().to_string()]).output().ok()?;
    let name = String::from_utf8_lossy(&out.stdout).split_whitespace().next()?.to_string();
    Some((PathBuf::from("/Users").join(name), m.uid(), m.gid()))
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
fn desktop_owner() -> Option<(PathBuf, u32, u32)> {
    None
}

/// フォルダを作り、持ち主を画面を使っている人にする
pub fn prepare(d: &Dest) -> std::io::Result<()> {
    std::fs::create_dir_all(&d.dir)?;
    give(d, &d.dir);
    Ok(())
}

/// 作ったファイル・フォルダの持ち主を、画面を使っている人にする(root のままだと消せないため)
pub fn give(d: &Dest, p: &Path) {
    #[cfg(unix)]
    if let Some((uid, gid)) = d.owner {
        if uid != 0 {
            let _ = std::os::unix::fs::chown(p, Some(uid), Some(gid));
        }
    }
    let _ = (d, p);
}

/// 送られてきた名前を、そのまま保存しても安全な名前にする
pub fn clean_name(raw: &str) -> Option<String> {
    let base = raw.rsplit(['/', '\\']).next().unwrap_or("");
    let mut s: String = base.chars().map(|c| if c.is_control() || "<>:\"|?*".contains(c) { '_' } else { c }).collect();
    s = s.trim().trim_end_matches(['.', ' ']).to_string();
    if s.is_empty() || s == "." || s == ".." {
        return None;
    }
    // Windows で使えない名前を避ける
    let stem = s.split('.').next().unwrap_or("").to_ascii_uppercase();
    let reserved = ["CON", "PRN", "AUX", "NUL"].contains(&stem.as_str())
        || ((stem.starts_with("COM") || stem.starts_with("LPT")) && stem.len() == 4 && stem.as_bytes()[3].is_ascii_digit());
    if reserved {
        s = format!("_{s}");
    }
    // 長すぎる名前は拡張子を残して縮める
    if s.len() > 200 {
        let (stem, ext) = match s.rfind('.') {
            Some(i) if s.len() - i <= 16 => (s[..i].to_string(), s[i..].to_string()),
            _ => (s.clone(), String::new()),
        };
        let mut st = stem;
        while st.len() + ext.len() > 200 {
            st.pop();
        }
        s = st + &ext;
    }
    Some(s)
}

/// 同じ名前があれば「名前 (2).拡張子」のようにずらす
pub fn unique(dir: &Path, name: &str) -> PathBuf {
    let p = dir.join(name);
    if !p.exists() {
        return p;
    }
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 => (&name[..i], &name[i..]),
        _ => (name, ""),
    };
    for n in 2.. {
        let p = dir.join(format!("{stem} ({n}){ext}"));
        if !p.exists() {
            return p;
        }
    }
    unreachable!()
}

pub const PART: &str = ".remo-part";

#[derive(serde::Serialize)]
pub struct Entry {
    pub name: String,
    pub size: u64,
    pub mtime: u64,
}

/// 保存先フォルダのファイル一覧(新しい順、最大 300 件)
pub fn list(dir: &Path) -> Vec<Entry> {
    let mut v = vec![];
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            let Ok(m) = e.metadata() else { continue };
            let name = e.file_name().to_string_lossy().to_string();
            if !m.is_file() || name.ends_with(PART) || name.starts_with('.') {
                continue;
            }
            let mtime = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs()).unwrap_or(0);
            v.push(Entry { name, size: m.len(), mtime });
        }
    }
    v.sort_by(|a, b| b.mtime.cmp(&a.mtime));
    v.truncate(300);
    v
}
