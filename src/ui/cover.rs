//! Tapa provisional: un rectángulo del color de la barra sobre una ventana nueva que aún no se ha pintado.
//!
//! Muchas apps (Alacritty, por ejemplo) se muestran en blanco mientras arrancan, y hasta que su hilo queda
//! libre no aceptan que las ocultemos. Nuestra propia ventana sí aparece al instante.
use crate::{domain::tree::Rect, platform::win::wide};
use std::{mem::zeroed, ptr::{null, null_mut}, sync::Once};
use windows_sys::Win32::{Graphics::Gdi::{CreateSolidBrush, UpdateWindow}, System::LibraryLoader::GetModuleHandleW, UI::WindowsAndMessaging::*};

/// Fondo de la barra (#16161e), en formato COLORREF.
const BG: u32 = 0x1E1616;

pub struct Cover(isize);
impl Drop for Cover {
    fn drop(&mut self) { unsafe { DestroyWindow(self.0 as _); } }
}

impl Cover {
    pub fn new(r: Rect) -> Cover {
        static REG: Once = Once::new();
        unsafe {
            let (inst, class) = (GetModuleHandleW(null()), wide("HyprwinCover"));
            REG.call_once(|| {
                let mut wc: WNDCLASSW = zeroed();
                wc.lpfnWndProc = Some(DefWindowProcW);
                wc.hInstance = inst;
                wc.lpszClassName = class.as_ptr();
                wc.hbrBackground = CreateSolidBrush(BG);
                RegisterClassW(&wc);
            });
            // Transparente al ratón: un clic en ese instante llega a lo que hay debajo.
            let w = CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST | WS_EX_LAYERED | WS_EX_TRANSPARENT,
                class.as_ptr(), null(), WS_POPUP, r.x, r.y, r.w, r.h, null_mut(), null_mut(), inst, null());
            SetLayeredWindowAttributes(w, 0, 255, LWA_ALPHA);
            ShowWindow(w, SW_SHOWNOACTIVATE);
            UpdateWindow(w);
            Cover(w as isize)
        }
    }
}
