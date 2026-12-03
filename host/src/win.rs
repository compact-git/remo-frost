//! Windows 用: 画面の取り込み・マウスとキーボード・クリップボード・ログイン照合
#![allow(clippy::missing_safety_doc)]
use crate::rfb::{Capture, Control, Frame};
use anyhow::{bail, Result};
use std::sync::atomic::{AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use windows::core::{BOOL, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, HANDLE, HGLOBAL, HWND, LPARAM, POINT, RECT};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Security::{LogonUserW, LOGON32_LOGON_NETWORK, LOGON32_PROVIDER_DEFAULT};
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::Memory::*;
use windows::Win32::System::Ole::CF_UNICODETEXT;
use windows::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// 高 DPI でも実際の画素数で扱う
pub fn init_dpi() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
}

/// 全モニターを合わせた領域(仮想スクリーン)
fn virtual_screen() -> (i32, i32, i32, i32) {
    unsafe {
        (
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN).max(1),
            GetSystemMetrics(SM_CYVIRTUALSCREEN).max(1),
        )
    }
}

/* ---------------- モニター ---------------- */

unsafe extern "system" fn enum_mon(h: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> BOOL {
    unsafe {
        let v = &mut *(data.0 as *mut Vec<(RECT, bool)>);
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        if GetMonitorInfoW(h, &mut mi).as_bool() {
            v.push((mi.rcMonitor, mi.dwFlags & 1 != 0));
        }
    }
    BOOL(1)
}

pub fn monitors() -> Vec<crate::sys::Monitor> {
    let (vx, vy, _, _) = virtual_screen();
    let mut v: Vec<(RECT, bool)> = vec![];
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(enum_mon), LPARAM(&mut v as *mut _ as isize));
    }
    v.iter()
        .enumerate()
        .map(|(i, (r, p))| crate::sys::Monitor {
            name: format!("DISPLAY{}", i + 1),
            x: r.left - vx,
            y: r.top - vy,
            w: r.right - r.left,
            h: r.bottom - r.top,
            primary: *p,
        })
        .collect()
}

/* ---------------- 画面の取り込み(GDI) ---------------- */

pub struct GdiCapture {
    mem: HDC,
    bmp: HBITMAP,
    bits: *mut u8,
    w: i32,
    h: i32,
}
unsafe impl Send for GdiCapture {}

impl GdiCapture {
    pub fn new() -> Self {
        Self { mem: HDC::default(), bmp: HBITMAP::default(), bits: std::ptr::null_mut(), w: 0, h: 0 }
    }

    unsafe fn ensure(&mut self, w: i32, h: i32) -> Result<()> {
        if self.w == w && self.h == h && !self.bits.is_null() {
            return Ok(());
        }
        unsafe {
            self.free();
            let screen = GetDC(None);
            self.mem = CreateCompatibleDC(Some(screen));
            let mut bi = BITMAPINFO::default();
            bi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
            bi.bmiHeader.biWidth = w;
            bi.bmiHeader.biHeight = -h; // 上から下へ
            bi.bmiHeader.biPlanes = 1;
            bi.bmiHeader.biBitCount = 32;
            bi.bmiHeader.biCompression = BI_RGB.0;
            let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
            let bmp = CreateDIBSection(Some(screen), &bi, DIB_RGB_COLORS, &mut bits, None, 0)?;
            ReleaseDC(None, screen);
            SelectObject(self.mem, bmp.into());
            self.bmp = bmp;
            self.bits = bits as *mut u8;
            self.w = w;
            self.h = h;
        }
        Ok(())
    }

    unsafe fn free(&mut self) {
        unsafe {
            if !self.bmp.is_invalid() {
                let _ = DeleteObject(self.bmp.into());
            }
            if !self.mem.is_invalid() {
                let _ = DeleteDC(self.mem);
            }
        }
        self.bmp = HBITMAP::default();
        self.mem = HDC::default();
        self.bits = std::ptr::null_mut();
    }
}

