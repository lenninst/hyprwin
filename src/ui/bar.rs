//! Barra superior: workspaces con sus apps, isla de audio y reloj, bandeja y estado. Una por monitor.
use crate::{app::{push, Ev}, domain::{tree::{Rect, Style, Win}, workspace}, platform::{input, systray::{self, Click}, win::wide}, services::audio::{self, Media}, ui::glass};
use std::{collections::HashMap, mem::{size_of, zeroed}, ptr::{null, null_mut}, result::Result::Ok, sync::{atomic::{AtomicI32, Ordering::Relaxed}, LazyLock, Mutex, Once}};
use windows_sys::Win32::{Foundation::*, Graphics::{Gdi::*, GdiPlus::*}, System::{LibraryLoader::GetModuleHandleW, Power::*, SystemInformation::GetLocalTime},
    UI::{HiDpi::GetDpiForWindow, WindowsAndMessaging::*}};

// Colores RRGGBB: Tokyo Night de Omarchy y el degradado de Hyprland.
const BG: u32 = 0x16161E;
/// Isla: cristal más oscuro con borde de luz (AARRGGBB).
const PILL: u32 = 0x7010101C;
const EDGE: u32 = 0x48FFFFFF;
const FG: u32 = 0xE4E8FB;
const DIM: u32 = 0x8C94B8;
const CYAN: u32 = 0x33CCFF;
const GREEN: u32 = 0x00FF99;
const RED: u32 = 0xF7768E;
/// Lavanda del logo (botón de inicio).
const LOGO: u32 = 0xB4BEFE;
const HEIGHT: i32 = 26;

pub static FONT: AtomicI32 = AtomicI32::new(12);
pub static WEIGHT: AtomicI32 = AtomicI32::new(400);
pub static FACE: Mutex<String> = Mutex::new(String::new());
pub static ICON: AtomicI32 = AtomicI32::new(14);
pub static TRAY: AtomicI32 = AtomicI32::new(11);

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Hit { Start, Ws(usize), Style(usize), App(Win), Play, Mute, Audio, Clock, Net, Volume, Battery, Tray(Win, u32), More }

#[derive(Clone, PartialEq, Default)]
pub struct Data { pub styles: Vec<Style>, pub apps: Vec<Vec<(Win, isize)>>, pub minimized: Vec<(Win, isize)>, pub focused: Win, pub clock: String, pub battery: Option<(u8, bool)> }
static DATA: LazyLock<Mutex<Data>> = LazyLock::new(Default::default);
/// Zonas pulsables de cada barra, tal y como se pintaron.
static HITS: LazyLock<Mutex<HashMap<isize, Vec<(Rect, Hit)>>>> = LazyLock::new(Default::default);
/// Dónde está el espectro de cada barra y la isla que lo contiene.
static SPECTRUM: LazyLock<Mutex<HashMap<isize, (Rect, Rect)>>> = LazyLock::new(Default::default);

pub struct Bar { hwnd: isize, pub h: i32, active: usize }
impl Drop for Bar {
    fn drop(&mut self) {
        if let Ok(mut h) = HITS.lock() { h.remove(&self.hwnd); }
        if let Ok(mut h) = SPECTRUM.lock() { h.remove(&self.hwnd); }
        unsafe { DestroyWindow(self.hwnd as HWND); }
    }
}

fn scale(w: HWND, n: i32) -> i32 { n * unsafe { GetDpiForWindow(w) }.max(96) as i32 / 96 }
/// Pasa un píxel ARGB a escala de grises y baja su opacidad.
fn monochrome(p: u32) -> u32 {
    let (r, g, b) = ((p >> 16) & 0xFF, (p >> 8) & 0xFF, p & 0xFF);
    let l = (r * 299 + g * 587 + b * 114) / 1000;
    let a = (p >> 24) * 3 / 4;
    a << 24 | l << 16 | l << 8 | l
}
fn to_rect(r: Rect) -> RECT { RECT { left: r.x, top: r.y, right: r.x + r.w, bottom: r.y + r.h } }

