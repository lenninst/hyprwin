//! Terminal mínima sobre la consola de Windows: dibujo con secuencias VT y teclado con
//! `ReadConsoleInputW`. Evita dependencias que en la toolchain GNU necesitan `dlltool`.

use std::io::Write;
use windows_sys::Win32::Foundation::{HANDLE, WAIT_OBJECT_0};
use windows_sys::Win32::System::Console::{
    GetConsoleMode, GetConsoleScreenBufferInfo, GetStdHandle, ReadConsoleInputW, SetConsoleMode, CONSOLE_MODE,
    CONSOLE_SCREEN_BUFFER_INFO, ENABLE_EXTENDED_FLAGS, ENABLE_PROCESSED_OUTPUT, ENABLE_VIRTUAL_TERMINAL_PROCESSING,
    ENABLE_WINDOW_INPUT, INPUT_RECORD, KEY_EVENT, LEFT_CTRL_PRESSED, RIGHT_CTRL_PRESSED, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
};
use windows_sys::Win32::System::Threading::WaitForSingleObject;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Key { Char(char), Ctrl(char), Up, Down, PageUp, PageDown, Home, End, Left, Right, Tab, Enter, Esc }

pub struct Term { inp: HANDLE, out: HANDLE, modes: (CONSOLE_MODE, CONSOLE_MODE) }

impl Term {
    pub fn open(title: &str) -> Term {
        unsafe {
            let (inp, out) = (GetStdHandle(STD_INPUT_HANDLE), GetStdHandle(STD_OUTPUT_HANDLE));
            let (mut mi, mut mo) = (0, 0);
            GetConsoleMode(inp, &mut mi);
            GetConsoleMode(out, &mut mo);
            // Entrada sin eco ni modo línea; salida que entiende VT.
            SetConsoleMode(inp, ENABLE_WINDOW_INPUT | ENABLE_EXTENDED_FLAGS);
            SetConsoleMode(out, mo | ENABLE_PROCESSED_OUTPUT | ENABLE_VIRTUAL_TERMINAL_PROCESSING);
            let t = Term { inp, out, modes: (mi, mo) };
            t.raw(&format!("\x1b[?1049h\x1b[?25l\x1b]0;{title}\x07"));
            t
        }
    }

    pub fn raw(&self, s: &str) {
        let mut o = std::io::stdout().lock();
        let _ = o.write_all(s.as_bytes());
        let _ = o.flush();
    }

    pub fn size(&self) -> (usize, usize) {
        unsafe {
            let mut i: CONSOLE_SCREEN_BUFFER_INFO = std::mem::zeroed();
            if GetConsoleScreenBufferInfo(self.out, &mut i) == 0 { return (80, 24) }
            let r = i.srWindow;
            ((r.Right - r.Left + 1).max(1) as usize, (r.Bottom - r.Top + 1).max(1) as usize)
        }
    }

    /// Espera hasta `ms` milisegundos por una tecla. `Some(None)` = otro evento (p. ej. cambio de tamaño).
    pub fn poll(&self, ms: u32) -> Option<Option<Key>> {
        unsafe {
            if WaitForSingleObject(self.inp, ms) != WAIT_OBJECT_0 { return None }
            let mut rec: INPUT_RECORD = std::mem::zeroed();
            let mut n = 0;
            if ReadConsoleInputW(self.inp, &mut rec, 1, &mut n) == 0 || n == 0 { return Some(None) }
            if rec.EventType as u32 != KEY_EVENT { return Some(None) }
            let k = rec.Event.KeyEvent;
            if k.bKeyDown == 0 { return Some(None) }
            let ctrl = k.dwControlKeyState & (LEFT_CTRL_PRESSED | RIGHT_CTRL_PRESSED) != 0;
            let ch = char::from_u32(k.uChar.UnicodeChar as u32).unwrap_or('\0');
            Some(Some(match k.wVirtualKeyCode {
                VK_UP => Key::Up, VK_DOWN => Key::Down, VK_LEFT => Key::Left, VK_RIGHT => Key::Right,
                VK_PRIOR => Key::PageUp, VK_NEXT => Key::PageDown, VK_HOME => Key::Home, VK_END => Key::End,
                VK_TAB => Key::Tab, VK_RETURN => Key::Enter, VK_ESCAPE => Key::Esc,
                vk if ctrl && (0x41..=0x5A).contains(&vk) => Key::Ctrl((vk as u8 as char).to_ascii_lowercase()),
                _ if ch >= ' ' => Key::Char(ch),
                _ => return Some(None),
            }))
        }
    }
}

impl Drop for Term {
    fn drop(&mut self) {
        self.raw("\x1b[0m\x1b[?25h\x1b[?1049l");
        unsafe { SetConsoleMode(self.inp, self.modes.0); SetConsoleMode(self.out, self.modes.1); }
    }
}
