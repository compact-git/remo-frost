//! ログイン(OS のログインアカウントで照合)とセッション管理
use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::Mutex;
use std::time::{Duration, Instant};

const SESSION_TTL: Duration = Duration::from_secs(12 * 3600);
const MAX_FAILS: u32 = 5;
const LOCK_TIME: Duration = Duration::from_secs(60);

pub struct Sessions {
    map: Mutex<HashMap<String, (String, Instant, Option<String>)>>,
    fails: Mutex<HashMap<IpAddr, (u32, Instant)>>,
}

pub fn random_token() -> String {
    let mut b = [0u8; 32];
    getrandom::fill(&mut b).expect("乱数を取得できません");
    b.iter().map(|x| format!("{x:02x}")).collect()
}

impl Sessions {
    pub fn new() -> Self {
        Self { map: Mutex::new(HashMap::new()), fails: Mutex::new(HashMap::new()) }
    }

    /// secret: RDP サーバーへのログインに使うパスワード(メモリーにだけ置き、ログアウトで消える)
    pub fn create(&self, user: &str, secret: Option<String>) -> String {
        let t = random_token();
        let mut m = self.map.lock().unwrap();
        m.retain(|_, (_, at, _)| at.elapsed() < SESSION_TTL);
        m.insert(t.clone(), (user.to_string(), Instant::now(), secret));
        t
    }

    pub fn user(&self, token: &str) -> Option<String> {
        let m = self.map.lock().unwrap();
        m.get(token).filter(|(_, at, _)| at.elapsed() < SESSION_TTL).map(|(u, _, _)| u.clone())
    }

    #[allow(dead_code)]
    pub fn secret(&self, token: &str) -> Option<String> {
        let m = self.map.lock().unwrap();
        m.get(token).filter(|(_, at, _)| at.elapsed() < SESSION_TTL).and_then(|(_, _, p)| p.clone())
    }

    pub fn remove(&self, token: &str) {
        self.map.lock().unwrap().remove(token);
    }

    /// 連続失敗中なら残り秒数を返す
    pub fn locked(&self, ip: IpAddr) -> Option<u64> {
        let f = self.fails.lock().unwrap();
        match f.get(&ip) {
            Some((n, at)) if *n >= MAX_FAILS && at.elapsed() < LOCK_TIME => Some((LOCK_TIME - at.elapsed()).as_secs() + 1),
            _ => None,
        }
    }

    pub fn record(&self, ip: IpAddr, ok: bool) {
        let mut f = self.fails.lock().unwrap();
        if ok {
            f.remove(&ip);
            return;
        }
        let e = f.entry(ip).or_insert((0, Instant::now()));
        if e.1.elapsed() >= LOCK_TIME {
            *e = (0, Instant::now());
        }
        e.0 += 1;
        e.1 = Instant::now();
    }
}

/// OS のログインアカウントでパスワードを照合する。
/// Remo Frost 独自のパスワードが設定されていれば、そのログイン名でも入れる
pub fn verify(cfg: &crate::config::Config, user: &str, pass: &str) -> Result<bool, String> {
    if user.is_empty() || pass.is_empty() || user.len() > 256 || user.contains(['/', '\0']) {
        return Ok(false);
    }
    if !cfg.local_password.is_empty() && user.eq_ignore_ascii_case(&cfg.local_user) {
        return Ok(crate::config::check_password(&cfg.local_password, pass));
    }
    #[cfg(target_os = "android")]
    {
        return Ok(false);
    }
    #[cfg(all(unix, not(target_os = "android")))]
    {
        if user.contains(' ') {
            return Ok(false);
        }
        return pam::authenticate(user, pass);
    }
    #[cfg(windows)]
    {
        return crate::win::logon(user, pass);
    }
    #[allow(unreachable_code)]
    Err("この OS のログイン照合はまだ実装されていません".into())
}

#[cfg(all(unix, not(target_os = "android")))]
mod pam {
    use libc::{c_char, c_int, c_void};
    use std::ffi::{CStr, CString};