/// Arranca GDI+ la primera vez.
pub fn gdip() {
    static START: Once = Once::new();
    START.call_once(|| unsafe {
        let mut token = 0;
        let mut i: GdiplusStartupInput = zeroed();
        i.GdiplusVersion = 1;
        GdiplusStartup(&mut token, &i, null_mut());
    });
}
pub fn windows() -> Vec<isize> { HITS.lock().map(|h| h.keys().copied().collect()).unwrap_or_default() }
/// Repinta todas las barras. Se puede llamar desde cualquier hilo.
pub fn invalidate() {
    for w in windows() { unsafe { InvalidateRect(w as HWND, null(), 0); } }
}
pub fn invalidate_spectrum() {
    let v: Vec<(isize, Rect)> = SPECTRUM.lock().map(|h| h.iter().map(|x| (*x.0, x.1.0)).collect()).unwrap_or_default();
    for (w, r) in v { unsafe { InvalidateRect(w as HWND, &to_rect(r), 0); } }
}
/// Texto con las zonas pulsables, para las pruebas.
pub fn dump() -> String {
    let zones: String = HITS.lock().map(|h| h.values().flatten().map(|(r, k)| format!("{k:?}|{}|{}|{}|{}\n", r.x, r.y, r.w, r.h)).collect()).unwrap_or_default();
    let a = audio::status();
    let zones = zones + &crate::ui::launcher::dump();
    let zones = format!("{zones}Audio:{:?}:{}|0|0|0|0\n", a.media, if a.muted { "mudo" } else { "suena" });
    a.sources.iter().fold(zones, |z, s| z + &format!("Suena:{}|0|0|0|0\n", s.name))
}

pub fn set(mut d: Data) {
    unsafe {
        let mut t: SYSTEMTIME = zeroed();
        GetLocalTime(&mut t);
        let day = ["dom", "lun", "mar", "mié", "jue", "vie", "sáb"][t.wDayOfWeek as usize % 7];
        d.clock = format!("{day} {}  {:02}:{:02}", t.wDay, t.wHour, t.wMinute);
        let mut p: SYSTEM_POWER_STATUS = zeroed();
        GetSystemPowerStatus(&mut p);
        d.battery = (p.BatteryLifePercent <= 100).then_some((p.BatteryLifePercent, p.ACLineStatus == 1));
    }
    let Ok(mut s) = DATA.lock() else { return };
    if *s != d { *s = d; drop(s); invalidate() }
}

impl Bar {
    pub fn new(mon: Rect) -> Bar {
        static REG: Once = Once::new();
        unsafe {
            let (inst, class) = (GetModuleHandleW(null()), wide("HyprwinBar"));
            REG.call_once(|| {
                gdip();
                let mut wc: WNDCLASSW = zeroed();
                wc.style = CS_DBLCLKS;
                wc.lpfnWndProc = Some(proc);
                wc.hInstance = inst;
                wc.lpszClassName = class.as_ptr();
                wc.hCursor = LoadCursorW(null_mut(), IDC_ARROW);
                RegisterClassW(&wc);
            });
            let w = CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST, class.as_ptr(), class.as_ptr(), WS_POPUP,
                mon.x, mon.y, mon.w, HEIGHT, null_mut(), null_mut(), inst, null());
            if let Ok(mut h) = HITS.lock() { h.insert(w as isize, vec![]); }
            let mut b = Bar { hwnd: w as isize, h: HEIGHT, active: 0 };
            b.place(mon);
            b
        }
    }
    pub fn place(&mut self, mon: Rect) {
        let w = self.hwnd as HWND;
        unsafe {
            SetWindowPos(w, HWND_TOPMOST, mon.x, mon.y, mon.w, self.h, SWP_NOACTIVATE);
            self.h = scale(w, HEIGHT);
            SetWindowPos(w, HWND_TOPMOST, mon.x, mon.y, mon.w, self.h, SWP_NOACTIVATE);
        }
    }
    pub fn update(&mut self, active: usize, visible: bool) {
        let w = self.hwnd as HWND;
        unsafe {
            if (IsWindowVisible(w) != 0) != visible { ShowWindow(w, if visible { SW_SHOWNOACTIVATE } else { SW_HIDE }); }
            if self.active != active {
                self.active = active;
                SetWindowLongPtrW(w, GWLP_USERDATA, active as isize);
                InvalidateRect(w, null(), 0);
            }
        }
    }
}