impl Drop for GdiCapture {
    fn drop(&mut self) {
        unsafe { self.free() }
    }
}

impl Capture for GdiCapture {
    fn grab(&mut self) -> Result<Frame> {
        let (vx, vy, w, h) = virtual_screen();
        unsafe {
            self.ensure(w, h)?;
            let screen = GetDC(None);
            let ok = BitBlt(self.mem, 0, 0, w, h, Some(screen), vx, vy, SRCCOPY | CAPTUREBLT);
            ReleaseDC(None, screen);
            if ok.is_err() {
                bail!("画面を取り込めません(ロック画面などの可能性)");
            }
            // マウスカーソルを描き込む
            let mut ci = CURSORINFO { cbSize: std::mem::size_of::<CURSORINFO>() as u32, ..Default::default() };
            if GetCursorInfo(&mut ci).is_ok() && ci.flags.0 & CURSOR_SHOWING.0 != 0 {
                let mut ii = ICONINFO::default();
                if GetIconInfo(HICON(ci.hCursor.0), &mut ii).is_ok() {
                    let _ = DrawIconEx(
                        self.mem,
                        ci.ptScreenPos.x - vx - ii.xHotspot as i32,
                        ci.ptScreenPos.y - vy - ii.yHotspot as i32,
                        HICON(ci.hCursor.0),
                        0,
                        0,
                        0,
                        None,
                        DI_NORMAL,
                    );
                    if !ii.hbmMask.is_invalid() {
                        let _ = DeleteObject(ii.hbmMask.into());
                    }
                    if !ii.hbmColor.is_invalid() {
                        let _ = DeleteObject(ii.hbmColor.into());
                    }
                }
            }
            let n = (w * h * 4) as usize;
            let bgra = std::slice::from_raw_parts(self.bits, n).to_vec();
            Ok(Frame { w: w as u32, h: h as u32, bgra })
        }
    }
}

/* ---------------- マウス・キーボード・クリップボード ---------------- */

pub struct WinControl {
    last_mask: AtomicU8,
    /// Ctrl/Alt/Win を押している数(押している間は文字キーを仮想キーで送る)
    mods: Mutex<std::collections::HashSet<u32>>,
    own_seq: AtomicU64,
}

impl WinControl {
    pub fn new() -> Arc<Self> {
        Arc::new(Self { last_mask: AtomicU8::new(0), mods: Mutex::new(Default::default()), own_seq: AtomicU64::new(0) })
    }
}

fn send(inputs: &[INPUT]) {
    unsafe {
        SendInput(inputs, std::mem::size_of::<INPUT>() as i32);
    }
}

fn mouse_input(dx: i32, dy: i32, data: i32, flags: MOUSE_EVENT_FLAGS) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 { mi: MOUSEINPUT { dx, dy, mouseData: data as u32, dwFlags: flags, time: 0, dwExtraInfo: 0 } },
    }
}

fn key_input(vk: u16, scan: u16, flags: KEYBD_EVENT_FLAGS) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: VIRTUAL_KEY(vk), wScan: scan, dwFlags: flags, time: 0, dwExtraInfo: 0 } },
    }
}

