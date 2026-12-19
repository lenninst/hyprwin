//! Envoltorios finos sobre Win32.
use crate::{app::{push, Ev}, domain::tree::{Rect, Win}};
use std::{ffi::c_void, mem::{size_of, zeroed}, ptr::{null, null_mut}};
use windows_sys::Win32::{Foundation::*, Graphics::{Dwm::*, Gdi::*}, System::{Com::*, Threading::*},
    UI::{HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi}, Input::KeyboardAndMouse::*, Shell::*, WindowsAndMessaging::*}};

/// Marca los eventos de entrada que inyectamos nosotros.
pub const MAGIC: usize = 0x4859_5052;

pub fn h(w: Win) -> HWND { w as HWND }
pub fn wide(s: &str) -> Vec<u16> { s.encode_utf16().chain([0]).collect() }
pub fn from_wide(b: &[u16]) -> String { String::from_utf16_lossy(&b[..b.iter().position(|c| *c == 0).unwrap_or(b.len())]) }

pub fn log(s: impl AsRef<str>) {
    use std::io::Write;
    let p = crate::domain::config::dir().join("hyprwin.log");
    if std::fs::metadata(&p).is_ok_and(|m| m.len() > 1_000_000) { let _ = std::fs::remove_file(&p); }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(p) { let _ = writeln!(f, "{}", s.as_ref()); }
}