struct Painter { w: HWND, dc: HDC, g: *mut GpGraphics, text: HFONT, glyph: HFONT, hits: Vec<(Rect, Hit)> }
impl Painter {
    fn s(&self, n: i32) -> i32 { scale(self.w, n) }
    unsafe fn font(w: HWND, face: &str, px: i32, weight: i32) -> HFONT {
        let mut lf: LOGFONTW = zeroed();
        lf.lfHeight = -scale(w, px);
        lf.lfWeight = weight;
        lf.lfQuality = CLEARTYPE_QUALITY as _;
        for (d, c) in lf.lfFaceName[..31].iter_mut().zip(face.encode_utf16()) { *d = c }
        CreateFontIndirectW(&lf)
    }
    unsafe fn fill(&self, r: Rect, c: u32) {
        let b = CreateSolidBrush((c & 0xFF) << 16 | c & 0xFF00 | c >> 16);
        FillRect(self.dc, &to_rect(r), b);
        DeleteObject(b);
    }
    /// Burbuja de cristal: relleno translúcido y borde de luz, más intenso arriba.
    unsafe fn pill(&self, r: Rect, radius: i32) {
        let (x, y, w, h) = (r.x as f32, r.y as f32, r.w as f32 - 1.0, r.h as f32 - 1.0);
        let d = (radius as f32 * 2.0).min(w).min(h);
        let mut path: *mut GpPath = null_mut();
        GdipCreatePath(FillModeAlternate, &mut path);
        for (px, py, start) in [(x, y, 180.0), (x + w - d, y, 270.0), (x + w - d, y + h - d, 0.0), (x, y + h - d, 90.0)] { GdipAddPathArc(path, px, py, d, d, start, 90.0); }
        GdipClosePathFigure(path);
        let area = RectF { X: x - 1.0, Y: y - 1.0, Width: w + 2.0, Height: h + 2.0 };
        let (mut body, mut light): (*mut GpSolidFill, *mut GpLineGradient) = (null_mut(), null_mut());
        GdipCreateSolidFill(PILL, &mut body);
        GdipFillPath(self.g, body as *mut GpBrush, path);
        GdipCreateLineBrushFromRect(&area, EDGE, EDGE & 0xFF_FFFF | 0x1400_0000, LinearGradientModeVertical, WrapModeTileFlipXY, &mut light);
        let mut pen: *mut GpPen = null_mut();
        GdipCreatePen2(light as *mut GpBrush, 1.0, UnitPixel, &mut pen);
        GdipDrawPath(self.g, pen, path);
        GdipDeletePen(pen);
        GdipDeleteBrush(light as *mut GpBrush);
        GdipDeleteBrush(body as *mut GpBrush);
        GdipDeletePath(path);
        GdipFlush(self.g, FlushIntentionSync);
    }
    unsafe fn back(&self, r: Rect) {
        let Some(px) = glass::get(self.w as isize, r.w, r.h) else { return self.fill(r, BG) };
        let mut bi: BITMAPINFO = zeroed();
        bi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
        bi.bmiHeader.biWidth = r.w;
        bi.bmiHeader.biHeight = -r.h;
        bi.bmiHeader.biPlanes = 1;
        bi.bmiHeader.biBitCount = 32;
        SetDIBitsToDevice(self.dc, 0, 0, r.w as u32, r.h as u32, 0, 0, 0, r.h as u32, px.as_ptr() as *const _, &bi, DIB_RGB_COLORS);
    }
    /// Logo: cuadrado lavanda con las esquinas redondeadas.
    unsafe fn logo(&self, r: Rect) {
        let (x, y, w, h) = (r.x as f32, r.y as f32, r.w as f32, r.h as f32);
        let d = (w.min(h) * 0.55).max(2.0);
        let mut path: *mut GpPath = null_mut();
        GdipCreatePath(FillModeAlternate, &mut path);
        for (px, py, start) in [(x, y, 180.0), (x + w - d, y, 270.0), (x + w - d, y + h - d, 0.0), (x, y + h - d, 90.0)] { GdipAddPathArc(path, px, py, d, d, start, 90.0); }
        GdipClosePathFigure(path);
        let mut body: *mut GpSolidFill = null_mut();
        GdipCreateSolidFill(0xFF00_0000 | LOGO, &mut body);
        GdipFillPath(self.g, body as *mut GpBrush, path);
        GdipDeleteBrush(body as *mut GpBrush);
        GdipDeletePath(path);
        GdipFlush(self.g, FlushIntentionSync);
    }
    unsafe fn write(&self, s: &str, r: Rect, c: u32, f: HFONT) {
        let old = SelectObject(self.dc, f);
        SetTextColor(self.dc, (c & 0xFF) << 16 | c & 0xFF00 | c >> 16);
        DrawTextW(self.dc, wide(s).as_ptr(), -1, &mut to_rect(r), DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);
        SelectObject(self.dc, old);
    }
    unsafe fn width(&self, s: &str) -> i32 {
        let old = SelectObject(self.dc, self.text);
        let mut r: RECT = zeroed();
        DrawTextW(self.dc, wide(s).as_ptr(), -1, &mut r, DT_CALCRECT | DT_SINGLELINE | DT_NOPREFIX);
        SelectObject(self.dc, old);
        r.right
    }
    unsafe fn icon(&self, h: isize, cell: Rect) { self.icon_at(h, cell, ICON.load(Relaxed), false) }
    /// `gray`: en gris y algo apagado, para las ventanas minimizadas.
    unsafe fn icon_at(&self, h: isize, cell: Rect, size: i32, gray: bool) {
        if h == 0 { return self.write("\u{E737}", cell, if gray { DIM } else { FG }, self.glyph) }
        let n = self.s(size);
        let (x, y) = (cell.x + (cell.w - n) / 2, cell.y + (cell.h - n) / 2);
        if !self.smooth(h as HICON, x, y, n, gray) && !gray { DrawIconEx(self.dc, x, y, h as HICON, n, n, 0, null_mut(), DI_NORMAL); }
    }
    /// Reduce el icono con buena calidad (DrawIconEx lo deja dentado). Falso si no tiene transparencia de 32 bits.
    unsafe fn smooth(&self, h: HICON, x: i32, y: i32, n: i32, gray: bool) -> bool {
        let mut ii: ICONINFO = zeroed();
        if GetIconInfo(h, &mut ii) == 0 { return false }
        let mut b: BITMAP = zeroed();
        let mut done = false;
        if !ii.hbmColor.is_null() && GetObjectW(ii.hbmColor, size_of::<BITMAP>() as i32, &mut b as *mut _ as *mut _) != 0 && b.bmWidth > 0 && b.bmHeight > 0 {
            let mut bi: BITMAPINFO = zeroed();
            bi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
            bi.bmiHeader.biWidth = b.bmWidth;
            bi.bmiHeader.biHeight = -b.bmHeight;
            bi.bmiHeader.biPlanes = 1;
            bi.bmiHeader.biBitCount = 32;
            let mut px = vec![0u32; (b.bmWidth * b.bmHeight) as usize];
            GetDIBits(self.dc, ii.hbmColor, 0, b.bmHeight as u32, px.as_mut_ptr() as *mut _, &mut bi, DIB_RGB_COLORS);
            // Iconos antiguos sin canal alfa: la transparencia está en la máscara. Solo hace falta para el gris,
            // porque en color los pinta bien DrawIconEx.
            if gray && !px.iter().any(|p| p >> 24 != 0) && !ii.hbmMask.is_null() {
                let mut mask = vec![0u32; px.len()];
                if GetDIBits(self.dc, ii.hbmMask, 0, b.bmHeight as u32, mask.as_mut_ptr() as *mut _, &mut bi, DIB_RGB_COLORS) != 0 {
                    for (p, m) in px.iter_mut().zip(&mask) { if m & 0xFF_FFFF == 0 { *p |= 0xFF00_0000 } }
                }
            }
            if gray { for p in px.iter_mut() { *p = monochrome(*p) } }
            if px.iter().any(|p| p >> 24 != 0) {
                const ARGB: i32 = 0x26200A;
                let mut img: *mut GpBitmap = null_mut();
                if GdipCreateBitmapFromScan0(b.bmWidth, b.bmHeight, b.bmWidth * 4, ARGB, px.as_ptr() as *const u8, &mut img) == 0 {
                    GdipSetInterpolationMode(self.g, InterpolationModeHighQualityBicubic);
                    GdipSetPixelOffsetMode(self.g, PixelOffsetModeHighQuality);
                    done = GdipDrawImageRectI(self.g, img as *mut GpImage, x, y, n, n) == 0;
                    GdipSetPixelOffsetMode(self.g, PixelOffsetModeDefault);
                    GdipFlush(self.g, FlushIntentionSync);
                    GdipDisposeImage(img as *mut GpImage);
                }
            }
        }
        DeleteObject(ii.hbmColor);
        DeleteObject(ii.hbmMask);
        done
    }
    /// Dibujo del estilo de ventanas: tiling, rejilla o ventanas sueltas.
    unsafe fn style(&self, st: Style, cell: Rect) {
        let (n, g) = (self.s(5), self.s(1).max(1));
        let t = n * 2 + g;
        let (x, y) = (cell.x + (cell.w - t) / 2, cell.y + (cell.h - t) / 2);
        let put = |dx: i32, dy: i32, w: i32, h: i32, c: u32| self.fill(Rect { x: x + dx, y: y + dy, w, h }, c);
        match st {
            Style::Dwindle => { put(0, 0, n, t, CYAN); put(n + g, 0, n, n, CYAN); put(n + g, n + g, n, n, CYAN) }
            Style::Grid => for (a, b) in [(0, 0), (1, 0), (0, 1), (1, 1)] { put(a * (n + g), b * (n + g), n, n, CYAN) },
            Style::Float => {
                let m = t - self.s(3);
                put(t - m, 0, m, m, DIM);
                put(0, t - m, m, m, BG);
                put(0, t - m, m - g, m, CYAN);
            }
        }
    }
    unsafe fn spectrum(&self, r: Rect) {
        let (bw, step, v) = (self.s(2).max(1), self.s(4), audio::levels());
        for (i, l) in v.iter().enumerate() {
            let h = ((r.h as f32 * l) as i32).max(self.s(2));
            let t = i as u32 * 255 / (v.len() as u32 - 1);
            let mix = |sh: u32| ((CYAN >> sh & 255) * (255 - t) + (GREEN >> sh & 255) * t) / 255 << sh;
            self.fill(Rect { x: r.x + i as i32 * step, y: r.y + (r.h - h) / 2, w: bw, h }, mix(16) | mix(8) | mix(0));
        }
    }

