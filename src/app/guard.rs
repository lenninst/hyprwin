//! Proceso guardián: si hyprwin muere sin limpiar, vuelve a mostrar las ventanas ocultas.
use crate::{domain::{config, tree}, platform::{tray, win}};
use windows_sys::Win32::{Foundation::CloseHandle, System::Threading::*};

pub fn guard(pid: u32) {
    unsafe {
        let p = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
        if p.is_null() { return }
        WaitForSingleObject(p, INFINITE);
        CloseHandle(p);
    }
    if config::dir().join("hidden.txt").exists() { win::log(format!("{} hyprwin terminó de golpe; recupero las ventanas", tray::now())) }
    restore_hidden();
}

pub fn restore_hidden() {
    let f = config::dir().join("hidden.txt");
    for l in std::fs::read_to_string(&f).unwrap_or_default().lines() {
        if let Some(a) = l.strip_prefix("area ") {
            let v: Vec<i32> = a.split(' ').filter_map(|x| x.parse().ok()).collect();
            if let [x, y, w, h] = v[..] { win::set_work(tree::Rect { x, y, w, h }) }
            continue;
        }
        // Ventana nueva que esperaba invisible a mostrarse.
        if let Some(a) = l.strip_prefix("alpha ") {
            let v: Vec<i64> = a.split(' ').filter_map(|x| x.parse().ok()).collect();
            if let [w, p] = v[..] { if win::exists(w as isize) && win::pid(w as isize) as i64 == p { win::alpha(w as isize, None) } }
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