pub fn class(w: Win) -> String { unsafe { let mut b = [0u16; 256]; GetClassNameW(h(w), b.as_mut_ptr(), 256); from_wide(&b) } }
pub fn title(w: Win) -> String { unsafe { let mut b = [0u16; 512]; GetWindowTextW(h(w), b.as_mut_ptr(), 512); from_wide(&b) } }
pub fn pid(w: Win) -> u32 { unsafe { let mut p = 0; GetWindowThreadProcessId(h(w), &mut p); p } }
pub fn exe(w: Win) -> String { path_of(pid(w)).rsplit('\\').next().unwrap_or("").to_lowercase() }
pub fn path_of(pid: u32) -> String {
    unsafe {
        let p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if p.is_null() { return String::new() }
        let (mut b, mut n) = ([0u16; 1024], 1024u32);
        let ok = QueryFullProcessImageNameW(p, 0, b.as_mut_ptr(), &mut n);
        CloseHandle(p);
        if ok == 0 { return String::new() }
        from_wide(&b)
    }
}
/// El proceso y sus antecesores, sin llegar a Explorer (que lanza casi todo).
pub fn ancestry(pid: u32) -> Vec<u32> {
    use windows_sys::Win32::System::Diagnostics::ToolHelp::*;
    let mut all = std::collections::HashMap::new();
    unsafe {
        let s = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if s == INVALID_HANDLE_VALUE { return vec![pid] }
        let mut e: PROCESSENTRY32W = zeroed();
        e.dwSize = size_of::<PROCESSENTRY32W>() as u32;
        let mut ok = Process32FirstW(s, &mut e);
        while ok != 0 { all.insert(e.th32ProcessID, (e.th32ParentProcessID, from_wide(&e.szExeFile).to_lowercase())); ok = Process32NextW(s, &mut e); }
        CloseHandle(s);
    }
    let mut v = vec![pid];
    while let Some((p, _)) = v.last().and_then(|p| all.get(p)) {
        let stop = all.get(p).is_none_or(|x| ["explorer.exe", "svchost.exe", "services.exe", "sihost.exe", "wininit.exe"].contains(&x.1.as_str()));
        if stop || v.contains(p) || v.len() > 6 { break }
        v.push(*p);
    }
    v
}
/// Ventana "de usuario": con título, sin dueño y no auxiliar.
pub fn is_app(w: Win) -> bool { !title(w).is_empty() && !owned(w) && ex_style(w) & (WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE) == 0 && !cloaked(w) }
pub fn file_icon(path: &str) -> isize {
    let mut i: HICON = null_mut();
    if !path.is_empty() { unsafe { ExtractIconExW(wide(path).as_ptr(), 0, &mut i, null_mut(), 1); } }
    i as isize
}
/// Icono propio (hay que destruirlo) de una ventana, 0 si no tiene.
pub fn window_icon(w: Win) -> isize {
    if class(w) == "ApplicationFrameWindow" { if let Ok(i) = unsafe { store_icon(w) } { return i } }
    for kind in [ICON_BIG, ICON_SMALL2, ICON_SMALL] {
        let mut r = 0usize;
        unsafe { SendMessageTimeoutW(h(w), WM_GETICON, kind as usize, 0, SMTO_ABORTIFHUNG, 60, &mut r); }
        if r != 0 { return unsafe { CopyIcon(r as HICON) as isize } }
    }
    for kind in [GCLP_HICON, GCLP_HICONSM] {
        let r = unsafe { GetClassLongPtrW(h(w), kind) };
        if r != 0 { return unsafe { CopyIcon(r as HICON) as isize } }
    }
    file_icon(&path_of(pid(w)))
}
/// Las apps de la Store (Configuración, Calculadora...) tienen el icono en el paquete, no en la ventana.
unsafe fn store_icon(w: Win) -> windows::core::Result<isize> {
    use windows::{core::{GUID, HSTRING}, Win32::{Foundation::{HWND as H, SIZE}, UI::Shell::{PropertiesSystem::*, *}}};
    let key = PROPERTYKEY { fmtid: GUID::from_u128(0x9F4C2855_9F79_4B39_A8D0_E1D42DE1D5F3), pid: 5 };
    let store: IPropertyStore = SHGetPropertyStoreForWindow(H(w as *mut c_void))?;
    let id = store.GetValue(&key)?.to_string();
    let f: IShellItemImageFactory = SHCreateItemFromParsingName(&HSTRING::from(format!("shell:AppsFolder\\{id}")), None)?;
    let bmp = f.GetImage(SIZE { cx: 32, cy: 32 }, SIIGBF_ICONONLY)?;
    let mask = CreateBitmap(32, 32, 1, 1, [0u8; 128].as_ptr() as *const c_void);
    let info = ICONINFO { fIcon: 1, xHotspot: 0, yHotspot: 0, hbmMask: mask, hbmColor: bmp.0 as HBITMAP };
    let i = CreateIconIndirect(&info);
    DeleteObject(mask);
    DeleteObject(bmp.0 as HBITMAP);
    if i.is_null() { Err(windows::core::Error::from_win32()) } else { Ok(i as isize) }
}
pub fn restore(w: Win) { unsafe { if iconic(w) { ShowWindowAsync(h(w), SW_RESTORE); } } activate(w) }
pub fn exists(w: Win) -> bool { unsafe { IsWindow(h(w)) != 0 } }
pub fn visible(w: Win) -> bool { unsafe { IsWindowVisible(h(w)) != 0 } }
pub fn iconic(w: Win) -> bool { unsafe { IsIconic(h(w)) != 0 } }
pub fn zoomed(w: Win) -> bool { unsafe { IsZoomed(h(w)) != 0 } }
pub fn foreground() -> Win { unsafe { GetForegroundWindow() as Win } }
pub fn style(w: Win) -> u32 { unsafe { GetWindowLongPtrW(h(w), GWL_STYLE) as u32 } }
pub fn ex_style(w: Win) -> u32 { unsafe { GetWindowLongPtrW(h(w), GWL_EXSTYLE) as u32 } }
pub fn is_root(w: Win) -> bool { unsafe { GetAncestor(h(w), GA_ROOT) as Win == w } }
pub fn owned(w: Win) -> bool { unsafe { !GetWindow(h(w), GW_OWNER).is_null() } }
pub fn cloaked(w: Win) -> bool {
    unsafe { let mut c = 0u32; DwmGetWindowAttribute(h(w), DWMWA_CLOAKED as u32, &mut c as *mut _ as *mut c_void, 4); c != 0 }
}
pub fn conv(r: RECT) -> Rect { Rect { x: r.left, y: r.top, w: r.right - r.left, h: r.bottom - r.top } }
pub fn raw_rect(w: Win) -> Rect { unsafe { let mut r: RECT = zeroed(); GetWindowRect(h(w), &mut r); conv(r) } }

