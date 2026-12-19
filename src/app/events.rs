//! Bus de eventos: los callbacks de Windows solo encolan; todo se procesa en orden en el bucle principal.
use crate::{domain::tree, platform::tray};
use std::{collections::VecDeque, sync::{atomic::{AtomicIsize, Ordering::Relaxed}, Mutex}};
use windows_sys::Win32::{Foundation::HWND, UI::WindowsAndMessaging::{PostMessageW, WM_APP, WM_CANCELMODE}};

#[derive(Debug)]
pub enum Ev {
    Action(String, String), Window(u32, tree::Win), Move, DragStart(bool, (i32, i32)), DragEnd((i32, i32)),
    Notify(String), Display, Settle, Sweep, TrayMenu, Goto(tree::Win), AudioMenu, MoreIcons,
}

static QUEUE: Mutex<VecDeque<Ev>> = Mutex::new(VecDeque::new());
pub(super) static MAIN: AtomicIsize = AtomicIsize::new(0);

pub fn main_hwnd() -> HWND { MAIN.load(Relaxed) as HWND }
pub fn push(e: Ev) {
    // Un menú abierto detiene el bucle principal: un atajo lo cierra y se ejecuta.
    if matches!(e, Ev::Action(..) | Ev::DragStart(..)) && tray::MENU_OPEN.swap(false, Relaxed) { unsafe { PostMessageW(main_hwnd(), WM_CANCELMODE, 0, 0); } }
    if let Ok(mut q) = QUEUE.lock() { q.push_back(e) }
    unsafe { PostMessageW(main_hwnd(), WM_APP, 0, 0); }
}
pub(super) fn pop() -> Option<Ev> { QUEUE.lock().ok()?.pop_front() }