    /// Raya centrada en el borde inferior.
    unsafe fn mark(&self, c: Rect, bar: i32, w: i32, color: u32) {
        let w = self.s(w);
        self.fill(Rect { x: c.x + (c.w - w) / 2, y: bar - self.s(2), w, h: self.s(2) }, color);
    }
    /// Dibuja todo y devuelve dónde quedó el espectro, si suena algo.
    unsafe fn all(&mut self, r: Rect, active: usize) -> Option<(Rect, Rect)> {
        let d = DATA.lock().map(|d| d.clone()).unwrap_or_default();
        let a = audio::status();
        let (top, ph, rad, cell) = (self.s(3), r.h - self.s(6), self.s(7), self.s(20));
        let at = |x: i32, w: i32| Rect { x, y: top, w, h: ph };
        let full = |x: i32, w: i32| Rect { x, y: 0, w, h: r.h };
        self.back(r);

        // Centro: isla con el audio y el reloj.
        let playing = a.sources.first().cloned();
        let clock_w = self.width(&d.clock) + self.s(20);
        let bars_w = self.s(4) * audio::BANDS as i32 - self.s(2);
        let buttons = if a.media == Media::None { 1 } else { 2 };
        let audio_w = if playing.is_some() { self.s(8) + self.s(16) + self.s(7) + bars_w + self.s(6) + cell * buttons } else { 0 };
        let island = at((r.w - clock_w - audio_w) / 2, clock_w + audio_w);
        self.pill(island, rad);
        let mut spec = None;
        if let Some(p) = &playing {
            let ic = at(island.x + self.s(8), self.s(16));
            if p.icon != 0 { self.icon(p.icon, ic) } else { self.write("\u{E8D6}", ic, CYAN, self.glyph) }
            let s = Rect { x: ic.x + ic.w + self.s(7), y: top + self.s(3), w: bars_w, h: ph - self.s(6) };
            self.spectrum(s);
            spec = Some((s, island));
            let mut x = s.x + s.w + self.s(6);
            self.hits.push((full(island.x, x - island.x), Hit::Audio));
            if a.media != Media::None {
                self.write(if a.media == Media::Playing { "\u{E769}" } else { "\u{E768}" }, at(x, cell), CYAN, self.glyph);
                self.hits.push((full(x, cell), Hit::Play));
                x += cell;
            }
            self.write(if a.muted { "\u{E74F}" } else { "\u{E767}" }, at(x, cell), if a.muted { RED } else { FG }, self.glyph);
            self.hits.push((full(x, cell), Hit::Mute));
        }
        self.write(&d.clock, at(island.x + audio_w, clock_w), FG, self.text);
        self.hits.push((full(island.x + audio_w, clock_w), Hit::Clock));

        // Izquierda: logo de inicio, números de workspace, estilo de ventanas y dock de apps.
        let o = self.s(13);
        let logo = Rect { x: self.s(9), y: (r.h - o) / 2, w: o, h: o };
        self.logo(logo);
        self.hits.push((full(0, self.s(30)), Hit::Start));
        let empty = vec![];
        let apps = |n: usize| d.apps.get(n).unwrap_or(&empty);
        let mut x = self.s(32);
        // `active` es el id del workspace visible; los números son los del bloque de este monitor.
        let mine = workspace::range(workspace::block(active));
        for n in mine.clone().filter(|n| workspace::local(*n) < 5 || *n == active || !apps(*n).is_empty()) {
            let digit = at(x, cell);
            if n == active { self.mark(digit, r.h, 8, CYAN) }
            let c = if n == active { CYAN } else if apps(n).is_empty() { DIM } else { FG };
            self.write(&((workspace::local(n) + 1) % 10).to_string(), digit, c, self.text);
            self.hits.push((full(x, cell), Hit::Ws(n)));
            x += cell;
        }
        x += self.s(4);
        self.style(d.styles.get(active).copied().unwrap_or_default(), at(x, cell));
        self.hits.push((full(x, cell), Hit::Style(active)));
        x += cell + self.s(6);
        let dock: Vec<(usize, Win, isize)> = mine.flat_map(|n| apps(n).iter().map(move |a| (n, a.0, a.1)))
            .chain(d.minimized.iter().map(|a| (usize::MAX, a.0, a.1))).collect();
        let step = self.s(ICON.load(Relaxed) + 8);
        let room = ((island.x - self.s(8) - x - self.s(4)) / step).max(0) as usize;
        let dock = &dock[..dock.len().min(room)];
        x += self.s(2);
        for (n, win, icon) in dock {
            let c = full(x, step);
            // Las minimizadas, en gris: así se distinguen de un vistazo de las abiertas.
            self.icon_at(*icon, c, ICON.load(Relaxed), *n == usize::MAX);
            // Raya: la activa. Punto: las demás del workspace en pantalla.
            let mark = if *win == d.focused { Some((8, CYAN)) } else if *n == active { Some((3, DIM)) } else { None };
            if let Some((w, color)) = mark { self.mark(c, r.h, w, color) }
            self.hits.push((c, Hit::App(*win)));
            x += step;
        }

        // Derecha: red, volumen y batería; a su izquierda, la bandeja.
        let gw = self.s(22);
        let bat = d.battery.map(|(p, _)| format!("{p}%"));
        let bat_w = bat.as_ref().map_or(0, |t| gw + self.width(t) + self.s(6));
        let sw = gw * 2 + bat_w + self.s(4);
        let mut x = r.w - sw - self.s(6);
        let right = x;
        x += self.s(2);
        let net = audio::net();
        self.write(["\u{EB55}", "\u{E701}", "\u{E839}"][net as usize % 3], at(x, gw), if net == 0 { DIM } else { FG }, self.glyph);
        self.hits.push((full(x, gw), Hit::Net));
        x += gw;
        let vol = if a.muted { "\u{E74F}" } else { match a.volume { 0 => "\u{E992}", 1..=33 => "\u{E993}", 34..=66 => "\u{E994}", _ => "\u{E995}" } };
        self.write(vol, at(x, gw), if a.muted { DIM } else { FG }, self.glyph);
        self.hits.push((full(x, gw), Hit::Volume));
        x += gw;
        if let (Some(t), Some((p, plugged))) = (&bat, d.battery) {
            let n = (p / 10).min(10) as u32;
            let g = match (plugged, n) { (true, 10) => 0xEA93, (true, 9) => 0xE83E, (true, n) => 0xE85A + n, (false, 10) => 0xE83F, (false, n) => 0xE850 + n };
            let c = if plugged { GREEN } else if p <= 20 { RED } else { FG };
            self.write(&char::from_u32(g).unwrap_or(' ').to_string(), at(x, gw), c, self.glyph);
            self.write(t, at(x + gw, bat_w - gw - self.s(4)), FG, self.text);
            self.hits.push((full(x, bat_w), Hit::Battery));
        }
        let icons = systray::list();
        let small = TRAY.load(Relaxed);
        let cell = self.s(small + 6);
        let room = ((right - self.s(6) - island.x - island.w - self.s(8)) / cell).max(0) as usize;
        let fit = if icons.len() <= room.min(8) { icons.len() } else { room.min(8).saturating_sub(1) };
        let mut x = right - self.s(6);
        for i in icons.iter().take(fit) {
            x -= cell;
            self.icon_at(i.icon, full(x, cell), small, false);
            self.hits.push((full(x, cell), Hit::Tray(i.hwnd, i.id)));
        }
        if icons.len() > fit && room > 0 {
            x -= cell;
            self.write("\u{E76B}", at(x, cell), DIM, self.glyph);
            self.hits.push((full(x, cell), Hit::More));
        }
        spec
    }
}