/// 特殊キー(X の keysym)→ Windows の仮想キー。2 つ目は拡張キーかどうか
fn special_vk(k: u32) -> Option<(u16, bool)> {
    Some(match k {
        0xff08 => (0x08, false), // BackSpace
        0xff09 => (0x09, false), // Tab
        0xff0d => (0x0D, false), // Return
        0xff1b => (0x1B, false), // Escape
        0xffff => (0x2E, true),  // Delete
        0xff63 => (0x2D, true),  // Insert
        0xff50 => (0x24, true),  // Home
        0xff57 => (0x23, true),  // End
        0xff55 => (0x21, true),  // PageUp
        0xff56 => (0x22, true),  // PageDown
        0xff51 => (0x25, true),
        0xff52 => (0x26, true),
        0xff53 => (0x27, true),
        0xff54 => (0x28, true),
        0xffe1 => (0xA0, false), // Shift_L
        0xffe2 => (0xA1, false),
        0xffe3 => (0xA2, false), // Control_L
        0xffe4 => (0xA3, true),
        0xffe9 | 0xffe7 => (0xA4, false), // Alt_L
        0xffea | 0xffe8 => (0xA5, true),
        0xffeb => (0x5B, true), // Super_L(Win)
        0xffec => (0x5C, true),
        0xff67 => (0x5D, true), // Menu
        0xffe5 => (0x14, false), // CapsLock
        0xff7f => (0x90, true),  // NumLock
        0xff14 => (0x91, false), // ScrollLock
        0xff61 => (0x2C, true),  // PrintScreen
        0xff13 => (0x13, false), // Pause
        0xff8d => (0x0D, true),  // KP_Enter
        0xffaa => (0x6A, false),
        0xffab => (0x6B, false),
        0xffad => (0x6D, false),
        0xffae => (0x6E, false),
        0xffaf => (0x6F, true),
        0xffb0..=0xffb9 => ((0x60 + (k - 0xffb0)) as u16, false),
        0xffbe..=0xffd5 => ((0x70 + (k - 0xffbe)) as u16, false), // F1〜F24
        0xff2a => (0xF3, false), // 半角/全角
        0xff21 => (0x19, false), // 漢字
        0xff22 => (0x1D, false), // 無変換
        0xff23 => (0x1C, false), // 変換
        0xff27 => (0xF2, false), // ひらがな/カタカナ
        _ => return None,
    })
}

fn keysym_char(k: u32) -> Option<char> {
    if (0x20..0x7f).contains(&k) || (0xa0..0x100).contains(&k) {
        char::from_u32(k)
    } else if k & 0xFF00_0000 == 0x0100_0000 {
        char::from_u32(k & 0x00FF_FFFF)
    } else {
        None
    }
}

impl Control for WinControl {
    fn pointer(&self, x: u16, y: u16, mask: u8) {
        let (vx, vy, w, h) = virtual_screen();
        let _ = (vx, vy);
        let nx = (x as i64 * 65535 / (w as i64 - 1).max(1)) as i32;
        let ny = (y as i64 * 65535 / (h as i64 - 1).max(1)) as i32;
        let prev = self.last_mask.swap(mask, Ordering::SeqCst);
        let mut v = vec![mouse_input(nx, ny, 0, MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK)];
        let btn = |bit: u8, down: MOUSE_EVENT_FLAGS, up: MOUSE_EVENT_FLAGS, v: &mut Vec<INPUT>| {
            if mask & bit != 0 && prev & bit == 0 {
                v.push(mouse_input(0, 0, 0, down));
            } else if mask & bit == 0 && prev & bit != 0 {
                v.push(mouse_input(0, 0, 0, up));
            }
        };
        btn(1, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, &mut v);
        btn(2, MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, &mut v);
        btn(4, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, &mut v);
        let wheel = |bit: u8, delta: i32, flag: MOUSE_EVENT_FLAGS, v: &mut Vec<INPUT>| {
            if mask & bit != 0 && prev & bit == 0 {
                v.push(mouse_input(0, 0, delta, flag));
            }
        };
        wheel(8, 120, MOUSEEVENTF_WHEEL, &mut v);
        wheel(16, -120, MOUSEEVENTF_WHEEL, &mut v);
        wheel(32, -120, MOUSEEVENTF_HWHEEL, &mut v);
        wheel(64, 120, MOUSEEVENTF_HWHEEL, &mut v);
        send(&v);
    }

