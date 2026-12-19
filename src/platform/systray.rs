//! Iconos de las apps en segundo plano.
//! Las apps mandan sus iconos a la primera ventana de clase "Shell_TrayWnd". Ponemos una nuestra
//! delante, tomamos nota y reenviamos todo a la de Windows, que sigue funcionando igual.
//! Va en su propio hilo: el Explorador puede tardar segundos en contestar y no debe frenar lo demás.
use crate::{app::main_hwnd, domain::tree::Win, platform::win::{self, wide}, ui::bar};
use std::{mem::zeroed, ptr::{null, null_mut}, sync::{atomic::{AtomicIsize, Ordering::Relaxed}, mpsc, Mutex}};
use windows_sys::Win32::{Foundation::*, System::{DataExchange::COPYDATASTRUCT, LibraryLoader::GetModuleHandleW}, UI::WindowsAndMessaging::*};

#[derive(Clone, PartialEq, Debug)]
pub struct Icon { pub hwnd: Win, pub id: u32, guid: [u8; 16], msg: u32, version: u32, pub icon: isize, pub tip: String, hidden: bool }

static ICONS: Mutex<Vec<Icon>> = Mutex::new(vec![]);
static HOST: AtomicIsize = AtomicIsize::new(0);

pub fn list() -> Vec<Icon> {
    ICONS.lock().map(|v| v.iter().filter(|i| !i.hidden && i.icon != 0 && i.hwnd != main_hwnd() as Win && !is_system(&i.guid)).cloned().collect()).unwrap_or_default()
}

/// Volumen, red y batería de Windows: la barra ya tiene los suyos (GUID 7820AE73/74/75-...).
fn is_system(g: &[u8; 16]) -> bool { (0x73..=0x75).contains(&g[0]) && g[1..4] == [0xAE, 0x20, 0x78] }

fn u32_at(b: &[u8], o: usize) -> Option<u32> { Some(u32::from_le_bytes(b.get(o..o + 4)?.try_into().ok()?)) }

