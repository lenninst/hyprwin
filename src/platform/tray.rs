//! Icono de bandeja (muestra el workspace actual), avisos, menús y arranque con Windows.
use crate::{app::main_hwnd, domain::config, platform::{input, win::{self, wide}}};
use std::{mem::{size_of, zeroed}, ptr::{null, null_mut}, sync::atomic::{AtomicBool, AtomicIsize, AtomicUsize, Ordering::Relaxed}};
use windows_sys::Win32::{Foundation::*, System::{Power::*, Registry::*, Shutdown::LockWorkStation, SystemInformation::GetLocalTime},
    UI::{Shell::*, WindowsAndMessaging::*}};

pub const TRAY_MSG: u32 = WM_APP + 1;
pub static MENU_OPEN: AtomicBool = AtomicBool::new(false);
static ICON: AtomicIsize = AtomicIsize::new(0);
static SHOWN: AtomicUsize = AtomicUsize::new(0);

/// Dígitos de 3x5 píxeles.
const FONT: [[u8; 5]; 10] = [[7, 5, 5, 5, 7], [2, 6, 2, 2, 7], [7, 1, 7, 4, 7], [7, 1, 7, 1, 7], [5, 5, 7, 1, 1],
    [7, 4, 7, 1, 7], [7, 4, 7, 5, 7], [7, 1, 1, 1, 1], [7, 5, 7, 5, 7], [7, 5, 7, 1, 7]];

fn icon(n: usize) -> HICON {
    let mut px = [0xFF1E_2030u32; 32 * 32];
    let digits: Vec<usize> = if n >= 10 { vec![n / 10, n % 10] } else { vec![n] };
    let k = if n >= 10 { 4 } else { 5 };
    let x0 = (32 - (digits.len() * 4 - 1) * k) / 2;
    let y0 = (32 - 5 * k) / 2;
    for (i, d) in digits.iter().enumerate() {
        for y in 0..5 * k { for x in 0..3 * k {
            if FONT[*d][y / k] >> (2 - x / k) & 1 == 1 { px[(y0 + y) * 32 + x0 + i * 4 * k + x] = 0xFF33_CCFF }
        } }
    }
    unsafe { CreateIcon(null_mut(), 32, 32, 1, 32, [0u8; 128].as_ptr(), px.as_ptr() as *const u8) }
}

fn put(dst: &mut [u16], s: &str) {
    let n = dst.len() - 1;
    for (d, c) in dst.iter_mut().zip(s.encode_utf16().take(n)) { *d = c }
}
fn data(flags: u32) -> NOTIFYICONDATAW {
    let mut d: NOTIFYICONDATAW = unsafe { zeroed() };
    d.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
    d.hWnd = main_hwnd();
    d.uID = 1;
    d.uFlags = flags;
    d
}

fn send(msg: u32, n: usize) {
    let i = icon(n);
    let mut d = data(NIF_ICON | NIF_TIP | NIF_MESSAGE);
    d.uCallbackMessage = TRAY_MSG;
    d.hIcon = i;
    put(&mut d.szTip, &format!("hyprwin: workspace {n}"));
    unsafe {
        Shell_NotifyIconW(msg, &d);
        let old = ICON.swap(i as isize, Relaxed);
        if old != 0 { DestroyIcon(old as HICON); }
    }
}
pub fn add() { send(NIM_ADD, SHOWN.load(Relaxed).max(1)) }
pub fn remove() { unsafe { Shell_NotifyIconW(NIM_DELETE, &data(0)); } }
pub fn workspace(n: usize) { if SHOWN.swap(n, Relaxed) != n { send(NIM_MODIFY, n) } }

pub fn notify(title: &str, text: &str) {
    let (title, text) = (title.to_string(), text.to_string());
    // En otro hilo: no hay que esperar a que el Explorador lo muestre.
    std::thread::spawn(move || {
        let mut d = data(NIF_INFO);
        put(&mut d.szInfoTitle, &title);
        put(&mut d.szInfo, &text);
        unsafe { Shell_NotifyIconW(NIM_MODIFY, &d); }
    });
}
pub fn notify_time() {
    let t = unsafe { let mut t: SYSTEMTIME = zeroed(); GetLocalTime(&mut t); t };
    notify(&format!("{:02}:{:02}", t.wHour, t.wMinute), &format!("{:02}/{:02}/{}", t.wDay, t.wMonth, t.wYear));
}
pub fn notify_battery() {
    let p = unsafe { let mut p: SYSTEM_POWER_STATUS = zeroed(); GetSystemPowerStatus(&mut p); p };
    let text = if p.BatteryLifePercent > 100 { "Sin batería".into() } else { format!("{}%{}", p.BatteryLifePercent, if p.ACLineStatus == 1 { ", cargando o enchufado" } else { "" }) };
    notify("Batería", &text);
}
pub fn settle_soon() { unsafe { SetTimer(main_hwnd(), 2, 150, None); } }
pub fn lock() { unsafe { LockWorkStation(); } }