unsafe fn paint(w: HWND) {
    let mut ps: PAINTSTRUCT = zeroed();
    let out = BeginPaint(w, &mut ps);
    let mut r: RECT = zeroed();
    GetClientRect(w, &mut r);
    let dc = CreateCompatibleDC(out);
    let bmp = CreateCompatibleBitmap(out, r.right, r.bottom);
    let old = SelectObject(dc, bmp);
    SetBkMode(dc, TRANSPARENT as _);
    let mut g = null_mut();
    GdipCreateFromHDC(dc, &mut g);
    GdipSetSmoothingMode(g, SmoothingModeAntiAlias);
    let px = FONT.load(Relaxed);
    let face = FACE.lock().map(|f| f.clone()).unwrap_or_default();
    let mut p = Painter { w, dc, g, text: Painter::font(w, &face, px, WEIGHT.load(Relaxed)), glyph: Painter::font(w, "Segoe Fluent Icons", px + 1, 400), hits: vec![] };
    // A 30 fps solo se redibuja el espectro.
    let dirty = crate::platform::win::conv(ps.rcPaint);
    let known = SPECTRUM.lock().ok().and_then(|s| s.get(&(w as isize)).copied());
    let whole = Rect { x: 0, y: 0, w: r.right, h: r.bottom };
    if let Some((s, island)) = known.filter(|k| k.0 == dirty) { p.back(whole); p.pill(island, p.s(7)); p.spectrum(s) } else {
        let spec = p.all(whole, GetWindowLongPtrW(w, GWLP_USERDATA) as usize);
        if let Ok(mut s) = SPECTRUM.lock() { match spec { Some(x) => { s.insert(w as isize, x); } None => { s.remove(&(w as isize)); } } }
        if let Ok(mut h) = HITS.lock() { h.insert(w as isize, std::mem::take(&mut p.hits)); }
    }
    BitBlt(out, dirty.x, dirty.y, dirty.w, dirty.h, dc, dirty.x, dirty.y, SRCCOPY);
    GdipDeleteGraphics(g);
    SelectObject(dc, old);
    DeleteObject(p.text);
    DeleteObject(p.glyph);
    DeleteObject(bmp);
    DeleteDC(dc);
    EndPaint(w, &ps);
}