/// Interpreta el mensaje de Shell_NotifyIcon: firma, orden y NOTIFYICONDATA de 32 bits.
fn apply(v: &mut Vec<Icon>, b: &[u8], copy: impl Fn(isize) -> isize, free: impl Fn(isize)) -> Option<()> {
    if u32_at(b, 0)? != 0x3475_3423 { return None }
    let (order, flags) = (u32_at(b, 4)?, u32_at(b, 20)?);
    let (hwnd, id) = (u32_at(b, 12)? as i32 as Win, u32_at(b, 16)?);
    let guid: [u8; 16] = if flags & 0x20 != 0 { b.get(944..960)?.try_into().ok()? } else { [0; 16] };
    let mut at = v.iter().position(|i| if guid != [0; 16] { i.guid == guid } else { i.hwnd == hwnd && i.id == id });
    match order {
        2 => { if let Some(i) = at { free(v.remove(i).icon) } return Some(()) }
        4 => { let i = &mut v[at?]; i.version = u32_at(b, 808)?; return Some(()) }
        0 | 1 => {}
        _ => return None,
    }
    if at.is_none() {
        v.push(Icon { hwnd, id, guid, msg: 0, version: 0, icon: 0, tip: String::new(), hidden: false });
        at = Some(v.len() - 1);
    }
    let i = &mut v[at?];
    if hwnd != 0 { i.hwnd = hwnd }
    if flags & 1 != 0 { i.msg = u32_at(b, 24)? }
    if flags & 2 != 0 { let new = copy(u32_at(b, 28)? as i32 as isize); free(std::mem::replace(&mut i.icon, new)) }
    if flags & 4 != 0 {
        let t: Vec<u16> = b.get(32..288)?.chunks(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        i.tip = win::from_wide(&t);
    }
    if flags & 8 != 0 && u32_at(b, 292)? & 1 != 0 { i.hidden = u32_at(b, 288)? & 1 != 0 }
    Some(())
}

/// Reenvía a la barra de Windows lo que ya hemos apuntado, en orden y sin que la app espere:
/// (ventana que lo manda, mensaje, copia del icono para que siga vivo hasta entregarlo).
static QUEUE: Mutex<Option<mpsc::Sender<(WPARAM, Vec<u8>, isize)>>> = Mutex::new(None);
fn forward(from: WPARAM, b: &[u8]) {
    let mut b = b.to_vec();
    let mut icon = 0;
    if u32_at(&b, 20).is_some_and(|f| f & 2 != 0) {
        if let Some(h) = u32_at(&b, 28).filter(|h| *h != 0) {
            icon = unsafe { CopyIcon(h as i32 as isize as HICON) as isize };
            if icon != 0 { b[28..32].copy_from_slice(&(icon as u32).to_le_bytes()) }
        }
    }
    let Ok(mut q) = QUEUE.lock() else { return };
    let tx = q.get_or_insert_with(|| {
        let (tx, rx) = mpsc::channel::<(WPARAM, Vec<u8>, isize)>();
        std::thread::spawn(move || for (from, mut b, icon) in rx {
            let d = COPYDATASTRUCT { dwData: 1, cbData: b.len() as u32, lpData: b.as_mut_ptr() as *mut _ };
            let (real, mut r) = (real_taskbar(), 0usize);
            unsafe {
                if !real.is_null() { SendMessageTimeoutW(real, WM_COPYDATA, from, &d as *const _ as LPARAM, SMTO_ABORTIFHUNG, 5000, &mut r); }
                if icon != 0 { DestroyIcon(icon as HICON); }
            }
        });
        tx
    });
    let _ = tx.send((from, b, icon));
}

fn real_taskbar() -> HWND { win::taskbars().first().map_or(null_mut(), |w| *w as HWND) }

unsafe extern "system" fn proc(w: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if m == WM_COPYDATA && lp != 0 {
        let d = &*(lp as *const COPYDATASTRUCT);
        if d.dwData == 1 && !d.lpData.is_null() && d.cbData <= 4096 {
            let b = std::slice::from_raw_parts(d.lpData as *const u8, d.cbData as usize);
            let ours = ICONS.lock().is_ok_and(|mut v| apply(&mut v, b, |h| CopyIcon(h as HICON) as isize, |h| { if h != 0 { DestroyIcon(h as HICON); } }).is_some());
            if ours { bar::invalidate(); forward(wp, b); return 1 }
        }
        let mut r = 0usize;
        let real = real_taskbar();
        if !real.is_null() { SendMessageTimeoutW(real, m, wp, lp, SMTO_ABORTIFHUNG, 1000, &mut r); }
        return r as LRESULT;
    }
    // Otros programas hablan con la barra por su clase: pasarles la de verdad.
    if m >= WM_USER && m < 0xC000 { let real = real_taskbar(); if !real.is_null() { return SendMessageW(real, m, wp, lp) } }
    if m == WM_DESTROY { PostQuitMessage(0); return 0 }
    DefWindowProcW(w, m, wp, lp)
}

pub fn enable(on: bool) {
    if !on {
        let old = HOST.swap(0, Relaxed);
        if old != 0 { unsafe { PostMessageW(old as HWND, WM_CLOSE, 0, 0); } }
        return;
    }
    if HOST.load(Relaxed) != 0 { return }
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || host(tx));
    if rx.recv() != Ok(true) { win::log("no pude crear la bandeja") }
}
fn host(ready: mpsc::Sender<bool>) {
    unsafe {
        let (inst, class) = (GetModuleHandleW(null()), wide("Shell_TrayWnd"));
        let mut wc: WNDCLASSW = zeroed();
        wc.lpfnWndProc = Some(proc);
        wc.hInstance = inst;
        wc.lpszClassName = class.as_ptr();
        RegisterClassW(&wc);
        let w = CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST, class.as_ptr(), null(), WS_POPUP, 0, 0, 0, 0, null_mut(), null_mut(), inst, null());
        if w.is_null() { let _ = ready.send(false); return }
        // Si hyprwin corre como administrador, dejar que las apps normales manden sus iconos.
        ChangeWindowMessageFilterEx(w, WM_COPYDATA, MSGFLT_ALLOW, null_mut());
        HOST.store(w as isize, Relaxed);
        keep_first();
        let _ = ready.send(true);
        // Pide a las apps ya abiertas que vuelvan a enviar su icono.
        SendNotifyMessageW(HWND_BROADCAST, RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()), 0, 0);
        let mut m: MSG = zeroed();
        while GetMessageW(&mut m, null_mut(), 0, 0) > 0 { DispatchMessageW(&m); }
    }
}