pub fn popup(p: (i32, i32), flags: u32, items: &[(&str, bool)]) -> usize {
    unsafe {
        let m = CreatePopupMenu();
        for (i, (t, checked)) in items.iter().enumerate() { AppendMenuW(m, MF_STRING | if *checked { MF_CHECKED } else { 0 }, i + 1, wide(t).as_ptr()); }
        let before = win::foreground();
        let test = std::env::var_os("HYPRWIN_ONLY_CLASS").is_some();
        if test { win::log(format!("abre: {}", items.iter().map(|i| i.0).collect::<Vec<_>>().join("\t"))) }
        let mut r = 0;
        for _ in 0..3 {
            win::activate(main_hwnd() as isize);
            let by_user = || [1, 2, 0x0D, 0x1B].into_iter().filter(|k| input::tapped(*k)).count() > 0;
            by_user(); // olvida el clic o la tecla que abrió el menú
            MENU_OPEN.store(true, Relaxed);
            let t = std::time::Instant::now();
            r = TrackPopupMenu(m, TPM_RETURNCMD | TPM_NONOTIFY | flags, p.0, p.1, 0, main_hwnd(), null());
            // Cerrado al instante y no por el usuario ni por un atajo nuestro: fue un cambio de foco tardío de otra ventana.
            let ours = !MENU_OPEN.swap(false, Relaxed);
            if r != 0 || ours || by_user() || t.elapsed().as_millis() > 150 { break }
            if test { win::log(format!("menú cerrado solo a los {} ms, foco en {}", t.elapsed().as_millis(), win::class(win::foreground()))) }
        }
        PostMessageW(main_hwnd(), WM_NULL, 0, 0);
        DestroyMenu(m);
        // Al cancelar, el foco vuelve a donde estaba.
        if r == 0 && before != 0 && win::foreground() == main_hwnd() as isize { win::activate(before) }
        if test { win::log(format!("menú: opción {r} de {}", items.len())) }
        r as usize
    }
}
pub fn menu() -> Option<&'static str> {
    let items = [("Ver atajos", false), ("Editar configuración", false), ("Recargar configuración", false),
        ("Pausar atajos", input::PAUSED.load(Relaxed)), ("Iniciar con Windows", autostart()), ("Salir", false)];
    let n = popup(win::cursor(), TPM_RIGHTALIGN | TPM_BOTTOMALIGN, &items);
    ["keybindings", "editconfig", "reload", "pause", "autostart", "exit"].get(n.wrapping_sub(1)).copied()
}
/// Devuelve false si se canceló.
pub fn system_menu(c: (i32, i32)) -> bool {
    match popup(c, TPM_CENTERALIGN | TPM_VCENTERALIGN, &[("Bloquear", false), ("Suspender", false), ("Cerrar sesión", false), ("Reiniciar", false), ("Apagar", false)]) {
        1 => lock(),
        2 => unsafe { SetSuspendState(0, 0, 0); },
        3 => win::run("shutdown.exe", "/l"),
        4 => win::run("shutdown.exe", "/r /t 0"),
        5 => win::run("shutdown.exe", "/s /t 0"),
        _ => return false,
    }
    true
}

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
fn autostart() -> bool {
    unsafe { RegGetValueW(HKEY_CURRENT_USER, wide(RUN).as_ptr(), wide("hyprwin").as_ptr(), RRF_RT_REG_SZ, null_mut(), null_mut(), null_mut()) == 0 }
}
/// Copia el programa junto a la configuración y lo registra para el usuario actual.
pub fn toggle_autostart() {
    if autostart() {
        unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, wide(RUN).as_ptr(), wide("hyprwin").as_ptr()); }
        return notify("hyprwin", "Ya no arrancará con Windows");
    }
    let dst = config::dir().join("hyprwin.exe");
    let copied = match std::env::current_exe() {
        Ok(src) if src == dst => Ok(()),
        Ok(src) => std::fs::copy(src, &dst).map(|_| ()),
        Err(e) => Err(e),
    };
    if let Err(e) = copied { return notify("hyprwin", &format!("No pude copiar el programa: {e}")) }
    let v = wide(&format!("\"{}\"", dst.display()));
    let r = unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, wide(RUN).as_ptr(), wide("hyprwin").as_ptr(), REG_SZ, v.as_ptr() as *const _, (v.len() * 2) as u32) };
    notify("hyprwin", if r == 0 { "Arrancará con Windows" } else { "No pude registrar el arranque" });
}

/// Fecha y hora para el registro.
pub fn now() -> String {
    let mut t: windows_sys::Win32::Foundation::SYSTEMTIME = unsafe { std::mem::zeroed() };
    unsafe { windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut t); }
    format!("{}-{:02}-{:02} {:02}:{:02}:{:02}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond)
}