    const PAM_SUCCESS: c_int = 0;
    const PAM_PROMPT_ECHO_OFF: c_int = 1;
    const PAM_PROMPT_ECHO_ON: c_int = 2;
    const PAM_CONV_ERR: c_int = 19;

    #[repr(C)]
    struct PamMessage {
        msg_style: c_int,
        msg: *const c_char,
    }
    #[repr(C)]
    struct PamResponse {
        resp: *mut c_char,
        resp_retcode: c_int,
    }
    #[repr(C)]
    struct PamConv {
        conv: extern "C" fn(c_int, *mut *const PamMessage, *mut *mut PamResponse, *mut c_void) -> c_int,
        appdata_ptr: *mut c_void,
    }

    type PamStart = unsafe extern "C" fn(*const c_char, *const c_char, *const PamConv, *mut *mut c_void) -> c_int;
    type PamAuth = unsafe extern "C" fn(*mut c_void, c_int) -> c_int;
    type PamEnd = unsafe extern "C" fn(*mut c_void, c_int) -> c_int;

    extern "C" fn conv(n: c_int, msg: *mut *const PamMessage, resp: *mut *mut PamResponse, data: *mut c_void) -> c_int {
        unsafe {
            if n <= 0 || n > 32 {
                return PAM_CONV_ERR;
            }
            let pass = data as *const c_char;
            let arr = libc::calloc(n as usize, std::mem::size_of::<PamResponse>()) as *mut PamResponse;
            if arr.is_null() {
                return PAM_CONV_ERR;
            }
            for i in 0..n as usize {
                let m = *msg.add(i);
                let style = (*m).msg_style;
                if style == PAM_PROMPT_ECHO_OFF || style == PAM_PROMPT_ECHO_ON {
                    (*arr.add(i)).resp = libc::strdup(pass);
                }
            }
            *resp = arr;
            PAM_SUCCESS
        }
    }

    fn lib() -> Result<libloading::Library, String> {
        let names: &[&str] = if cfg!(target_os = "macos") {
            &["/usr/lib/libpam.2.dylib", "/usr/lib/libpam.dylib"]
        } else {
            &["libpam.so.0", "libpam.so"]
        };
        for n in names {
            if let Ok(l) = unsafe { libloading::Library::new(*n) } {
                return Ok(l);
            }
        }
        Err("PAM(libpam)が見つかりません".into())
    }

    fn service() -> &'static str {
        if std::path::Path::new("/etc/pam.d/remo-host").exists() {
            "remo-host"
        } else if cfg!(target_os = "macos") {
            "chkpasswd"
        } else {
            "login"
        }
    }

    pub fn authenticate(user: &str, pass: &str) -> Result<bool, String> {
        let l = lib()?;
        unsafe {
            let start: libloading::Symbol<PamStart> = l.get(b"pam_start\0").map_err(|e| e.to_string())?;
            let auth: libloading::Symbol<PamAuth> = l.get(b"pam_authenticate\0").map_err(|e| e.to_string())?;
            let acct: libloading::Symbol<PamAuth> = l.get(b"pam_acct_mgmt\0").map_err(|e| e.to_string())?;
            let end: libloading::Symbol<PamEnd> = l.get(b"pam_end\0").map_err(|e| e.to_string())?;
            let svc = CString::new(service()).unwrap();
            let u = CString::new(user).map_err(|_| "ユーザー名が不正です")?;
            let p = CString::new(pass).map_err(|_| "パスワードが不正です")?;
            let c = PamConv { conv, appdata_ptr: p.as_ptr() as *mut c_void };
            let mut h: *mut c_void = std::ptr::null_mut();
            let r = start(svc.as_ptr(), u.as_ptr(), &c, &mut h);
            if r != PAM_SUCCESS {
                return Err(format!("PAM を開始できません({r})"));
            }
            let mut r = auth(h, 0);
            if r == PAM_SUCCESS {
                r = acct(h, 0);
            }
            end(h, r);
            let _ = CStr::from_ptr(svc.as_ptr());
            Ok(r == PAM_SUCCESS)
        }
    }
}
