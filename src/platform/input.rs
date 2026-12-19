//! Hooks de teclado y ratón, en su propio hilo para no frenar nunca la entrada.
use crate::{app::{push, Ev}, domain::config::*, platform::win::MAGIC};
use std::{mem::{size_of, zeroed}, ptr::null_mut, sync::{atomic::{AtomicBool, AtomicI32, Ordering::Relaxed}, Mutex, RwLock}};
use windows_sys::Win32::{Foundation::*, System::LibraryLoader::GetModuleHandleW, UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*}};

pub static BINDS: RwLock<Vec<Bind>> = RwLock::new(vec![]);
pub static PAUSED: AtomicBool = AtomicBool::new(false);
/// La tecla Windows sola abre nuestro panel en vez del menú Inicio.
pub static LAUNCHER: AtomicBool = AtomicBool::new(false);
/// Super está pulsada y no se ha usado con nada más.
static ALONE: AtomicBool = AtomicBool::new(false);
pub static FOLLOW: AtomicBool = AtomicBool::new(true);
pub static MOVE_PENDING: AtomicBool = AtomicBool::new(false);
/// Botón con el que se está arrastrando (0 izq, 1 der) o -1.
static DRAG: AtomicI32 = AtomicI32::new(-1);
/// Teclas que hemos capturado y siguen pulsadas.
static HELD: Mutex<Vec<u32>> = Mutex::new(vec![]);

/// Pulsada ahora o en algún momento desde la última consulta.
pub fn tapped(vk: u16) -> bool { unsafe { GetAsyncKeyState(vk as i32) != 0 } }
pub fn down(vk: u16) -> bool { unsafe { GetAsyncKeyState(vk as i32) < 0 } }
fn mods() -> u8 {
    (if down(VK_LWIN) || down(VK_RWIN) { SUPER } else { 0 }) | (if down(VK_CONTROL) { CTRL } else { 0 })
        | (if down(VK_SHIFT) { SHIFT } else { 0 }) | (if down(VK_MENU) { ALT } else { 0 })
}
fn key(vk: u16, up: bool) -> INPUT {
    let ext = matches!(vk, 0x21..=0x28 | 0x2D | 0x2E | 0x5B | 0x5C | 0xA3 | 0xA5);
    unsafe {
        let mut i: INPUT = zeroed();
        i.r#type = INPUT_KEYBOARD;
        i.Anonymous.ki = KEYBDINPUT { wVk: vk, wScan: MapVirtualKeyW(vk as u32, 0) as u16,
            dwFlags: (if up { KEYEVENTF_KEYUP } else { 0 }) | (if ext { KEYEVENTF_EXTENDEDKEY } else { 0 }), time: 0, dwExtraInfo: MAGIC };
        i
    }
}
fn send(v: &[INPUT]) { unsafe { SendInput(v.len() as u32, v.as_ptr(), size_of::<INPUT>() as i32); } }
/// Tecla sin significado: evita que al soltar Super/Alt se abra Inicio o el menú de la app.
const NOOP: u16 = 0xE8;
fn mask() { send(&[key(NOOP, false), key(NOOP, true)]) }

/// Envía una combinación soltando antes los modificadores que el usuario mantiene pulsados.
/// `restore` los vuelve a pulsar después; solo es seguro desde el hook, donde Windows retiene
/// las pulsaciones del usuario hasta que terminamos y no pueden colarse en medio.
pub fn send_combo(m: u8, vk: u16, restore: bool) {
    let held: Vec<u16> = [VK_LWIN, VK_RWIN, VK_LSHIFT, VK_RSHIFT, VK_LCONTROL, VK_RCONTROL, VK_LMENU, VK_RMENU].into_iter().filter(|v| down(*v)).collect();
    let want: Vec<u16> = [(SUPER, VK_LWIN), (CTRL, VK_LCONTROL), (SHIFT, VK_LSHIFT), (ALT, VK_LMENU)].iter().filter(|x| m & x.0 != 0).map(|x| x.1).collect();
    let mut v = vec![key(NOOP, false), key(NOOP, true)];
    v.extend(held.iter().map(|k| key(*k, true)));
    v.extend(want.iter().map(|k| key(*k, false)));
    v.extend([key(vk, false), key(vk, true)]);
    v.extend(want.iter().rev().map(|k| key(*k, true)));
    if restore && !held.is_empty() {
        v.extend(held.iter().map(|k| key(*k, false)));
        v.extend([key(NOOP, false), key(NOOP, true)]);
    }
    send(&v);
}
/// Argumento de `sendshortcut`: "CTRL, INSERT".
pub fn parse_combo(arg: &str) -> Option<(u8, u16)> {
    let (m, k) = arg.split_once(',')?;
    match parse_key(k)? { Key::Vk(k) => Some((parse_mods(m).ok()?, k)), _ => None }
}