    fn key(&self, k: u32, down: bool) {
        let up = if down { KEYBD_EVENT_FLAGS(0) } else { KEYEVENTF_KEYUP };
        if let Some((vk, ext)) = special_vk(k) {
            {
                let mut m = self.mods.lock().unwrap();
                if matches!(vk, 0xA2 | 0xA3 | 0xA4 | 0xA5 | 0x5B | 0x5C) {
                    if down {
                        m.insert(k);
                    } else {
                        m.remove(&k);
                    }
                }
            }
            let scan = unsafe { MapVirtualKeyW(vk as u32, MAPVK_VK_TO_VSC) } as u16;
            let mut f = up;
            if ext {
                f |= KEYEVENTF_EXTENDEDKEY;
            }
            send(&[key_input(vk, scan, f)]);
            return;
        }
        let Some(c) = keysym_char(k) else { return };
        let shortcut = !self.mods.lock().unwrap().is_empty();
        if shortcut {
            // Ctrl+C などは仮想キーで送る
            let r = unsafe { VkKeyScanW(c as u16) };
            if r != -1 {
                let vk = (r as u16) & 0xFF;
                send(&[key_input(vk, 0, up)]);
                return;
            }
        }
        // 文字はキー配列に関係なく Unicode で送る(日本語も可)
        let mut buf = [0u16; 2];
        for u in c.encode_utf16(&mut buf).iter() {
            send(&[key_input(0, *u, KEYEVENTF_UNICODE | up)]);
        }
    }

    fn set_clipboard(&self, text: &str) {
        let w: Vec<u16> = text.replace("\r\n", "\n").replace('\n', "\r\n").encode_utf16().chain(std::iter::once(0)).collect();
        unsafe {
            for _ in 0..10 {
                if OpenClipboard(None).is_ok() {
                    let _ = EmptyClipboard();
                    if let Ok(h) = GlobalAlloc(GMEM_MOVEABLE, w.len() * 2) {
                        let p = GlobalLock(h) as *mut u16;
                        if !p.is_null() {
                            std::ptr::copy_nonoverlapping(w.as_ptr(), p, w.len());
                            let _ = GlobalUnlock(h);
                            let _ = SetClipboardData(CF_UNICODETEXT.0 as u32, Some(HANDLE(h.0)));
                        }
                    }
                    let _ = CloseClipboard();
                    self.own_seq.store(GetClipboardSequenceNumber() as u64, Ordering::SeqCst);
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(30));
            }
        }
    }

    fn clipboard_seq(&self) -> u64 {
        let s = unsafe { GetClipboardSequenceNumber() } as u64;
        // 自分で書き込んだ変化は知らせない
        if s == self.own_seq.load(Ordering::SeqCst) { s.wrapping_add(1 << 40) } else { s }
    }

    fn clipboard(&self) -> Option<String> {
        unsafe {
            if IsClipboardFormatAvailable(CF_UNICODETEXT.0 as u32).is_err() {
                return None;
            }
            OpenClipboard(None).ok()?;
            let r = (|| {
                let h = GetClipboardData(CF_UNICODETEXT.0 as u32).ok()?;
                let g = HGLOBAL(h.0);
                let p = GlobalLock(g) as *const u16;
                if p.is_null() {
                    return None;
                }
                let mut n = 0;
                while *p.add(n) != 0 && n < (16 << 20) {
                    n += 1;
                }
                let s = String::from_utf16_lossy(std::slice::from_raw_parts(p, n));
                let _ = GlobalUnlock(g);
                Some(s)
            })();
            let _ = CloseClipboard();
            r
        }
    }

    fn release_all(&self) {
        let keys: Vec<u32> = self.mods.lock().unwrap().drain().collect();
        for k in keys {
            self.key(k, false);
        }
        let m = self.last_mask.load(Ordering::SeqCst);
        if m & 7 != 0 {
            self.pointer(0, 0, 0);
        }
    }
}

/// 内蔵の画面サーバー用
pub fn factory() -> crate::rfb::Factory {
    let ctl = WinControl::new();
    Arc::new(move || {
        let c: Arc<dyn Control> = ctl.clone();
        Ok((Box::new(GdiCapture::new()) as Box<dyn Capture>, c))
    })
}

