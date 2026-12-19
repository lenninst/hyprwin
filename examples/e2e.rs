//! Prueba real: abre ventanas propias, lanza hyprwin limitado a ellas y pulsa los atajos.
//! Uso: cargo build && cargo run --example e2e   (no toques el teclado mientras corre)
use std::{ffi::c_void, mem::{size_of, zeroed}, process::{Child, Command}, ptr::{null, null_mut}, sync::{atomic::{AtomicU32, Ordering::SeqCst}, mpsc}, time::{Duration, Instant}};
use windows_sys::Win32::{Foundation::*, Graphics::{Dwm::*, Gdi::*}, System::LibraryLoader::GetModuleHandleW,
    UI::{HiDpi::*, Input::KeyboardAndMouse::*, WindowsAndMessaging::*}};

type R = (i32, i32, i32, i32); // x, y, ancho, alto
/// Última tecla normal recibida por una ventana de prueba: vk | ctrl<<8 | shift<<9 | win<<10.
static LAST_KEY: AtomicU32 = AtomicU32::new(0);
static TRAY: AtomicU32 = AtomicU32::new(0);
static TRAY_LEFT: AtomicU32 = AtomicU32::new(0);
const WIN: u16 = VK_LWIN; const SHIFT: u16 = VK_LSHIFT; const ALT: u16 = VK_LMENU;