/// Sigue siendo la primera de su clase y olvida iconos de apps cerradas.
pub fn keep_first() {
    let w = HOST.load(Relaxed) as HWND;
    if w.is_null() { return }
    unsafe {
        if FindWindowW(wide("Shell_TrayWnd").as_ptr(), null()) != w { SetWindowPos(w, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS); }
    }
    let Ok(mut v) = ICONS.lock() else { return };
    let n = v.len();
    v.retain(|i| { let ok = win::exists(i.hwnd); if !ok && i.icon != 0 { unsafe { DestroyIcon(i.icon as HICON); } } ok });
    if v.len() != n { drop(v); bar::invalidate() }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Click { Left, Right, Double }

/// Reproduce el clic como lo haría la barra de Windows.
pub fn click(hwnd: Win, id: u32, c: Click) {
    let Some(i) = list().into_iter().find(|i| i.hwnd == hwnd && i.id == id) else { return };
    let p = win::cursor();
    let msgs: &[u32] = match c {
        Click::Left => &[WM_LBUTTONDOWN, WM_LBUTTONUP, 0x400],
        Click::Double => &[WM_LBUTTONDBLCLK, WM_LBUTTONUP],
        Click::Right => &[WM_RBUTTONDOWN, WM_RBUTTONUP, WM_CONTEXTMENU],
    };
    unsafe {
        AllowSetForegroundWindow(win::pid(i.hwnd));
        for m in msgs {
            if matches!(*m, 0x400 | WM_CONTEXTMENU) && i.version < 3 { continue }
            let (w, l) = if i.version >= 4 {
                ((p.0 as u16 as usize) | (p.1 as u16 as usize) << 16, (*m | (i.id & 0xFFFF) << 16) as isize)
            } else { (i.id as usize, *m as isize) };
            SendNotifyMessageW(i.hwnd as HWND, i.msg, w, l);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn msg(order: u32, flags: u32, tip: &str) -> Vec<u8> {
        let mut b = vec![0u8; 964];
        let mut put = |o: usize, v: u32| b[o..o + 4].copy_from_slice(&v.to_le_bytes());
        for (o, v) in [(0, 0x3475_3423), (4, order), (8, 956), (12, 77), (16, 5), (20, flags), (24, 0x8001), (28, 9), (808, 4)] { put(o, v) }
        for (i, c) in tip.encode_utf16().enumerate() { b[32 + i * 2..34 + i * 2].copy_from_slice(&c.to_le_bytes()) }
        b
    }
    #[test] fn add_modify_version_delete() {
        let mut v = vec![];
        let mut go = |b: &[u8]| { let r = apply(&mut v, b, |h| h, |_| {}); (r, v.clone()) };
        let (_, l) = go(&msg(0, 7, "Telegram"));
        assert_eq!((l[0].hwnd, l[0].id, l[0].msg, l[0].icon, l[0].tip.as_str()), (77, 5, 0x8001, 9, "Telegram"));
        assert_eq!(go(&msg(4, 0, "")).1[0].version, 4);
        let (_, l) = go(&msg(1, 4, "Nuevo"));
        assert_eq!((l.len(), l[0].tip.as_str(), l[0].version), (1, "Nuevo", 4));
        assert!(go(&msg(2, 0, "")).1.is_empty());
        assert!(go(&[1, 2, 3]).0.is_none());
    }
}