/* ---------------- ログイン照合 ---------------- */

/// Windows のアカウントで照合する。Microsoft アカウントはメールアドレスでも可
pub fn logon(user: &str, pass: &str) -> Result<bool, String> {
    let (u, d): (String, Option<String>) = if let Some((d, u)) = user.split_once('\\') {
        (u.into(), Some(d.into()))
    } else if user.contains('@') {
        (user.into(), None)
    } else {
        (user.into(), Some(".".into()))
    };
    let wu = wide(&u);
    let wp = wide(pass);
    let wd = d.as_deref().map(wide);
    let mut tok = HANDLE::default();
    let r = unsafe {
        LogonUserW(
            PCWSTR(wu.as_ptr()),
            wd.as_ref().map(|v| PCWSTR(v.as_ptr())).unwrap_or(PCWSTR::null()),
            PCWSTR(wp.as_ptr()),
            LOGON32_LOGON_NETWORK,
            LOGON32_PROVIDER_DEFAULT,
            &mut tok,
        )
    };
    if r.is_ok() {
        unsafe {
            let _ = CloseHandle(tok);
        }
        Ok(true)
    } else {
        Ok(false)
    }
}

/* ---------------- 画面まわりの小物 ---------------- */

pub fn message_box(text: &str, yes_no: bool) -> bool {
    let t = wide(text);
    let c = wide("Remo Frost");
    let style = if yes_no { MB_YESNO | MB_ICONQUESTION } else { MB_OK | MB_ICONINFORMATION };
    unsafe { MessageBoxW(Some(HWND::default()), PCWSTR(t.as_ptr()), PCWSTR(c.as_ptr()), style) == IDYES }
}

/// 管理者として自分をもう一度起動する
pub fn run_as_admin(args: &str) -> bool {
    use windows::Win32::UI::Shell::ShellExecuteW;
    let exe = std::env::current_exe().unwrap_or_default();
    let e = wide(&exe.to_string_lossy());
    let a = wide(args);
    let verb = wide("runas");
    let r = unsafe { ShellExecuteW(None, PCWSTR(verb.as_ptr()), PCWSTR(e.as_ptr()), PCWSTR(a.as_ptr()), PCWSTR::null(), SW_SHOWNORMAL) };
    r.0 as isize > 32
}

/// 指定の exe を管理者として起動する
pub fn run_exe_as_admin(exe: &std::path::Path, args: &str) -> bool {
    use windows::Win32::UI::Shell::ShellExecuteW;
    let e = wide(&exe.to_string_lossy());
    let a = wide(args);
    let verb = wide("runas");
    let r = unsafe { ShellExecuteW(None, PCWSTR(verb.as_ptr()), PCWSTR(e.as_ptr()), PCWSTR(a.as_ptr()), PCWSTR::null(), SW_SHOWNORMAL) };
    r.0 as isize > 32
}

pub fn open_url(url: &str) {
    use windows::Win32::UI::Shell::ShellExecuteW;
    let u = wide(url);
    let verb = wide("open");
    unsafe {
        ShellExecuteW(None, PCWSTR(verb.as_ptr()), PCWSTR(u.as_ptr()), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL);
    }
}

/// コマンドプロンプトから実行されたとき、その画面に文字を出す
pub fn attach_console() {
    use windows::Win32::System::Console::{AttachConsole, ATTACH_PARENT_PROCESS};
    unsafe {
        let _ = AttachConsole(ATTACH_PARENT_PROCESS);
    }
}

#[allow(dead_code)]
fn _unused(_: POINT) {}

/* ---------------- タスクトレイのアイコン ---------------- */

pub mod tray {
    use super::wide;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
    use windows::Win32::Graphics::Gdi::CreateBitmap;
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::Shell::*;
    use windows::Win32::UI::WindowsAndMessaging::*;

    /// メニューで選ばれたあとの動き
    pub enum After {
        Keep,
        /// アイコンだけ消す(Remo Frost は動き続ける)
        Remove,
        /// Remo Frost を終了する
        Exit,
    }