fn wide(s: &str) -> Vec<u16> { s.encode_utf16().chain([0]).collect() }
unsafe extern "system" fn proc(w: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if m == WM_KEYDOWN && !matches!(wp, 0x10..=0x12 | 0x5B | 0x5C | 0xE8) {
        let d = |k: u16| (GetKeyState(k as i32) < 0) as u32;
        LAST_KEY.store(wp as u32 | d(VK_CONTROL) << 8 | d(VK_SHIFT) << 9 | d(VK_LWIN) << 10, SeqCst);
    }
    if m == WM_APP + 7 { TRAY.store(lp as u32, SeqCst); if matches!(lp as u32, WM_LBUTTONUP) { TRAY_LEFT.store(wp as u32, SeqCst) } return 0 }
    if m == WM_DESTROY { PostQuitMessage(0); return 0 }
    DefWindowProcW(w, m, wp, lp)
}
fn open(name: &'static str) -> isize {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || unsafe {
        let w = CreateWindowExW(0, wide("HyprwinTest").as_ptr(), wide(name).as_ptr(), WS_OVERLAPPEDWINDOW | WS_VISIBLE, 120, 120, 640, 420, null_mut(), null_mut(), GetModuleHandleW(null()), null());
        tx.send(w as isize).unwrap();
        let mut m: MSG = zeroed();
        while GetMessageW(&mut m, null_mut(), 0, 0) > 0 { TranslateMessage(&m); DispatchMessageW(&m); }
    });
    rx.recv().unwrap()
}
fn rect(w: isize) -> R {
    unsafe {
        let mut r: RECT = zeroed();
        DwmGetWindowAttribute(w as HWND, DWMWA_EXTENDED_FRAME_BOUNDS as u32, &mut r as *mut _ as *mut c_void, size_of::<RECT>() as u32);
        (r.left, r.top, r.right - r.left, r.bottom - r.top)
    }
}
/// Conserva la barra de título y el marco.
fn framed(w: isize) -> bool { unsafe { GetWindowLongPtrW(w as HWND, GWL_STYLE) as u32 & (WS_CAPTION | WS_THICKFRAME) == WS_CAPTION | WS_THICKFRAME } }
fn vis(w: isize) -> bool { unsafe { IsWindowVisible(w as HWND) != 0 } }
fn fg() -> isize { unsafe { GetForegroundWindow() as isize } }
/// El menú ya acepta teclas (no basta con que se vea).
fn in_menu() -> bool { unsafe { let mut g: GUITHREADINFO = zeroed(); g.cbSize = size_of::<GUITHREADINFO>() as u32; GetGUIThreadInfo(0, &mut g) != 0 && g.flags & GUI_INMENUMODE != 0 } }
/// El menú visible de hyprwin (Windows guarda otros ocultos de la misma clase).
fn menu() -> isize {
    unsafe {
        let (mut p, mut q) = (0, 0);
        GetWindowThreadProcessId(FindWindowW(wide("HyprwinMain").as_ptr(), null()), &mut p);
        let mut m = null_mut();
        loop {
            m = FindWindowExW(null_mut(), m, wide("#32768").as_ptr(), null());
            if m.is_null() { return 0 }
            GetWindowThreadProcessId(m, &mut q);
            if p == q && IsWindowVisible(m) != 0 { return m as isize }
        }
    }
}
fn top(w: isize) -> bool { unsafe { GetWindowLongPtrW(w as HWND, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST != 0 } }
fn near(a: R, b: R) -> bool { [(a.0, b.0), (a.1, b.1), (a.2, b.2), (a.3, b.3)].iter().all(|(x, y)| (x - y).abs() <= 2) }
fn until(f: impl Fn() -> bool) -> bool {
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(5) { if f() { return true } std::thread::sleep(Duration::from_millis(15)); }
    false
}
fn press(keys: &[u16]) {
    unsafe {
        let mk = |k: u16, up: bool| {
            let mut i: INPUT = zeroed();
            i.r#type = INPUT_KEYBOARD;
            let ext = matches!(k, 0x25..=0x28 | 0x5B);
            if k >= 0x100 {
                i.Anonymous.ki = KEYBDINPUT { wVk: 0, wScan: k - 0x100, dwFlags: KEYEVENTF_SCANCODE | (if up { KEYEVENTF_KEYUP } else { 0 }), time: 0, dwExtraInfo: 0 };
                return i;
            }
            i.Anonymous.ki = KEYBDINPUT { wVk: k, wScan: MapVirtualKeyW(k as u32, 0) as u16, dwFlags: (if up { KEYEVENTF_KEYUP } else { 0 }) | (if ext { KEYEVENTF_EXTENDEDKEY } else { 0 }), time: 0, dwExtraInfo: 0 };
            i
        };
        for (k, up) in keys.iter().map(|k| (*k, false)).chain(keys.iter().rev().map(|k| (*k, true))) {
            SendInput(1, &mk(k, up), size_of::<INPUT>() as i32);
            std::thread::sleep(Duration::from_millis(12));
        }
    }
}

fn key(k: u16, up: bool) { unsafe { keybd_event(k as u8, 0, if up { KEYEVENTF_KEYUP } else { 0 } | KEYEVENTF_EXTENDEDKEY, 0) } }
fn mouse(flags: u32, data: i32) {
    unsafe {
        let mut i: INPUT = zeroed();
        i.r#type = INPUT_MOUSE;
        i.Anonymous.mi.dwFlags = flags;
        i.Anonymous.mi.mouseData = data as _;
        SendInput(1, &i, size_of::<INPUT>() as i32);
    }
    std::thread::sleep(Duration::from_millis(20));
}
fn go(p: (i32, i32)) {
    let (x, y, w, h) = unsafe { (GetSystemMetrics(SM_XVIRTUALSCREEN), GetSystemMetrics(SM_YVIRTUALSCREEN), GetSystemMetrics(SM_CXVIRTUALSCREEN), GetSystemMetrics(SM_CYVIRTUALSCREEN)) };
    unsafe {
        let mut i: INPUT = zeroed();
        i.r#type = INPUT_MOUSE;
        i.Anonymous.mi.dx = ((p.0 - x) as i64 * 65536 / w as i64) as i32 + 1;
        i.Anonymous.mi.dy = ((p.1 - y) as i64 * 65536 / h as i64) as i32 + 1;
        i.Anonymous.mi.dwFlags = MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK;
        SendInput(1, &i, size_of::<INPUT>() as i32);
    }
    std::thread::sleep(Duration::from_millis(20));
}
/// Arrastra con Super pulsado, en varios pasos como una mano real.
fn drag(down: u32, up: u32, from: (i32, i32), to: (i32, i32)) {
    go(from);
    key(WIN, false);
    mouse(down, 0);
    for i in 1..=8 { go((from.0 + (to.0 - from.0) * i / 8, from.1 + (to.1 - from.1) * i / 8)) }
    mouse(up, 0);
    key(WIN, true);
}
fn mid(r: R) -> (i32, i32) { (r.0 + r.2 / 2, r.1 + r.3 / 2) }

/// Captura una zona de la pantalla como BMP.
fn shot(r: R) -> Vec<u8> {
    unsafe {
        let s = GetDC(null_mut());
        let dc = CreateCompatibleDC(s);
        let bmp = CreateCompatibleBitmap(s, r.2, r.3);
        let old = SelectObject(dc, bmp);
        BitBlt(dc, 0, 0, r.2, r.3, s, r.0, r.1, SRCCOPY);
        SelectObject(dc, old);
        let mut bi: BITMAPINFO = zeroed();
        bi.bmiHeader.biSize = 40;
        bi.bmiHeader.biWidth = r.2;
        bi.bmiHeader.biHeight = r.3;
        bi.bmiHeader.biPlanes = 1;
        bi.bmiHeader.biBitCount = 32;
        let mut px = vec![0u8; (r.2 * r.3 * 4) as usize];
        GetDIBits(dc, bmp, 0, r.3 as u32, px.as_mut_ptr() as *mut _, &mut bi, DIB_RGB_COLORS);
        DeleteObject(bmp); DeleteDC(dc); ReleaseDC(null_mut(), s);
        let mut f = b"BM".to_vec();
        f.extend((54 + px.len() as u32).to_le_bytes()); f.extend([0u8; 4]); f.extend(54u32.to_le_bytes());
        f.extend(40u32.to_le_bytes()); f.extend(r.2.to_le_bytes()); f.extend(r.3.to_le_bytes());
        f.extend(1u16.to_le_bytes()); f.extend(32u16.to_le_bytes()); f.extend([0u8; 24]);
        f.extend(px);
        f
    }
}

fn tray_icon(order: u32, w: isize) -> bool {
    use windows_sys::Win32::UI::Shell::*;
    unsafe {
        let mut d: NOTIFYICONDATAW = zeroed();
        d.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
        d.hWnd = w as HWND;
        d.uID = 42;
        d.uFlags = NIF_ICON | NIF_TIP | NIF_MESSAGE;
        d.uCallbackMessage = WM_APP + 7;
        d.hIcon = LoadIconW(null_mut(), IDI_WARNING);
        for (a, c) in d.szTip.iter_mut().zip("zzq-prueba-hyprwin".encode_utf16()) { *a = c }
        Shell_NotifyIconW(order, &d) != 0
    }
}
/// WAV en bucle con varios tonos, a volumen muy bajo.
fn tone() -> Vec<u8> {
    let s: Vec<u8> = (0..48000).flat_map(|i| {
        let t = i as f32 / 48000.0 * std::f32::consts::TAU;
        (([110.0, 440.0, 1500.0, 5000.0].iter().map(|h| (t * h).sin()).sum::<f32>() * 250.0) as i16).to_le_bytes()
    }).collect();
    let mut f = b"RIFF".to_vec();
    f.extend((36 + s.len() as u32).to_le_bytes()); f.extend(b"WAVEfmt "); f.extend(16u32.to_le_bytes());
    f.extend(1u16.to_le_bytes()); f.extend(1u16.to_le_bytes()); f.extend(48000u32.to_le_bytes()); f.extend(96000u32.to_le_bytes());
    f.extend(2u16.to_le_bytes()); f.extend(16u16.to_le_bytes()); f.extend(b"data"); f.extend((s.len() as u32).to_le_bytes()); f.extend(s);
    f
}

/// Registra la prueba como reproductor en Windows; al pausar o reproducir, para o pone el tono.
fn player(w: isize, wav: &'static [u8]) -> windows::core::Result<windows::Media::SystemMediaTransportControls> {
    use windows::{core::{factory, HSTRING}, Foundation::TypedEventHandler, Media::*, Win32::{Foundation::HWND as H, System::WinRT::*}};
    unsafe { let _ = RoInitialize(RO_INIT_MULTITHREADED); }
    let c: SystemMediaTransportControls = unsafe { factory::<SystemMediaTransportControls, ISystemMediaTransportControlsInterop>()?.GetForWindow(H(w as *mut c_void))? };
    c.SetIsEnabled(true)?;
    c.SetIsPlayEnabled(true)?;
    c.SetIsPauseEnabled(true)?;
    let d = c.DisplayUpdater()?;
    d.SetType(MediaPlaybackType::Music)?;
    d.MusicProperties()?.SetTitle(&HSTRING::from("tono de prueba"))?;
    d.Update()?;
    c.SetPlaybackStatus(MediaPlaybackStatus::Playing)?;
    c.ButtonPressed(&TypedEventHandler::new(move |c: &Option<SystemMediaTransportControls>, e: &Option<SystemMediaTransportControlsButtonPressedEventArgs>| {
        let (Some(c), Some(e)) = (c, e) else { return Ok(()) };
        match e.Button()? {
            SystemMediaTransportControlsButton::Pause => { sound(None); c.SetPlaybackStatus(MediaPlaybackStatus::Paused) }
            SystemMediaTransportControlsButton::Play => { sound(Some(wav)); c.SetPlaybackStatus(MediaPlaybackStatus::Playing) }
            _ => Ok(()),
        }
    }))?;
    Ok(c)
}
fn sound(wav: Option<&'static [u8]>) {
    use windows_sys::Win32::Media::Audio::*;
    unsafe { match wav { Some(w) => PlaySoundW(w.as_ptr() as *const u16, null_mut(), SND_MEMORY | SND_ASYNC | SND_LOOP), None => PlaySoundW(null(), null_mut(), 0) }; }
}

struct App(Child);


impl Drop for App { fn drop(&mut self) { let _ = self.0.kill(); let _ = self.0.wait(); } }

fn state(ws: &[isize], f: isize) -> String {
    let mut b = [0u16; 64];
    unsafe { GetClassNameW(fg() as HWND, b.as_mut_ptr(), 64); }
    format!("visibles {:?}, f={}, foco={} ({})", ws.iter().map(|w| vis(*w)).collect::<Vec<_>>(), ws.iter().position(|w| *w == f).unwrap_or(9),
        ws.iter().position(|w| *w == fg()).map_or("otra".into(), |i| i.to_string()), String::from_utf16_lossy(&b).trim_end_matches('\0'))
}
struct T { ok: u32, bad: u32 }
impl T {
    fn check(&mut self, name: &str, f: impl Fn() -> bool) {
        let z = Instant::now();
        let good = until(f);
        if z.elapsed().as_millis() > 1200 { println!("      tardó {} ms: {name}", z.elapsed().as_millis()) }
        if good { self.ok += 1; println!("ok    {name}") } else { self.bad += 1; println!("FALLO {name}  [foco {}, menú {}, tecla {:x}]", state(&[], 0), in_menu(), LAST_KEY.load(SeqCst)) }
    }
}

fn main() {
    unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2); }
    let exe = std::env::current_exe().unwrap().parent().unwrap().parent().unwrap().join("hyprwin.exe");
    let dir = std::env::temp_dir().join(format!("hyprwin-e2e-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("hyprwin.conf"), include_str!("../hyprwin.conf").replace("follow_mouse = 1", "follow_mouse = 0").replace("bar = 1", "bar = 0").replace("gaps_in = 0", "gaps_in = 5").replace("gaps_out = 0", "gaps_out = 10")).unwrap();
    let cmd = |args: &[&str]| { let mut c = Command::new(&exe); c.args(args).env("HYPRWIN_DIR", &dir).env("HYPRWIN_ONLY_CLASS", "HyprwinTest"); c };
    unsafe {
        assert!(FindWindowW(wide("HyprwinMain").as_ptr(), null()).is_null(), "hyprwin ya está en marcha: ciérralo antes");
        let mut wc: WNDCLASSW = zeroed();
        let c = wide("HyprwinTest");
        wc.lpfnWndProc = Some(proc);
        wc.hInstance = GetModuleHandleW(null());
        wc.lpszClassName = c.as_ptr();
        wc.hbrBackground = 6 as HBRUSH;
        wc.hCursor = LoadCursorW(null_mut(), IDC_ARROW);
        RegisterClassW(&wc);
    }
    let (full, work): (R, R) = unsafe {
        let mut i: MONITORINFO = zeroed();
        i.cbSize = size_of::<MONITORINFO>() as u32;
        GetMonitorInfoW(MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY), &mut i);
        let c = |r: RECT| (r.left, r.top, r.right - r.left, r.bottom - r.top);
        (c(i.rcMonitor), c(i.rcWork))
    };
    let work_now = || -> R { unsafe {
        let mut i: MONITORINFO = zeroed();
        i.cbSize = size_of::<MONITORINFO>() as u32;
        GetMonitorInfoW(MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY), &mut i);
        (i.rcWork.left, i.rcWork.top, i.rcWork.right - i.rcWork.left, i.rcWork.bottom - i.rcWork.top)
    } };
    let mut t = T { ok: 0, bad: 0 };
    let a = open("A");
    let orig = rect(a);
    let mut app = App(cmd(&[]).spawn().unwrap());
    let whole = (work.0 + 10, work.1 + 10, work.2 - 20, work.3 - 20);
    t.check("una ventana llena el monitor con gaps", || near(rect(a), whole));
    std::thread::sleep(Duration::from_millis(300)); // los hooks arrancan justo después
    let b = open("B");
    t.check("dos ventanas en columnas", || near(rect(a), (whole.0, whole.1, work.2 / 2 - 15, whole.3)) && rect(b).0 > rect(a).0 + rect(a).2);
    let c = open("C");
    t.check("dwindle: la tercera va debajo de la segunda", || (rect(c).0 - rect(b).0).abs() <= 2 && rect(c).1 > rect(b).1 + 50 && fg() == c);
    if t.bad > 0 { println!("sin tiling básico no envío teclas (A {:?}, B {:?}, C {:?}, esperado A {whole:?})", rect(a), rect(b), rect(c)); drop(app); std::process::exit(1) }

    let top_gap = |w: isize| unsafe { let mut p = POINT { x: 0, y: 0 }; ClientToScreen(w as HWND, &mut p); p.y - rect(w).1 };
    t.check("en tiling no hay barras de título", || [a, b, c].iter().all(|w| !framed(*w) && top_gap(*w) <= 1));
    press(&[WIN, SHIFT, 0x48]); t.check("Super+Shift+H las muestra", || [a, b, c].iter().all(|w| framed(*w) && top_gap(*w) > 15) && near(rect(a), (whole.0, whole.1, work.2 / 2 - 15, whole.3)));
    press(&[WIN, SHIFT, 0x48]); t.check("y las vuelve a quitar", || [a, b, c].iter().all(|w| !framed(*w)) && near(rect(a), (whole.0, whole.1, work.2 / 2 - 15, whole.3)));
    press(&[WIN, VK_LEFT]); t.check("Super+Izquierda mueve el foco", || fg() == a);
    press(&[WIN, VK_RIGHT]); t.check("Super+Derecha mueve el foco", || fg() == b);
    press(&[WIN, VK_DOWN]); t.check("Super+Abajo mueve el foco", || fg() == c);
    press(&[WIN, SHIFT, VK_LEFT]); t.check("Super+Shift+Izquierda intercambia", || near(rect(c), (whole.0, whole.1, work.2 / 2 - 15, whole.3)) && rect(a).0 > rect(c).0);
    let w0 = rect(c).2;
    press(&[WIN, 0x100 + 13]); t.check("Super+= mueve el borde 100 px", || (rect(c).2 - w0 - 100).abs() <= 3);
    press(&[WIN, 0x100 + 12]); t.check("Super+- lo devuelve", || (rect(c).2 - w0).abs() <= 3);
    press(&[WIN, 0x4A]); t.check("Super+J cambia la división", || (rect(c).2 - whole.2).abs() <= 2);
    press(&[WIN, 0x4A]); t.check("Super+J la restaura", || (rect(c).2 - w0).abs() <= 3);
    press(&[WIN, SHIFT, VK_BACK]); t.check("Super+Shift+Retroceso quita los gaps", || (rect(c).0, rect(c).1) == (work.0, work.1));
    press(&[WIN, SHIFT, VK_BACK]); t.check("Super+Shift+Retroceso los pone", || (rect(c).2 - w0).abs() <= 3);
    let mut p0: POINT = unsafe { zeroed() };
    unsafe { GetCursorPos(&mut p0); }
    let ra = rect(a);
    drag(MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, mid(rect(c)), (ra.0 + ra.2 * 3 / 4, ra.1 + ra.3 * 3 / 4));
    t.check("Super+arrastrar recoloca la ventana", || near(rect(b), (whole.0, whole.1, whole.2, rect(b).3)) && rect(c).1 > rect(b).1 + rect(b).3 && (rect(c).1 + rect(c).3 - whole.1 - whole.3).abs() <= 2 && (rect(c).0 + rect(c).2 - whole.0 - whole.2).abs() <= 2 && (rect(a).2 - rect(c).2).abs() <= 2);
    let rc = rect(c);
    let from = (rc.0 + 40, rc.1 + rc.3 / 2);
    drag(MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, from, (from.0 - 120, from.1));
    t.check("Super+clic derecho redimensiona", || (rect(c).2 - rc.2 - 120).abs() <= 6);
    let conf = std::fs::read_to_string(dir.join("hyprwin.conf")).unwrap();
    go(mid(rect(c)));
    std::fs::write(dir.join("hyprwin.conf"), conf.replace("follow_mouse = 0", "follow_mouse = 1")).unwrap();
    assert!(cmd(&["dispatch", "reload"]).status().unwrap().success());
    t.check("recargar y foco con el ratón", || { go(mid(rect(a))); go(mid(rect(b))); fg() == b });
    std::fs::write(dir.join("hyprwin.conf"), conf).unwrap();
    assert!(cmd(&["dispatch", "reload"]).status().unwrap().success());
    unsafe { SetCursorPos(p0.x, p0.y); }
    press(&[WIN, VK_DOWN]); t.check("foco abajo tras recargar", || [a, c].contains(&fg()));
    let before = fg();
    press(&[ALT, VK_TAB]); t.check("Alt+Tab recorre las ventanas", || fg() != before && [a, b, c].contains(&fg()));
    press(&[WIN, 0x32]); t.check("Super+2 oculta el workspace 1", || ![a, b, c].iter().any(|w| vis(*w)));
    press(&[WIN, 0x31]); t.check("Super+1 lo recupera", || [a, b, c].iter().all(|w| vis(*w)) && [a, b, c].contains(&fg()));
    let f = fg();
    press(&[WIN, SHIFT, 0x33]); t.check("Super+Shift+3 mueve la ventana y la sigue", || [a, b, c].iter().all(|w| vis(*w) == (*w == f)) && near(rect(f), whole) && fg() == f);
    press(&[WIN, VK_TAB]); t.check("Super+Tab pasa al siguiente workspace en uso", || !vis(f) && [a, b, c].iter().filter(|w| vis(**w)).count() == 2);
    press(&[WIN, 0x33]); t.check("Super+3 vuelve", || vis(f) && fg() == f);
    // Cambios muy seguidos: el foco debe acabar siempre en la ventana del workspace.
    let n: usize = std::env::var("HYPRWIN_STRESS").ok().and_then(|s| s.parse().ok()).unwrap_or(20);
    let mut lost = 0;
    for i in 0..n {
        press(&[WIN, 0x31]);
        let one = until(|| !vis(f) && [a, b, c].contains(&fg()) && fg() != f);
        if !one { lost += 1; println!("      vuelta {i} al 1: {}", state(&[a, b, c], f)) }
        press(&[WIN, 0x33]);
        let three = until(|| vis(f) && fg() == f);
        if !three { lost += 1; println!("      vuelta {i} al 3: {}", state(&[a, b, c], f)) }
    }
    t.check(&format!("{} cambios seguidos sin perder el foco", n * 2), || lost == 0);
    key(WIN, false); mouse(MOUSEEVENTF_WHEEL, -120); key(WIN, true);
    t.check("Super+rueda cambia de workspace", || !vis(f));
    press(&[WIN, 0x33]); t.check("Super+3 vuelve otra vez", || vis(f) && fg() == f);
    press(&[WIN, 0x4F]); t.check("Super+O la deja flotante y fija", || top(f));
    press(&[WIN, 0x32]); std::thread::sleep(Duration::from_millis(300)); t.check("la ventana fija sigue en otro workspace", || vis(f));
    press(&[WIN, 0x33]); t.check("y vuelve contigo", || vis(f) && fg() == f);
    press(&[WIN, 0x4F]); t.check("Super+O la devuelve al tiling", || near(rect(f), whole) && !top(f));
    press(&[WIN, 0x46]); t.check("Super+F pantalla completa", || near(rect(f), full));
    press(&[WIN, 0x46]); t.check("Super+F otra vez la quita", || near(rect(f), whole) && !top(f));
    press(&[WIN, 0x54]); t.check("Super+T la hace flotante, con su barra", || framed(f) && top(f) && rect(f).2 < whole.2 - 100);
    press(&[WIN, 0x54]); t.check("Super+T la devuelve al tiling, sin barra", || !framed(f) && near(rect(f), whole) && !top(f));
    press(&[WIN, 0x43]); t.check("Super+C llega a la app como Ctrl+Insert, sin Win", || LAST_KEY.load(SeqCst) == 0x12D);
    press(&[WIN, 0x56]); t.check("Super+V llega a la app como Shift+Insert, sin Win", || LAST_KEY.load(SeqCst) == 0x22D);
    let mut eaten = 0;
    'out: for _ in 0..40 {
        for (k, want) in [(0x43u16, 0x12Du32), (0x56, 0x22D)] {
            LAST_KEY.store(0, SeqCst);
            press(&[WIN, k]);
            if !until(|| LAST_KEY.load(SeqCst) != 0) || LAST_KEY.load(SeqCst) != want { eaten += 1; println!("      copiar/pegar: llegó {:x}, esperaba {want:x}, {}", LAST_KEY.load(SeqCst), state(&[], 0)); break 'out }
        }
    }
    t.check("80 copiar y pegar encadenados, sin perder ninguno", || eaten == 0);
    t.check("no se abre el menú Inicio al soltar Super", || fg() == f);
    press(&[WIN, ALT, 0x53]); t.check("Super+Alt+S manda al scratchpad", || !vis(f));
    press(&[WIN, 0x53]); t.check("Super+S muestra el scratchpad", || vis(f) && fg() == f);
    press(&[WIN, 0x53]); t.check("Super+S lo oculta", || !vis(f));
    press(&[WIN, 0x31]); t.check("Super+1 con dos ventanas", || [a, b, c].iter().filter(|w| vis(**w)).count() == 2 && fg() != f && [a, b, c].contains(&fg()));
    let g = fg();
    let other = [a, b, c].into_iter().find(|w| *w != f && *w != g).unwrap_or(0);
    press(&[WIN, 0x47]);
    let d = open("D");
    t.check("Super+G: la nueva entra en el grupo", || near(rect(d), rect(g)) && fg() == d && !near(rect(d), rect(other)));
    press(&[WIN, ALT, VK_TAB]); t.check("Super+Alt+Tab cambia dentro del grupo", || fg() == g);
    press(&[WIN, 0x57]); t.check("Super+W cierra la ventana", || unsafe { IsWindow(g as HWND) == 0 });

    let _ = app.0.kill();
    let _ = app.0.wait();
    t.check("si hyprwin muere, el guardián recupera lo oculto", || vis(f));
    app = App(cmd(&[]).spawn().unwrap());
    t.check("vuelve a arrancar y organiza", || !unsafe { FindWindowW(wide("HyprwinMain").as_ptr(), null()) }.is_null() && !near(rect(d), orig) && !near(rect(f), rect(d)));
    let e = open("E");
    t.check("gestiona una ventana nueva", || !near(rect(e), orig));
    // Barra propia
    let find = |c: &str| unsafe { FindWindowW(wide(c).as_ptr(), null()) as isize };
    let tray = find("Shell_TrayWnd");
    let conf = std::fs::read_to_string(dir.join("hyprwin.conf")).unwrap();
    std::fs::write(dir.join("hyprwin.conf"), conf.replace("bar = 0", "bar = 1")).unwrap();
    assert!(cmd(&["dispatch", "reload"]).status().unwrap().success());
    t.check("aparece la barra y se oculta la de Windows", || find("HyprwinBar") != 0 && vis(find("HyprwinBar")) && !vis(tray));
    let h = rect(find("HyprwinBar")).3;
    let tiles = || [d, e, f].into_iter().filter(|w| vis(*w)).collect::<Vec<_>>();
    t.check("las ventanas empiezan justo debajo", || tiles().iter().map(|w| rect(*w).1).min() == Some(full.1 + h + 10));
    // Zonas pulsables que dice tener la barra: (nombre, rectángulo).
    let zones = || -> Vec<(String, R)> {
        let p = dir.join("bar.txt");
        let _ = std::fs::remove_file(&p);
        cmd(&["dispatch", "dumpbar"]).status().unwrap();
        until(|| std::fs::metadata(&p).is_ok_and(|m| m.len() > 0));
        std::fs::read_to_string(&p).unwrap_or_default().lines().filter_map(|l| {
            let v: Vec<&str> = l.split('|').collect();
            Some((v[0].to_string(), (v.get(1)?.parse().ok()?, v.get(2)?.parse().ok()?, v.get(3)?.parse().ok()?, v.get(4)?.parse().ok()?)))
        }).collect()
    };
    let zone = |n: &str| zones().into_iter().find(|z| z.0 == n).map(|z| z.1);
    let hit = |n: &str, right: bool| match zone(n) {
        Some(r) => {
            go((full.0 + r.0 + r.2 / 2, full.1 + r.1 + r.3 / 2));
            let (a, b) = if right { (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP) } else { (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP) };
            mouse(a, 0); mouse(b, 0);
        }
        None => println!("      no hay zona {n}"),
    };
    let mut p0: POINT = unsafe { zeroed() };
    unsafe { GetCursorPos(&mut p0); }
    let click = |n: i32| hit(&format!("Ws({})", n - 1), false);
    click(4); t.check("clic en el 4 cambia de workspace", || tiles().is_empty());
    click(1); t.check("clic en el 1 vuelve", || !tiles().is_empty());
    let on_bar = |w: isize| format!("App({w})");
    t.check("la barra muestra las apps abiertas", || zone(&on_bar(d)).is_some() && zone(&on_bar(e)).is_some());
    click(5);
    t.check("el workspace 5 está vacío", || tiles().is_empty());
    hit(&on_bar(e), false);
    t.check("clic en una app lleva a su workspace", || vis(e) && fg() == e);
    press(&[WIN, 0x48]);
    t.check("una minimizada sigue en la barra", || unsafe { IsIconic(e as HWND) != 0 } && zone(&on_bar(e)).is_some() && fg() != e);
    std::thread::sleep(Duration::from_millis(400)); // animación de minimizar
    hit(&on_bar(e), false);
    t.check("clic en ella la restaura en el tiling", || unsafe { IsIconic(e as HWND) == 0 } && !framed(e) && fg() == e && rect(e).1 >= full.1 + h);

    let added = tray_icon(0, d);
    t.check("la bandeja recibe iconos reales", || added && (zone(&format!("Tray({d}, 42)")).is_some() || zone("More").is_some()));
    if zone(&format!("Tray({d}, 42)")).is_some() {
        hit(&format!("Tray({d}, 42)"), false);
        t.check("clic izquierdo llega a la app", || TRAY_LEFT.load(SeqCst) == 42);
        hit(&format!("Tray({d}, 42)"), true);
        t.check("clic derecho llega a la app", || TRAY.load(SeqCst) == WM_RBUTTONUP);
    } else { 
        // No cabe: está en el desplegable. La letra lo elige por su nombre.
        hit("More", false);
        t.check("se abre el desplegable de la bandeja", || menu() != 0 && in_menu());
        press(&[0x5A]); // única con Z: se elige sola
        t.check("el clic llega a la app desde el desplegable", || TRAY_LEFT.load(SeqCst) == 42);
    }

    let wav: &'static [u8] = tone().leak();
    unsafe {
        let before = zone("Audio");
        sound(Some(wav));
        t.check("suena algo: aparece la isla de audio", || zone("Audio").is_some() && zone("Suena:e2e").is_some());
        if before.is_some() { println!("      (ya sonaba otra cosa en el equipo)") }
        // Botones de la isla: silenciar y pausar.
        let audio = || zones().into_iter().find(|z| z.0.starts_with("Audio:")).map(|z| z.0).unwrap_or_default();
        let mute0 = audio().ends_with(":mudo");
        hit("Mute", false);
        t.check("el altavoz de la isla silencia", || audio().ends_with(":mudo") != mute0);
        std::thread::sleep(Duration::from_secs(4));
        t.check("y la isla sigue ahí", || zone("Mute").is_some());
        hit("Mute", false);
        t.check("otro clic devuelve el sonido", || audio().ends_with(":mudo") == mute0);
        match player(d, wav) {
            Ok(c) => {
                t.check("con un reproductor sale el botón de pausa", || zone("Play").is_some() && audio().contains(":Playing:"));
                hit("Play", false);
                t.check("clic: se pausa", || c.PlaybackStatus().is_ok_and(|s| s.0 == 4) && audio().contains(":Paused:"));
                std::thread::sleep(Duration::from_secs(5));
                t.check("en pausa la isla no desaparece", || zone("Play").is_some() && zone("Audio").is_some());
                hit("Play", false);
                t.check("clic: se reanuda", || c.PlaybackStatus().is_ok_and(|s| s.0 == 3) && audio().contains(":Playing:") && zone("Suena:e2e").is_some());
            }
            Err(e) => t.check(&format!("reproductor de prueba: {e}"), || false),
        }
        if let Ok(out) = std::env::var("HYPRWIN_SHOT") {
            std::thread::sleep(Duration::from_millis(700));
            std::fs::write(out, shot((full.0, full.1, full.2, 60))).unwrap();
        }
        hit("Audio", false);
        t.check("varias fuentes: sale la lista", || menu() != 0 && in_menu());
        press(&[0x45]); press(&[VK_RETURN]); // "e2e: ..."
        t.check("elegir una lleva a su ventana", || menu() == 0 && [a, b, c, d, e, f].contains(&fg()));
        let (mut bad, n) = (0, 25);
        for i in 0..n {
            hit("Audio", false);
            let open = until(|| menu() != 0 && in_menu());
            // Clic de ratón en una entrada nuestra, alternando entre ellas.
            until(|| SendMessageW(menu() as HWND, 0x1E1, 0, 0) != 0);
            let hm = SendMessageW(menu() as HWND, 0x1E1, 0, 0) as HMENU;
            // Los textos los anota hyprwin: leerlos desde otro proceso no es fiable.
            let log = std::fs::read_to_string(dir.join("hyprwin.log")).unwrap_or_default();
            let ours: Vec<usize> = log.lines().rev().find_map(|l| l.strip_prefix("abre: ")).unwrap_or("").split('\t').enumerate().filter(|x| x.1.starts_with("e2e")).map(|x| x.0).collect();
            let mut why = format!("hm={hm:?} opciones={} nuestras={ours:?}", GetMenuItemCount(hm));
            if let Some(k) = ours.get(i % ours.len().max(1)).filter(|_| !hm.is_null()) {
                let mut r: RECT = zeroed();
                GetMenuItemRect(null_mut(), hm, *k as u32, &mut r);
                go(((r.left + r.right) / 2, (r.top + r.bottom) / 2));
                let mut p: POINT = zeroed();
                GetCursorPos(&mut p);
                let mut cb = [0u16; 64];
                let under = WindowFromPoint(p);
                GetClassNameW(under, cb.as_mut_ptr(), 64);
                why += &format!(" rect={:?} cursor={:?} debajo={} (menu={})", (r.left, r.top, r.right, r.bottom), (p.x, p.y), String::from_utf16_lossy(&cb).trim_end_matches('\0'), under as isize == menu());
                mouse(MOUSEEVENTF_LEFTDOWN, 0); mouse(MOUSEEVENTF_LEFTUP, 0);
            }
            if !until(|| !in_menu() && [a, b, c, d, e, f].contains(&fg())) { bad += 1; println!("      lista, vuelta {i}: abierta={open} sigue={} {} {why}", menu() != 0, state(&[a, b, c, d, e, f], f)); break }
        }
        t.check(&format!("{n} elecciones seguidas en la lista"), || bad == 0);
        let was = fg();
        hit("Audio", false);
        let open = until(|| menu() != 0 && in_menu());
        press(&[VK_ESCAPE]);
        t.check("cancelar la lista devuelve el foco", || open && !in_menu() && fg() == was);
        hit("Audio", false);
        let open = until(|| menu() != 0 && in_menu());
        press(&[WIN, 0x36]);
        t.check("un atajo cierra el menú y se ejecuta", || open && menu() == 0 && tiles().is_empty());
        press(&[WIN, 0x31]);
        t.check("y se puede volver", || !tiles().is_empty() && [a, b, c, d, e, f].contains(&fg()));
        sound(None);
        t.check("en silencio la isla se encoge", || zone("Suena:e2e").is_none() && (zone("Audio").is_none() || before.is_some()));
    }
    tray_icon(2, d);
    t.check("el icono de bandeja desaparece", || zone(&format!("Tray({d}, 42)")).is_none());
    unsafe { SetCursorPos(p0.x, p0.y); }
    // Estilos de ventanas, en el workspace 7 con tres nuevas.
    press(&[WIN, 0x37]);
    t.check("el workspace 7 está vacío", || tiles().is_empty());
    let g3 = ["G", "H", "I"].map(|n| { let w = open(n); until(|| fg() == w && zone(&on_bar(w)).is_some()); w });
    let usable = (full.0 + 10, full.1 + h + 10, full.2 - 20, full.3 - h - 20);
    let wide_one = |w: isize| (rect(w).2 - usable.2).abs() <= 2;
    let spiral = || wide_one(g3[0]) as u8 + wide_one(g3[1]) as u8 + wide_one(g3[2]) as u8 == 0 && g3.iter().filter(|w| near((0, 0, 0, rect(**w).3), (0, 0, 0, usable.3))).count() == 1;
    t.check("empieza en tiling", spiral);
    let style = [WIN, SHIFT, 0x4A];
    press(&style);
    let gridded = || near((rect(g3[0]).2, rect(g3[0]).3, rect(g3[0]).1, 0), (rect(g3[1]).2, rect(g3[1]).3, rect(g3[1]).1, 0)) && wide_one(g3[2]) && (rect(g3[2]).3 - rect(g3[0]).3).abs() <= 2 && rect(g3[2]).1 > rect(g3[0]).1;
    t.check("Super+Shift+J pasa a rejilla", gridded);
    press(&[WIN, VK_UP]); t.check("el foco se mueve en la rejilla", || fg() == g3[0] || fg() == g3[1]);
    press(&[WIN, VK_DOWN]); t.check("y vuelve abajo", || fg() == g3[2]);
    press(&style);
    let loose = || g3.iter().all(|w| { let r = rect(*w); !top(*w) && r.2 < usable.2 * 9 / 10 && r.3 < usable.3 * 9 / 10 && r.1 >= full.1 + h && r.0 >= full.0 && r.0 + r.2 <= full.0 + full.2 && r.1 + r.3 <= full.1 + full.3 });
    t.check("otra vez: ventanas sueltas, con barra", || g3.iter().all(|w| framed(*w)) && loose() && rect(g3[0]) != rect(g3[1]) && rect(g3[1]) != rect(g3[2]));
    t.check("la activa queda al frente", || fg() == g3[2] && unsafe { let m = mid(rect(g3[2])); GetAncestor(WindowFromPoint(POINT { x: m.0, y: m.1 }), GA_ROOT) as isize == g3[2] });
    let put = (full.0 + 200, full.1 + 150, 500, 300);
    unsafe { SetWindowPos(g3[0] as HWND, null_mut(), put.0, put.1, put.2, put.3, SWP_NOZORDER | SWP_NOACTIVATE); }
    let moved = rect(g3[0]);
    let j = open("J");
    t.check("una ventana nueva también queda suelta", || fg() == j && rect(j).2 < usable.2 * 9 / 10 && zone(&on_bar(j)).is_some());
    t.check("y no mueve las demás", || near(rect(g3[0]), moved));
    press(&[WIN, SHIFT, 0x38]); t.check("al llevarla a otro workspace vuelve al tiling", || near(rect(j), usable) && fg() == j);
    press(&[WIN, SHIFT, 0x37]); t.check("y al volver queda suelta", || fg() == j && rect(j).2 < usable.2 * 9 / 10 && vis(g3[0]));
    press(&[WIN, 0x57]); t.check("se cierra", || unsafe { IsWindow(j as HWND) == 0 });
    if let Ok(out) = std::env::var("HYPRWIN_SHOT") {
        std::thread::sleep(Duration::from_millis(500));
        std::fs::write(out.replace(".bmp", "-float.bmp"), shot((full.0, full.1, full.2, 60))).unwrap();
    }
    unsafe { ShowWindowAsync(g3[0] as HWND, SW_MAXIMIZE); }
    t.check("maximizada: pegada a la barra, sin hueco", || near(rect(g3[0]), (full.0, full.1 + h, full.2, full.3 - h)));
    unsafe { ShowWindowAsync(g3[0] as HWND, SW_RESTORE); }
    t.check("y se restaura donde estaba", || near(rect(g3[0]), moved));
    let icon = || zones().into_iter().find(|z| z.0.starts_with("Style(")).map(|z| z.0);
    t.check("la barra tiene el icono de estilo", || icon().is_some());
    hit(&icon().unwrap_or_default(), false); t.check("clic en él vuelve al tiling", spiral);
    hit(&icon().unwrap_or_default(), false); t.check("clic: rejilla", || wide_one(g3[0]) || wide_one(g3[1]) || wide_one(g3[2]));
    hit(&icon().unwrap_or_default(), false); t.check("clic: ventanas, donde se dejaron", || loose() && near(rect(g3[0]), moved));
    press(&[WIN, 0x31]); t.check("el workspace 1 conserva su tiling", || tiles().iter().map(|w| rect(*w).1).min() == Some(full.1 + h + 10) && !tiles().is_empty());
    press(&[WIN, 0x37]); t.check("el 7 conserva sus ventanas sueltas", || loose() && near(rect(g3[0]), moved));
    hit(&icon().unwrap_or_default(), false);
    press(&[WIN, 0x31]); t.check("vuelta al 1", || !tiles().is_empty() && tiles().contains(&fg()));

    // Panel de aplicaciones. Estado: "abierto:búsqueda:resultados:elegida" o "cerrado".
    let panel = || zones().into_iter().find_map(|z| z.0.strip_prefix("Lanzador:").map(|s| (s.to_string(), z.1))).unwrap_or_default();
    let field = |n: usize| panel().0.split(':').nth(n).unwrap_or("").to_string();
    let home = fg();
    let shut = || field(0) == "cerrado" && !vis(find("HyprwinLauncher"));
    let opened = || find("HyprwinLauncher") != 0 && vis(find("HyprwinLauncher")) && fg() == find("HyprwinLauncher") && field(0) == "abierto";
    t.check("el panel empieza cerrado", || field(0) == "cerrado");
    press(&[WIN]); t.check("la tecla Windows abre el panel, con el teclado", opened);
    t.check("con las aplicaciones cargadas", || field(2).parse::<usize>().is_ok_and(|n| n > 20));
    t.check("queda centrado", || { let r = panel().1; ((r.0 + r.2 / 2) - (full.0 + full.2 / 2)).abs() <= 2 && ((r.1 + r.3 / 2) - (full.1 + full.3 / 2)).abs() <= 2 });
    if let Ok(out) = std::env::var("HYPRWIN_SHOT") {
        std::thread::sleep(Duration::from_millis(1500));
        std::fs::write(out.replace(".bmp", "-panel.bmp"), shot(full)).unwrap();
    }
    press(&[WIN]); t.check("otra vez lo cierra y devuelve el foco", || shut() && fg() == home);
    press(&[WIN, 0x32]); t.check("Super+2 cambia de workspace sin abrirlo", || !tiles().contains(&home) && shut());
    press(&[WIN, 0x31]); t.check("y Super+1 vuelve igual", || fg() == home && shut());
    go(mid(rect(home)));
    key(WIN, false); mouse(MOUSEEVENTF_LEFTDOWN, 0); mouse(MOUSEEVENTF_LEFTUP, 0); key(WIN, true);
    std::thread::sleep(Duration::from_millis(300));
    t.check("Super con un clic tampoco lo abre", || fg() == home && shut());
    let mut quick = 0;
    for _ in 0..10 { press(&[WIN]); if !until(opened) { break } press(&[WIN]); if !until(|| shut() && fg() == home) { break } quick += 1 }
    t.check("diez veces seguidas, siempre con el foco", || quick == 10);
    press(&[WIN, VK_SPACE]); t.check("Super+Espacio también lo abre", opened);
    for c in "CARACT".bytes() { press(&[c as u16]) }
    t.check("escribir filtra", || field(1).to_lowercase() == "caract" && field(3).to_lowercase().contains("caracteres"));
    press(&[VK_BACK]); t.check("Retroceso borra una letra", || field(1).to_lowercase() == "carac");
    press(&[VK_ESCAPE]); t.check("Esc borra lo escrito", || field(1).is_empty() && opened());
    let first = field(3);
    press(&[VK_RIGHT]); t.check("la flecha pasa a la siguiente", || field(3) != first);
    press(&[VK_HOME]); t.check("Inicio vuelve a la primera", || field(3) == first);
    press(&[VK_ESCAPE]); t.check("Esc lo cierra", || shut() && fg() == home);
    hit("Start", false); t.check("el círculo de la barra lo abre", opened);
    hit("Start", false); t.check("y lo cierra", shut);
    press(&[WIN]); t.check("abierto otra vez", opened);
    go((full.0 + 8, full.1 + full.3 / 2)); mouse(MOUSEEVENTF_LEFTDOWN, 0); mouse(MOUSEEVENTF_LEFTUP, 0);
    t.check("un clic fuera lo cierra", shut);
    let map = || unsafe { FindWindowW(null(), wide("Mapa de caracteres").as_ptr()) as isize };
    if map() == 0 {
        press(&[WIN]); t.check("abierto para lanzar una app", opened);
        for c in "CARACT".bytes() { press(&[c as u16]) }
        t.check("la encuentra", || field(3) == "Mapa de caracteres");
        press(&[VK_RETURN]); t.check("Intro la abre y cierra el panel", || map() != 0 && vis(map()) && shut());
        unsafe { PostMessageW(map() as HWND, WM_CLOSE, 0, 0); }
        t.check("la app se cierra", || map() == 0);
        press(&[WIN]); t.check("y queda la primera en Frecuentes", || opened() && field(3) == "Mapa de caracteres");
        press(&[WIN]); t.check("cerrado al terminar", shut);
    } else { println!("      hay un Mapa de caracteres abierto: no pruebo a lanzarlo") }
    press(&[WIN, 0x31]);
    hit(&on_bar(home), false); t.check("el foco vuelve a la ventana", || fg() == home);

    press(&[WIN, 0x46]); t.check("pantalla completa tapa la barra", || !vis(find("HyprwinBar")));
    press(&[WIN, 0x46]); t.check("y al salir vuelve", || vis(find("HyprwinBar")));
    press(&[WIN, SHIFT, VK_SPACE]); t.check("Super+Shift+Espacio pasa a la de Windows", || find("HyprwinBar") == 0 && vis(tray) && work_now() == work);
    press(&[WIN, SHIFT, VK_SPACE]); t.check("y otra vez a la nuestra", || find("HyprwinBar") != 0 && !vis(tray) && work_now().1 == full.1 + h);
    cmd(&["dispatch", "exit"]).status().unwrap();
    t.check("al salir vuelve la barra de Windows", || vis(tray) && work_now() == work);
    t.check("al salir devuelve el tamaño original y las barras", || [d, e, f].iter().all(|w| framed(*w)) && near(rect(e), orig));
    let _ = app.0.wait();
    app = App(cmd(&[]).spawn().unwrap());
    t.check("arranca otra vez", || !framed(e) && find("HyprwinBar") != 0 && !vis(tray) && work_now().1 == full.1 + h);
    let _ = app.0.kill();
    let _ = app.0.wait();
    t.check("si muere de golpe, vuelven la barra de Windows, su espacio y los títulos", || [d, e, f].iter().all(|w| framed(*w)) && vis(tray) && work_now() == work);
    println!("{} correctas, {} fallos", t.ok, t.bad);
    if let Ok(l) = std::fs::read_to_string(dir.join("hyprwin.log")) { println!("--- log\n{l}") }
    let _ = std::fs::remove_dir_all(&dir);
    std::process::exit((t.bad > 0) as i32);
}
