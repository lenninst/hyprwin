//! Lleva el foco a la ventana que aloja una sesión (la app de Claude, Zed, una terminal…):
//! sube por los procesos padre hasta encontrar uno con ventana y se lo pide a hyprwin.

use std::collections::HashMap;
use windows_sys::Win32::Foundation::{CloseHandle, BOOL, HWND, INVALID_HANDLE_VALUE, LPARAM};
use windows_sys::Win32::System::DataExchange::COPYDATASTRUCT;
use windows_sys::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, FindWindowW, GetWindow, GetWindowTextLengthW, GetWindowThreadProcessId, IsWindowVisible, SendMessageW, GW_OWNER, WM_COPYDATA,
};

/// pid → pid del padre.
fn parents() -> HashMap<u32, u32> {
    let mut out = HashMap::new();
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE { return out }
        let mut e: PROCESSENTRY32W = std::mem::zeroed();
        e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut ok = Process32FirstW(snap, &mut e);
        while ok != 0 {
            out.insert(e.th32ProcessID, e.th32ParentProcessID);
            ok = Process32NextW(snap, &mut e);
        }
        CloseHandle(snap);
    }
    out
}

/// pids que tienen una ventana principal visible con título.
fn with_window() -> Vec<u32> {
    unsafe extern "system" fn each(w: HWND, lp: LPARAM) -> BOOL {
        let v = &mut *(lp as *mut Vec<u32>);
        if IsWindowVisible(w) != 0 && GetWindow(w, GW_OWNER).is_null() && GetWindowTextLengthW(w) > 0 {
            let mut pid = 0;
            GetWindowThreadProcessId(w, &mut pid);
            v.push(pid);
        }
        1
    }
    let mut v: Vec<u32> = Vec::new();
    unsafe { EnumWindows(Some(each), &mut v as *mut _ as LPARAM) };
    v
}

fn dispatch(cmd: &str) -> bool {
    let class: Vec<u16> = "HyprwinMain".encode_utf16().chain([0]).collect();
    unsafe {
        let w = FindWindowW(class.as_ptr(), std::ptr::null());
        if w.is_null() { return false }
        let d = COPYDATASTRUCT { dwData: 0, cbData: cmd.len() as u32, lpData: cmd.as_ptr() as *mut _ };
        SendMessageW(w, WM_COPYDATA, 0, &d as *const _ as LPARAM) == 1
    }
}

pub fn focus(pid: u32) -> Result<(), String> {
    let up = parents();
    let wins = with_window();
    let mut p = pid;
    for _ in 0..16 {
        if wins.contains(&p) {
            return if dispatch(&format!("focuswindow pid:{p}")) { Ok(()) } else { Err("hyprwin no está en marcha".into()) };
        }
        match up.get(&p) { Some(&q) if q != 0 && q != p => p = q, _ => break }
    }
    Err("No encuentro la ventana de esta sesión".into())
}