/// Bordes invisibles de Windows alrededor del marco visible: (izq, arriba, der, abajo).
fn insets(w: Win) -> (i32, i32, i32, i32) {
    let o = raw_rect(w);
    let mut f: RECT = unsafe { zeroed() };
    let ok = unsafe { DwmGetWindowAttribute(h(w), DWMWA_EXTENDED_FRAME_BOUNDS as u32, &mut f as *mut _ as *mut c_void, size_of::<RECT>() as u32) } == 0;
    let i = (f.left - o.x, f.top - o.y, o.x + o.w - f.right, o.y + o.h - f.bottom);
    if ok && !zoomed(w) && [i.0, i.1, i.2, i.3].iter().all(|v| (0..40).contains(v)) { return i }
    if style(w) & WS_THICKFRAME == 0 { return (0, 0, 0, 0) }
    let n = 7 * unsafe { GetDpiForWindow(h(w)) } as i32 / 96;
    (n, 0, n, n)
}
/// Rectángulo visible (sin bordes invisibles).
pub fn rect(w: Win) -> Rect {
    let (o, i) = (raw_rect(w), insets(w));
    Rect { x: o.x + i.0, y: o.y + i.1, w: o.w - i.0 - i.2, h: o.h - i.1 - i.3 }
}
/// `top`: Some(true) encima de todo, Some(false) normal, None sin tocar el orden.
pub fn place(w: Win, r: Rect, top: Option<bool>) {
    let i = insets(w);
    let (after, z) = match top { Some(true) => (HWND_TOPMOST, 0), Some(false) => (HWND_NOTOPMOST, 0), None => (null_mut(), SWP_NOZORDER) };
    unsafe {
        if zoomed(w) { ShowWindowAsync(h(w), SW_SHOWNOACTIVATE); }
        SetWindowPos(h(w), after, r.x - i.0, r.y - i.1, r.w + i.0 + i.2, r.h + i.1 + i.3,
            SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS | SWP_NOOWNERZORDER | z);
    }
}
pub fn set_top(w: Win, top: bool) {
    unsafe {
        SetWindowPos(h(w), if top { HWND_TOPMOST } else { HWND_NOTOPMOST }, 0, 0, 0, 0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS | SWP_NOOWNERZORDER);
    }
}
pub fn show(w: Win, on: bool) {
    let c = if on { SW_SHOWNA } else { SW_HIDE };
    unsafe { if IsHungAppWindow(h(w)) != 0 { ShowWindowAsync(h(w), c); } else { ShowWindow(h(w), c); } }
}
pub fn maximize(w: Win) { unsafe { ShowWindowAsync(h(w), SW_MAXIMIZE); } }
pub const BORDER_DEFAULT: u32 = 0xFFFF_FFFF;
pub fn border(w: Win, c: u32) { unsafe { DwmSetWindowAttribute(h(w), DWMWA_BORDER_COLOR as u32, &c as *const _ as *const c_void, 4); } }
pub const FRAME: u32 = WS_CAPTION | WS_THICKFRAME;
/// Tiene la barra de título normal de Windows. Las que dibujan la suya (navegadores, Electron...) la llevan
/// dentro del contenido: su área cliente empieza arriba del todo.
pub fn has_title(w: Win) -> bool {
    if style(w) & WS_CAPTION != WS_CAPTION || iconic(w) || class(w) == "ApplicationFrameWindow" { return false }
    let mut p = POINT { x: 0, y: 0 };
    unsafe { ClientToScreen(h(w), &mut p) != 0 && p.y - raw_rect(w).y >= GetSystemMetricsForDpi(SM_CYCAPTION, GetDpiForWindow(h(w))) }
}
/// Quita el marco y la barra de título, o devuelve los de `bits`.
pub fn frame(w: Win, bits: Option<u32>) {
    unsafe {
        if IsHungAppWindow(h(w)) != 0 { return }
        let st = style(w);
        let new = match bits { Some(b) => st | b & FRAME, None => st & !FRAME };
        if st == new { return }
        SetWindowLongPtrW(h(w), GWL_STYLE, new as isize);
        // Sin marco, Windows 11 deja las esquinas rectas si no se le pide lo contrario.
        let c: i32 = if bits.is_some() { DWMWCP_DEFAULT } else { DWMWCP_ROUND };
        DwmSetWindowAttribute(h(w), DWMWA_WINDOW_CORNER_PREFERENCE as u32, &c as *const _ as *const c_void, 4);
        SetWindowPos(h(w), null_mut(), 0, 0, 0, 0, SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOOWNERZORDER | SWP_NOACTIVATE);
    }
}
pub fn shift() -> bool { unsafe { GetKeyState(VK_SHIFT as i32) < 0 } }
pub fn minimize(w: Win) { unsafe { ShowWindowAsync(h(w), SW_MINIMIZE); } }
/// Las ventanas de administrador rechazan cambios; así las detectamos.
pub fn controllable(w: Win) -> bool {
    unsafe { SetWindowPos(h(w), null_mut(), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS) != 0 }
}
pub fn alpha(w: Win, a: Option<u8>) {
    unsafe {
        let s = GetWindowLongPtrW(h(w), GWL_EXSTYLE);
        if let Some(a) = a {
            SetWindowLongPtrW(h(w), GWL_EXSTYLE, s | WS_EX_LAYERED as isize);
            SetLayeredWindowAttributes(h(w), 0, a, LWA_ALPHA);
        } else {
            SetLayeredWindowAttributes(h(w), 0, 255, LWA_ALPHA);
            SetWindowLongPtrW(h(w), GWL_EXSTYLE, s & !(WS_EX_LAYERED as isize));
        }
    }
}
pub fn activate(w: Win) {
    unsafe {
        // Un evento de entrada propio nos da permiso para cambiar la ventana en primer plano.
        let mut i: INPUT = zeroed();
        i.r#type = INPUT_MOUSE;
        i.Anonymous.mi.dwExtraInfo = MAGIC;
        // Si entra otra tecla justo en medio, Windows lo rechaza: repetir.
        for _ in 0..3 {
            SendInput(1, &i, size_of::<INPUT>() as i32);
            if SetForegroundWindow(h(w)) != 0 { break }
        }
    }
}
/// ¿El foco está en `w` o en un diálogo suyo?
pub fn has_focus(w: Win) -> bool { let f = foreground(); f == w || (f != 0 && unsafe { GetAncestor(h(f), GA_ROOTOWNER) } as Win == w) }
pub fn focus_desktop() { unsafe { activate(GetShellWindow() as Win) } }
pub fn close(w: Win) { unsafe { PostMessageW(h(w), WM_SYSCOMMAND, SC_CLOSE as usize, 0); } }
pub fn cursor() -> (i32, i32) { unsafe { let mut p: POINT = zeroed(); GetCursorPos(&mut p); (p.x, p.y) } }
pub fn at_point(p: (i32, i32)) -> Win { unsafe { GetAncestor(WindowFromPoint(POINT { x: p.0, y: p.1 }), GA_ROOT) as Win } }