fn find(m: u8, f: impl Fn(Key) -> bool) -> Option<(bool, String, String)> {
    BINDS.read().ok()?.iter().find(|b| b.mods == m && f(b.key)).map(|b| (b.repeat, b.cmd.clone(), b.arg.clone()))
}

unsafe extern "system" fn keyboard(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let pass = || CallNextHookEx(null_mut(), code, wp, lp);
    if code < 0 { return pass() }
    let k = &*(lp as *const KBDLLHOOKSTRUCT);
    let vk = k.vkCode;
    if k.dwExtraInfo != MAGIC && !PAUSED.load(Relaxed) {
        let up = wp as u32 == WM_KEYUP || wp as u32 == WM_SYSKEYUP;
        if !matches!(vk, 0x5B | 0x5C) { if !up { ALONE.store(false, Relaxed) } }
        else if !up { if !down(vk as u16) { ALONE.store(mods() == 0 && !down(1) && !down(2), Relaxed) } }
        else if ALONE.swap(false, Relaxed) && LAUNCHER.load(Relaxed) {
            // Con una tecla de por medio, Windows no abre Inicio al soltarla.
            send(&[key(NOOP, false), key(NOOP, true), key(vk as u16, true)]);
            push(Ev::Action("launcher".into(), String::new()));
            return 1;
        }
    }
    if k.dwExtraInfo == MAGIC || PAUSED.load(Relaxed) || matches!(vk, 0x5B | 0x5C | 0x10..=0x12 | 0xA0..=0xA5) { return pass() }
    let Ok(mut held) = HELD.lock() else { return pass() };
    let at = held.iter().position(|x| *x == vk);
    if wp as u32 == WM_KEYUP || wp as u32 == WM_SYSKEYUP {
        if let Some(i) = at { held.remove(i); return 1 }
        return pass();
    }
    let hit = find(mods(), |x| x == Key::Vk(vk as u16) || (x == Key::Scan(k.scanCode) && k.flags & LLKHF_EXTENDED == 0));
    if hit.is_some() && at.is_none() { held.push(vk) }
    drop(held);
    match hit {
        Some((repeat, cmd, arg)) => {
            if at.is_none() || repeat {
                match parse_combo(&arg).filter(|_| cmd == "sendshortcut") {
                    Some((m, k)) => send_combo(m, k, true),
                    None => { mask(); push(Ev::Action(cmd, arg)) }
                }
            }
            1
        }
        None if at.is_some() => 1,
        None => pass(),
    }
}

unsafe extern "system" fn mouse(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let pass = || CallNextHookEx(null_mut(), code, wp, lp);
    if code < 0 { return pass() }
    let m = &*(lp as *const MSLLHOOKSTRUCT);
    if m.dwExtraInfo == MAGIC || PAUSED.load(Relaxed) { return pass() }
    let pt = (m.pt.x, m.pt.y);
    let drag = DRAG.load(Relaxed);
    if wp as u32 != WM_MOUSEMOVE { ALONE.store(false, Relaxed) }
    match wp as u32 {
        WM_MOUSEMOVE => if (drag >= 0 || FOLLOW.load(Relaxed)) && !MOVE_PENDING.swap(true, Relaxed) { push(Ev::Move) },
        x @ (WM_LBUTTONDOWN | WM_RBUTTONDOWN) if drag < 0 => {
            let b = (x == WM_RBUTTONDOWN) as u16;
            if let Some((_, cmd, _)) = find(mods(), |k| k == Key::Mouse(b)) {
                DRAG.store(b as i32, Relaxed);
                mask();
                push(Ev::DragStart(cmd == "resizewindow", pt));
                return 1;
            }
        }
        WM_LBUTTONUP if drag == 0 => { DRAG.store(-1, Relaxed); push(Ev::DragEnd(pt)); return 1 }
        WM_RBUTTONUP if drag == 1 => { DRAG.store(-1, Relaxed); push(Ev::DragEnd(pt)); return 1 }
        WM_MOUSEWHEEL => {
            let want = if (m.mouseData >> 16) as i16 > 0 { Key::WheelUp } else { Key::WheelDown };
            if let Some((_, cmd, arg)) = find(mods(), |k| k == want) { mask(); push(Ev::Action(cmd, arg)); return 1 }
        }
        _ => {}
    }
    pass()
}

pub fn start() {
    std::thread::spawn(|| unsafe {
        let inst = GetModuleHandleW(std::ptr::null());
        let a = SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard), inst, 0);
        let b = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse), inst, 0);
        if a.is_null() || b.is_null() {
            crate::platform::win::log("no pude instalar los hooks de teclado/ratón");
            push(Ev::Notify("No pude capturar el teclado o el ratón".into()));
        }
        let mut msg: MSG = zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 { DispatchMessageW(&msg); }
    });
}