fn hit(w: HWND, x: i32, y: i32) -> Option<Hit> { HITS.lock().ok()?.get(&(w as isize))?.iter().find(|h| h.0.contains(x, y)).map(|h| h.1) }

unsafe extern "system" fn proc(w: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let act = |c: &str, a: &str| push(Ev::Action(c.into(), a.into()));
    let over = || hit(w, lp as u16 as i16 as i32, (lp >> 16) as u16 as i16 as i32);
    match m {
        WM_PAINT => paint(w),
        WM_ERASEBKGND => return 1,
        WM_MOUSEACTIVATE => return MA_NOACTIVATE as LRESULT,
        WM_LBUTTONUP => match over() {
            Some(Hit::Start) => act("launcher", ""),
            Some(Hit::Ws(n)) => act("workspace", &format!("id:{n}")),
            Some(Hit::Style(n)) => act("windowstyle", &format!("next {n}")),
            Some(Hit::App(a)) => push(Ev::Goto(a)),
            Some(Hit::Play) => audio::toggle_play(),
            Some(Hit::Mute) => audio::toggle_mute(),
            Some(Hit::Audio) => push(Ev::AudioMenu),
            Some(Hit::Clock) => act("sendshortcut", "WIN, N"),
            Some(Hit::Net) => act("exec", "ms-availablenetworks:"),
            Some(Hit::Volume) => act("sendshortcut", "WIN CTRL, V"),
            Some(Hit::Battery) => act("sendshortcut", "WIN, A"),
            Some(Hit::Tray(h, id)) => systray::click(h, id, Click::Left),
            Some(Hit::More) => push(Ev::MoreIcons),
            None => {}
        },
        WM_LBUTTONDBLCLK => if let Some(Hit::Tray(h, id)) = over() { systray::click(h, id, Click::Double) },
        WM_RBUTTONUP => match over() {
            Some(Hit::Tray(h, id)) => systray::click(h, id, Click::Right),
            Some(Hit::Volume | Hit::Audio | Hit::Play | Hit::Mute) => audio::toggle_mute(),
            Some(Hit::Net) => act("exec", "ms-settings:network"),
            _ => push(Ev::TrayMenu),
        },
        WM_MBUTTONUP => if let Some(Hit::App(a)) = over() { crate::platform::win::close(a) },
        WM_MOUSEWHEEL => {
            let up = (wp >> 16) as u16 as i16 > 0;
            let mut p = POINT { x: lp as u16 as i16 as i32, y: (lp >> 16) as u16 as i16 as i32 };
            ScreenToClient(w, &mut p);
            match hit(w, p.x, p.y) {
                Some(Hit::Volume | Hit::Audio | Hit::Play | Hit::Mute) => input::send_combo(0, if up { 0xAF } else { 0xAE }, false),
                _ => act("workspace", if up { "e-1" } else { "e+1" }),
            }
        }
        _ => return DefWindowProcW(w, m, wp, lp),
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn minimizadas_en_gris() {
        let p = monochrome(0xFF_FF0000);
        let (r, g, b) = ((p >> 16) & 0xFF, (p >> 8) & 0xFF, p & 0xFF);
        assert!(r == g && g == b, "sin color");
        assert!(p >> 24 < 0xFF, "algo más apagada");
        assert_eq!(monochrome(0) >> 24, 0, "lo transparente sigue transparente");
    }
}