    pub const CMD_OPEN: u32 = 1;
    pub const CMD_AUTOSTART: u32 = 2;
    pub const CMD_TRAY: u32 = 3;
    pub const CMD_STOP: u32 = 4;
    pub const CMD_UNINSTALL: u32 = 5;
    pub const CMD_UPDATE: u32 = 6;

    const WM_TRAY: u32 = WM_APP + 1;
    static ACTIVE: AtomicBool = AtomicBool::new(false);
    static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);
    static mut HANDLER: Option<fn(u32) -> After> = None;
    static mut AUTOSTART: Option<fn() -> bool> = None;
    static mut TIP: [u16; 128] = [0; 128];
    static HWND_V: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);
    /// 新しい版の番号(メニューに出す)
    static UPDATE: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

    fn fill(dst: &mut [u16], text: &str) {
        let w: Vec<u16> = text.encode_utf16().take(dst.len() - 1).collect();
        dst.fill(0);
        dst[..w.len()].copy_from_slice(&w);
    }

    /// 通知(バルーン)を出す。アイコンを出していないときは、次にメニューを開いたときに分かるようにだけする
    pub fn notify(title: &str, text: &str) {
        if let Some(v) = text.split_whitespace().next().filter(|v| v.starts_with('v')) {
            *UPDATE.lock().unwrap() = v.to_string();
        }
        let h = HWND_V.load(Ordering::SeqCst);
        if h == 0 {
            return;
        }
        let hwnd = HWND(h as _);
        let mut nid = data(hwnd);
        nid.uFlags = NIF_INFO;
        fill(&mut nid.szInfoTitle, title);
        fill(&mut nid.szInfo, text);
        nid.dwInfoFlags = NIIF_INFO;
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
        }
    }

    pub fn active() -> bool {
        ACTIVE.load(Ordering::SeqCst)
    }

    fn icon() -> HICON {
        let px: &[u8] = include_bytes!("../assets/tray32.bgra");
        unsafe {
            let color = CreateBitmap(32, 32, 1, 32, Some(px.as_ptr() as _));
            let mask_bits = [0u8; 32 * 32 / 8];
            let mask = CreateBitmap(32, 32, 1, 1, Some(mask_bits.as_ptr() as _));
            let ii = ICONINFO { fIcon: true.into(), xHotspot: 0, yHotspot: 0, hbmMask: mask, hbmColor: color };
            CreateIconIndirect(&ii).unwrap_or_default()
        }
    }

    fn data(hwnd: HWND) -> NOTIFYICONDATAW {
        let mut nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: 1,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
            uCallbackMessage: WM_TRAY,
            hIcon: icon(),
            ..Default::default()
        };
        unsafe {
            nid.szTip = *std::ptr::addr_of!(TIP);
        }
        nid
    }

    fn add(hwnd: HWND) {
        unsafe {
            let _ = Shell_NotifyIconW(NIM_ADD, &data(hwnd));
        }
    }

    fn remove(hwnd: HWND) {
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &data(hwnd));
        }
    }

    fn item(m: HMENU, flags: MENU_ITEM_FLAGS, id: u32, text: &str) {
        let t = wide(text);
        unsafe {
            let _ = AppendMenuW(m, flags, id as usize, PCWSTR(t.as_ptr()));
        }
    }

    fn menu(hwnd: HWND) {
        unsafe {
            let Ok(m) = CreatePopupMenu() else { return };
            let title = String::from_utf16_lossy(&*std::ptr::addr_of!(TIP)).trim_end_matches('\0').to_string();
            item(m, MF_STRING | MF_GRAYED, 0, &title);
            item(m, MF_SEPARATOR, 0, "");
            item(m, MF_STRING, CMD_OPEN, "接続先のアドレスと QR コードを表示");
            let up = UPDATE.lock().unwrap().clone();
            if !up.is_empty() {
                item(m, MF_STRING, CMD_UPDATE, &format!("新しい版 {up} があります(ダウンロードページを開く)"));
            }
            item(m, MF_SEPARATOR, 0, "");
            let auto = (*std::ptr::addr_of!(AUTOSTART)).map(|f| f()).unwrap_or(false);
            item(m, MF_STRING | if auto { MF_CHECKED } else { MF_UNCHECKED }, CMD_AUTOSTART, "Windows の起動時に自動で開始する");
            item(m, MF_STRING | MF_CHECKED, CMD_TRAY, "タスクトレイにアイコンを表示する");
            item(m, MF_SEPARATOR, 0, "");
            item(m, MF_STRING, CMD_STOP, "Remo Frost を停止");
            item(m, MF_STRING, CMD_UNINSTALL, "アンインストール…");
            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let _ = SetForegroundWindow(hwnd);
            let cmd = TrackPopupMenu(m, TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY, pt.x, pt.y, None, hwnd, None).0 as u32;
            let _ = DestroyMenu(m);
            let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
            if cmd == 0 {
                return;
            }
            let Some(h) = *std::ptr::addr_of!(HANDLER) else { return };
            match h(cmd) {
                After::Keep => {}
                After::Remove => {
                    remove(hwnd);
                    let _ = DestroyWindow(hwnd);
                }
                After::Exit => {
                    remove(hwnd);
                    std::process::exit(0);
                }
            }
        }
    }

    unsafe extern "system" fn proc_(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        unsafe {
            if msg == WM_TRAY {
                let ev = (l.0 as u32) & 0xFFFF;
                if ev == WM_RBUTTONUP || ev == WM_LBUTTONUP || ev == WM_CONTEXTMENU {
                    menu(hwnd);
                }
                return LRESULT(0);
            }
            if msg != 0 && msg == TASKBAR_CREATED.load(Ordering::SeqCst) {
                // エクスプローラーが再起動したらアイコンを出し直す
                add(hwnd);
                return LRESULT(0);
            }
            if msg == WM_DESTROY {
                PostQuitMessage(0);
                return LRESULT(0);
            }
            DefWindowProcW(hwnd, msg, w, l)
        }
    }

    /// 別スレッドでアイコンを出す。handler はメニューで選ばれた項目を処理する
    pub fn spawn(tip: &str, handler: fn(u32) -> After, autostart: fn() -> bool) {
        if ACTIVE.swap(true, Ordering::SeqCst) {
            return;
        }
        unsafe {
            HANDLER = Some(handler);
            AUTOSTART = Some(autostart);
            let w: Vec<u16> = tip.encode_utf16().take(127).collect();
            let t = &mut *std::ptr::addr_of_mut!(TIP);
            *t = [0; 128];
            t[..w.len()].copy_from_slice(&w);
        }
        std::thread::spawn(|| unsafe {
            let class = wide("RemoHostTray");
            let inst = GetModuleHandleW(None).unwrap_or_default();
            let wc = WNDCLASSW { lpfnWndProc: Some(proc_), hInstance: inst.into(), lpszClassName: PCWSTR(class.as_ptr()), ..Default::default() };
            RegisterClassW(&wc);
            let tb = wide("TaskbarCreated");
            TASKBAR_CREATED.store(RegisterWindowMessageW(PCWSTR(tb.as_ptr())), Ordering::SeqCst);
            let title = wide("Remo Frost");
            let Ok(hwnd) = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                PCWSTR(class.as_ptr()),
                PCWSTR(title.as_ptr()),
                WS_OVERLAPPED,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(inst.into()),
                None,
            ) else {
                ACTIVE.store(false, Ordering::SeqCst);
                return;
            };
            add(hwnd);
            HWND_V.store(hwnd.0 as isize, Ordering::SeqCst);
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            HWND_V.store(0, Ordering::SeqCst);
            ACTIVE.store(false, Ordering::SeqCst);
        });
    }
}

