//! 設定ファイル(config.toml)とデータフォルダの扱い
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// 分かりやすい別名(例: "remo")。空なら PC 名のみ
    pub alias: String,
    /// Web アプリを配信する HTTPS ポート
    pub https_port: u16,
    /// 証明書の導入ページを配信する HTTP ポート
    pub http_port: u16,
    /// 橋渡し先の VNC サーバー(同じ PC 内)
    pub vnc: String,
    /// 橋渡し先の RDP サーバー(同じ PC 内)
    pub rdp: String,
    /// 実機画面の X ディスプレイ
    pub display: String,
    /// ログインを許可するアカウント(空ならパスワードが正しい全アカウント)
    pub allowed_users: Vec<String>,
    /// ファイル転送の保存先(空ならログインユーザーのダウンロード/Remo)
    pub transfer_dir: String,
    /// ファイル転送の1ファイルあたりの上限(MB)
    pub transfer_limit_mb: u64,
    /// Remo Frost 独自のログイン名(OS のアカウントで照合できない環境用)
    pub local_user: String,
    /// Remo Frost 独自のパスワード(ハッシュ。remo-host set-password で設定)
    pub local_password: String,
    /// Windows: タスクトレイにアイコンを出す
    pub tray: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            alias: String::new(),
            https_port: 8443,
            http_port: 8480,
            vnc: if cfg!(windows) { "127.0.0.1:15900".into() } else { "127.0.0.1:5900".into() },
            rdp: "127.0.0.1:3389".into(),
            display: ":0".into(),
            allowed_users: vec![],
            transfer_dir: String::new(),
            transfer_limit_mb: 2048,
            local_user: "remo".into(),
            local_password: String::new(),
            tray: true,
        }
    }
}

/// データフォルダ。環境変数 REMO_HOME で変更できる
pub fn home_dir() -> PathBuf {
    if let Ok(p) = std::env::var("REMO_HOME") {
        return PathBuf::from(p);
    }
    #[cfg(target_os = "macos")]
    {
        return PathBuf::from("/Library/Application Support/RemoHost");
    }
    #[cfg(target_os = "windows")]
    {
        let base = std::env::var("ProgramData").unwrap_or_else(|_| "C:\\ProgramData".into());
        return PathBuf::from(base).join("RemoHost");
    }
    #[allow(unreachable_code)]
    PathBuf::from("/var/lib/remo-host")
}

pub fn config_path(home: &Path) -> PathBuf {
    home.join("config.toml")
}

pub fn load(home: &Path) -> Result<Config> {
    let p = config_path(home);
    if !p.exists() {
        return Ok(Config::default());
    }
    let s = std::fs::read_to_string(&p).with_context(|| format!("{} を読めません", p.display()))?;
    let c: Config = toml::from_str(&s).with_context(|| format!("{} の書式が正しくありません", p.display()))?;
    Ok(c)
}

pub fn save(home: &Path, c: &Config) -> Result<()> {
    std::fs::create_dir_all(home)?;
    let body = format!(
        "# Remo Frost(Host) の設定\n# 変更後は Remo Frost を再起動してください\n{}",
        toml::to_string_pretty(c)?
    );
    std::fs::write(config_path(home), body)?;
    Ok(())
}

/// 別名として使える文字か(英小文字・数字・ハイフン、1〜40文字)
pub fn valid_alias(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 40
        && !s.starts_with('-')
        && !s.ends_with('-')
        && s.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// 独自パスワードのハッシュ(PBKDF2-SHA256)
pub fn hash_password(pass: &str) -> String {
    let mut salt = [0u8; 16];
    getrandom::fill(&mut salt).expect("乱数を取得できません");
    let iter = 200_000u32;
    let mut out = [0u8; 32];
    ring::pbkdf2::derive(ring::pbkdf2::PBKDF2_HMAC_SHA256, std::num::NonZeroU32::new(iter).unwrap(), &salt, pass.as_bytes(), &mut out);
    format!("pbkdf2${iter}${}${}", hex(&salt), hex(&out))
}

pub fn check_password(stored: &str, pass: &str) -> bool {
    let p: Vec<&str> = stored.split('$').collect();
    if p.len() != 4 || p[0] != "pbkdf2" {
        return false;
    }
    let (Ok(iter), Some(salt), Some(hash)) = (p[1].parse::<u32>(), unhex(p[2]), unhex(p[3])) else { return false };
    let Some(iter) = std::num::NonZeroU32::new(iter) else { return false };
    ring::pbkdf2::verify(ring::pbkdf2::PBKDF2_HMAC_SHA256, iter, &salt, pass.as_bytes(), &hash).is_ok()
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    if s.len() % 2 != 0 {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok()).collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn password() {
        let h = super::hash_password("あいう-123");
        assert!(super::check_password(&h, "あいう-123"));
        assert!(!super::check_password(&h, "x"));
    }
}
