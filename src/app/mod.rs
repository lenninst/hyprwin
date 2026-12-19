//! Arranque y bucle principal: crea la ventana oculta, instala los hooks y reparte los eventos al gestor.
mod events;
mod guard;

pub use events::{main_hwnd, push, Ev};
pub use guard::guard;

use crate::{domain::config, platform::{input, tray, win}, ui::glass, wm::Wm};
use events::{pop, MAIN};
use std::{mem::zeroed, ptr::{null, null_mut}, sync::atomic::{AtomicU32, Ordering::Relaxed}};
use windows_sys::Win32::{Foundation::*, System::{DataExchange::COPYDATASTRUCT, LibraryLoader::GetModuleHandleW},
    UI::{Accessibility::*, WindowsAndMessaging::*}};

static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);
pub const CLASS: &str = "HyprwinMain";

/// Ventana de una instancia ya en marcha, si la hay.
pub fn running() -> HWND { unsafe { FindWindowW(win::wide(CLASS).as_ptr(), null()) } }

/// Envía una orden a la instancia en marcha. Devuelve si la aceptó.
pub fn dispatch(running: HWND, s: &str) -> bool {
    let d = COPYDATASTRUCT { dwData: 0, cbData: s.len() as u32, lpData: s.as_ptr() as *mut _ };
    !running.is_null() && unsafe { SendMessageW(running, WM_COPYDATA, 0, &d as *const _ as LPARAM) } == 1
}

unsafe extern "system" fn wndproc(w: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match m {
        WM_TIMER => {
            if wp == 2 { KillTimer(w, 2); }
            push(if wp == 2 { Ev::Settle } else { Ev::Sweep });
            0
        }
        WM_DISPLAYCHANGE => { push(Ev::Display); 0 }
        WM_SETTINGCHANGE if wp == SPI_SETDESKWALLPAPER as usize => { glass::refresh(); 0 }
        WM_SETTINGCHANGE if wp == SPI_SETWORKAREA as usize => { push(Ev::Display); 0 }
        tray::TRAY_MSG => { if matches!(lp as u32, WM_LBUTTONUP | WM_RBUTTONUP) { push(Ev::TrayMenu) } 0 }
        WM_COPYDATA => {
            let d = &*(lp as *const COPYDATASTRUCT);
            if d.lpData.is_null() || d.cbData > 8192 { return 0 }
            let s = String::from_utf8_lossy(std::slice::from_raw_parts(d.lpData as *const u8, d.cbData as usize)).into_owned();
            let (c, a) = s.split_once(' ').unwrap_or((&s, ""));
            push(Ev::Action(c.into(), if c == "exit" { "orden dispatch".into() } else { a.into() }));
            1
        }
        WM_CLOSE => { push(Ev::Action("exit".into(), "cierre pedido por Windows u otro programa".into())); 0 }
        _ if m != 0 && m == TASKBAR_CREATED.load(Relaxed) => { tray::add(); 0 }
        _ => DefWindowProcW(w, m, wp, lp),
    }
}

unsafe extern "system" fn on_event(_: HWINEVENTHOOK, e: u32, w: HWND, obj: i32, child: i32, _: u32, _: u32) {
    if obj == 0 && child == 0 && !w.is_null() && (e == EVENT_OBJECT_DESTROY || win::is_root(w as isize)) { push(Ev::Window(e, w as isize)) }
}

pub fn run() {
    let _ = std::fs::create_dir_all(config::dir());
    guard::restore_hidden();
    std::panic::set_hook(Box::new(|i| win::log(format!("fallo interno: {i}"))));
    // Los programas que lancemos encuentran nuestros otros ejecutables (p. ej. hyprwin-agents).
    if let Some(dir) = std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.to_path_buf())) {
        let path = std::env::var_os("PATH").unwrap_or_default();
        let joined = std::env::join_paths(std::iter::once(dir).chain(std::env::split_paths(&path))).unwrap_or(path);
        std::env::set_var("PATH", joined);
    }

    unsafe {
        let inst = GetModuleHandleW(null());
        let class = win::wide(CLASS);
        let mut wc: WNDCLASSW = zeroed();
        wc.lpfnWndProc = Some(wndproc);
        wc.hInstance = inst;
        wc.lpszClassName = class.as_ptr();
        RegisterClassW(&wc);
        // Ventana normal oculta: las de solo mensajes no reciben avisos como WM_DISPLAYCHANGE.
        let w = CreateWindowExW(WS_EX_TOOLWINDOW, class.as_ptr(), class.as_ptr(), WS_POPUP, 0, 0, 0, 0, null_mut(), null_mut(), inst, null());
        if w.is_null() { return win::log("no pude crear la ventana principal") }
        MAIN.store(w as isize, Relaxed);
        TASKBAR_CREATED.store(RegisterWindowMessageW(win::wide("TaskbarCreated").as_ptr()), Relaxed);

        if let Ok(exe) = std::env::current_exe() {
            if let Err(e) = std::process::Command::new(exe).args(["--guard", &std::process::id().to_string()]).spawn() { win::log(format!("sin guardián: {e}")) }
        }
        tray::add();
        for (a, b) in [(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND), (EVENT_SYSTEM_MOVESIZEEND, EVENT_SYSTEM_MOVESIZEEND),
            (EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZEEND), (EVENT_OBJECT_DESTROY, EVENT_OBJECT_HIDE), (EVENT_OBJECT_CLOAKED, EVENT_OBJECT_UNCLOAKED)] {
            SetWinEventHook(a, b, null_mut(), Some(on_event), 0, 0, WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS);
        }
        windows_sys::Win32::System::Com::CoInitializeEx(null(), windows_sys::Win32::System::Com::COINIT_APARTMENTTHREADED as u32);
        let mut wm = Wm::new();
        input::start();
        SetTimer(w, 1, 2000, None);

        let test = std::env::var_os("HYPRWIN_ONLY_CLASS").is_some();
        let mut msg: MSG = zeroed();
        while !wm.quit && GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
            while let Some(e) = pop() {
                let (t, what) = (std::time::Instant::now(), if test { format!("{e:?}") } else { String::new() });
                wm.handle(e);
                if test && t.elapsed().as_millis() > 300 { win::log(format!("lento: {what} {} ms", t.elapsed().as_millis())) }
                if wm.quit { break }
            }
        }
        let t = std::time::Instant::now();
        wm.cleanup();
        if test { win::log(format!("limpieza: {} ms", t.elapsed().as_millis())) }
        tray::remove();
    }
}