/// 秘密のファイル(CA の鍵など)を、SYSTEM と Administrators だけが読めるようにする
pub fn protect_file(path: &std::path::Path) {
    use std::os::windows::process::CommandExt;
    let ok = std::process::Command::new("icacls")
        .arg(path)
        .args(["/inheritance:r", "/grant:r", "*S-1-5-18:F", "*S-1-5-32-544:F"])
        .creation_flags(0x0800_0000)
        .stdout(std::process::Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if !ok {
        tracing::warn!("{} の権限を絞れませんでした", path.display());
    }
}

/* ---------------- 音声(WASAPI のループバック録音) ---------------- */

pub mod audio {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::time::Duration;
    use windows::Win32::Media::Audio::*;
    use windows::Win32::System::Com::*;

    struct Stop(Arc<AtomicBool>);
    impl Drop for Stop {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }

    /// スピーカーに出ている音を取り込み、16bit・ステレオにして渡す
    pub fn start() -> Option<crate::sidech::Audio> {
        let (tx, rx) = std::sync::mpsc::sync_channel::<Vec<u8>>(64);
        let (rtx, rrx) = std::sync::mpsc::channel::<u32>();
        let stop = Arc::new(AtomicBool::new(false));
        let s2 = stop.clone();
        std::thread::spawn(move || unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let r = (|| -> windows::core::Result<()> {
                let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
                let dev = en.GetDefaultAudioEndpoint(eRender, eConsole)?;
                let client: IAudioClient = dev.Activate(CLSCTX_ALL, None)?;
                let fmt = client.GetMixFormat()?;
                let f = *fmt;
                let ch = (f.nChannels as usize).max(1);
                let bits = f.wBitsPerSample;
                let rate = f.nSamplesPerSec;
                let float = f.wFormatTag == 3 || (f.wFormatTag == 0xFFFE && bits == 32);
                client.Initialize(AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_LOOPBACK, 1_000_000, 0, fmt, None)?;
                CoTaskMemFree(Some(fmt as _));
                let cap: IAudioCaptureClient = client.GetService()?;
                client.Start()?;
                let _ = rtx.send(rate);
                while !s2.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(10));
                    loop {
                        if cap.GetNextPacketSize()? == 0 {
                            break;
                        }
                        let mut data: *mut u8 = std::ptr::null_mut();
                        let mut frames = 0u32;
                        let mut flags = 0u32;
                        cap.GetBuffer(&mut data, &mut frames, &mut flags, None, None)?;
                        let silent = flags & (AUDCLNT_BUFFERFLAGS_SILENT.0 as u32) != 0;
                        let n = frames as usize;
                        let mut out = Vec::with_capacity(n * 4);
                        for i in 0..n {
                            for c in 0..2usize {
                                let sc = c.min(ch - 1);
                                let v: i16 = if silent || data.is_null() {
                                    0
                                } else if float {
                                    let p = data as *const f32;
                                    ((*p.add(i * ch + sc)).clamp(-1.0, 1.0) * 32767.0) as i16
                                } else if bits == 16 {
                                    *(data as *const i16).add(i * ch + sc)
                                } else {
                                    0
                                };
                                out.extend(v.to_le_bytes());
                            }
                        }
                        cap.ReleaseBuffer(frames)?;
                        match tx.try_send(out) {
                            Ok(()) | Err(std::sync::mpsc::TrySendError::Full(_)) => {}
                            Err(std::sync::mpsc::TrySendError::Disconnected(_)) => return client.Stop(),
                        }
                    }
                }
                client.Stop()
            })();
            if let Err(e) = r {
                tracing::warn!("音声を取り込めません: {e}");
                let _ = rtx.send(0);
            }
            CoUninitialize();
        });
        let rate = rrx.recv_timeout(Duration::from_secs(3)).ok().filter(|r| *r > 0)?;
        Some(crate::sidech::Audio::new(rate, rx, Box::new(Stop(stop))))
    }
}
