#![windows_subsystem = "windows"]
//! hyprwin: atajos y tiling de Hyprland/Omarchy en Windows.
mod apps;
mod audio;
mod bar;
mod config;
mod glass;
mod input;
mod launcher;
mod systray;
mod tray;
mod tree;
mod win;
mod wm;

use std::{collections::VecDeque, mem::zeroed, ptr::{null, null_mut}, sync::{atomic::{AtomicIsize, AtomicU32, Ordering::Relaxed}, Mutex}};
use windows_sys::Win32::{Foundation::*, System::{DataExchange::COPYDATASTRUCT, LibraryLoader::GetModuleHandleW, Threading::*},
    UI::{Accessibility::*, HiDpi::*, WindowsAndMessaging::*}};

#[derive(Debug)]
pub enum Ev {
    Action(String, String), Window(u32, tree::Win), Move, DragStart(bool, (i32, i32)), DragEnd((i32, i32)),
    Notify(String), Display, Settle, Sweep, TrayMenu, Goto(tree::Win), AudioMenu, MoreIcons,
}

// Los callbacks de Windows solo encolan; todo se procesa en orden en el bucle principal.
static QUEUE: Mutex<VecDeque<Ev>> = Mutex::new(VecDeque::new());
static MAIN: AtomicIsize = AtomicIsize::new(0);
static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);
const CLASS: &str = "HyprwinMain";

pub fn main_hwnd() -> HWND { MAIN.load(Relaxed) as HWND }
pub fn push(e: Ev) {
    // Un menú abierto detiene el bucle principal: un atajo lo cierra y se ejecuta.
    if matches!(e, Ev::Action(..) | Ev::DragStart(..)) && tray::MENU_OPEN.swap(false, Relaxed) { unsafe { PostMessageW(main_hwnd(), WM_CANCELMODE, 0, 0); } }
    if let Ok(mut q) = QUEUE.lock() { q.push_back(e) }
    unsafe { PostMessageW(main_hwnd(), WM_APP, 0, 0); }
}
fn pop() -> Option<Ev> { QUEUE.lock().ok()?.pop_front() }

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

/// Proceso guardián: si hyprwin muere sin limpiar, vuelve a mostrar las ventanas ocultas.
fn guard(pid: u32) {
    unsafe {
        let p = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
        if p.is_null() { return }
        WaitForSingleObject(p, INFINITE);
        CloseHandle(p);
    }
    if config::dir().join("hidden.txt").exists() { win::log(format!("{} hyprwin terminó de golpe; recupero las ventanas", tray::now())) }
    restore_hidden();
}
fn restore_hidden() {
    let f = config::dir().join("hidden.txt");
    for l in std::fs::read_to_string(&f).unwrap_or_default().lines() {
        if let Some(a) = l.strip_prefix("area ") {
            let v: Vec<i32> = a.split(' ').filter_map(|x| x.parse().ok()).collect();
            if let [x, y, w, h] = v[..] { win::set_work(tree::Rect { x, y, w, h }) }
            continue;
        }
        if let Some(a) = l.strip_prefix("frame ") {
            let v: Vec<i64> = a.split(' ').filter_map(|x| x.parse().ok()).collect();
            if let [w, p, st] = v[..] { if win::exists(w as isize) && win::pid(w as isize) as i64 == p { win::frame(w as isize, Some(st as u32)) } }
            continue;
        }
        if let Some((w, p)) = l.split_once(' ') {
            if let (Ok(w), Ok(p)) = (w.parse::<isize>(), p.parse::<u32>()) { if win::exists(w) && win::pid(w) == p { win::show(w, true) } }
        }
    }
    let _ = std::fs::remove_file(f);
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2); }
    let running = unsafe { FindWindowW(win::wide(CLASS).as_ptr(), null()) };
    match args.first().map(String::as_str) {
        Some("--guard") => return guard(args.get(1).and_then(|p| p.parse().ok()).unwrap_or(0)),
        Some("dispatch") if args.len() > 1 => {
            let s = args[1..].join(" ");
            let d = COPYDATASTRUCT { dwData: 0, cbData: s.len() as u32, lpData: s.as_ptr() as *mut _ };
            let ok = !running.is_null() && unsafe { SendMessageW(running, WM_COPYDATA, 0, &d as *const _ as LPARAM) } == 1;
            std::process::exit(if ok { 0 } else { 1 });
        }
        Some(_) => std::process::exit(2),
        None => {}
    }
    if !running.is_null() { return } // ya está en marcha
    let _ = std::fs::create_dir_all(config::dir());
    restore_hidden();
    std::panic::set_hook(Box::new(|i| win::log(format!("fallo interno: {i}"))));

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
        let mut wm = wm::Wm::new();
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