pub fn windows() -> Vec<Win> {
    unsafe extern "system" fn cb(w: HWND, l: LPARAM) -> BOOL { (*(l as *mut Vec<Win>)).push(w as Win); 1 }
    let mut v: Vec<Win> = vec![];
    unsafe { EnumWindows(Some(cb), &mut v as *mut _ as LPARAM); }
    v
}

pub struct Mon { pub name: String, pub full: Rect, pub work: Rect, pub ws: usize }
/// Monitores, el principal primero.
pub fn monitors() -> Vec<Mon> {
    unsafe extern "system" fn cb(m: HMONITOR, _: HDC, _: *mut RECT, l: LPARAM) -> BOOL {
        let mut i: MONITORINFOEXW = zeroed();
        i.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        if GetMonitorInfoW(m, &mut i as *mut _ as *mut MONITORINFO) != 0 {
            (*(l as *mut Vec<(bool, Mon)>)).push((i.monitorInfo.dwFlags & 1 == 0,
                Mon { name: from_wide(&i.szDevice), full: conv(i.monitorInfo.rcMonitor), work: conv(i.monitorInfo.rcWork), ws: 0 }));
        }
        1
    }
    let mut v: Vec<(bool, Mon)> = vec![];
    unsafe { EnumDisplayMonitors(null_mut(), null(), Some(cb), &mut v as *mut _ as LPARAM); }
    v.sort_by_key(|(secondary, m)| (*secondary, m.full.x, m.full.y));
    v.into_iter().map(|x| x.1).collect()
}

/// Cambia el espacio que ocupan las ventanas maximizadas en el monitor que contiene `r`.
pub fn set_work(r: Rect) {
    if !monitors().iter().any(|m| m.work != r && m.full.contains(r.x, r.y) && m.full.contains(r.x + r.w - 1, r.y + r.h - 1)) { return }
    let mut c = RECT { left: r.x, top: r.y, right: r.x + r.w, bottom: r.y + r.h };
    unsafe {
        SystemParametersInfoW(SPI_SETWORKAREA, 0, &mut c as *mut _ as *mut c_void, 0);
        // Aviso sin esperar respuesta: una app colgada no debe frenarnos.
        SendNotifyMessageW(HWND_BROADCAST, WM_SETTINGCHANGE, SPI_SETWORKAREA as usize, 0);
    }
}

pub fn taskbars() -> Vec<Win> {
    windows().into_iter().filter(|w| ["Shell_TrayWnd", "Shell_SecondaryTrayWnd"].contains(&class(*w).as_str()) && pid(*w) != std::process::id()).collect()
}

/// Separa "programa argumentos", respetando comillas.
pub fn split_cmd(s: &str) -> (&str, &str) {
    let s = s.trim();
    if let Some((f, a)) = s.strip_prefix('"').and_then(|r| r.split_once('"')) { return (f, a.trim()) }
    s.split_once(' ').map(|(f, a)| (f, a.trim())).unwrap_or((s, ""))
}
/// %VAR% -> valor; lo desconocido queda igual (importante para URLs con %20).
fn expand(s: &str) -> String {
    std::env::vars().filter(|v| !v.0.is_empty()).fold(s.to_string(), |s, (k, v)| s.replace(&format!("%{k}%"), &v))
}
pub fn run(file: &str, args: &str) {
    let (f, a) = (expand(file), expand(args));
    std::thread::spawn(move || unsafe {
        CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32);
        let home = wide(&std::env::var("USERPROFILE").unwrap_or_default());
        let r = ShellExecuteW(null_mut(), null(), wide(&f).as_ptr(), wide(&a).as_ptr(), home.as_ptr(), SW_SHOWNORMAL) as isize;
        if r <= 32 {
            log(format!("no pude abrir '{f} {a}' (código {r})"));
            push(Ev::Notify(format!("No pude abrir: {f}")));
        }
        CoUninitialize();
    });
}
/// Abre algo del sistema con un verbo ("open", "runas").
pub fn open(verb: &'static str, target: &str, name: &str) {
    let (t, n) = (wide(target), name.to_string());
    std::thread::spawn(move || unsafe {
        CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32);
        let home = wide(&std::env::var("USERPROFILE").unwrap_or_default());
        let r = ShellExecuteW(null_mut(), wide(verb).as_ptr(), t.as_ptr(), null(), home.as_ptr(), SW_SHOWNORMAL) as isize;
        // 5: el usuario dijo que no al permiso de administrador.
        if r <= 32 && r != 5 { log(format!("no pude abrir {n} (código {r})")); push(Ev::Notify(format!("No pude abrir {n}"))) }
        CoUninitialize();
    });
}
/// Ejecutable del navegador predeterminado.
pub fn browser() -> String {
    unsafe {
        let (mut b, mut n) = ([0u16; 1024], 1024u32);
        let r = AssocQueryStringW(0, ASSOCSTR_EXECUTABLE, wide("https").as_ptr(), wide("open").as_ptr(), b.as_mut_ptr(), &mut n);
        if r == 0 { from_wide(&b) } else { "msedge.exe".into() }
    }
}
