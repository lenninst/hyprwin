//! Panel de aplicaciones: cristal, buscador y cuadrícula. Se abre con la tecla Windows.
use crate::{app::{push, Ev}, domain::tree::{Rect, Win}, platform::win::{self, wide}, services::apps::{self, App, Icon, Kind}, ui::{bar, glass}};
use std::result::Result::Ok;
use std::{mem::{size_of, zeroed}, ptr::{null, null_mut}, sync::{atomic::{AtomicIsize, Ordering::Relaxed}, Mutex}};
use windows_sys::Win32::{Foundation::*, Graphics::{Gdi::*, GdiPlus::*}, System::LibraryLoader::GetModuleHandleW,
    UI::{HiDpi::GetDpiForWindow, Input::KeyboardAndMouse::*, WindowsAndMessaging::*}};

const CYAN: u32 = 0x33CCFF;
const FG: u32 = 0xF2F4FF;
const DIM: u32 = 0xA3AACB;
const GLYPH: &str = "Segoe Fluent Icons";
// Medidas a 96 ppp.
const W: i32 = 760;
const H: i32 = 560;
const SHADOW: i32 = 36;
const RADIUS: i32 = 22;
const PAD: i32 = 24;
const TOP: i32 = 84;
const COLS: usize = 7;
const CELL: i32 = 98;
const ROW: i32 = 48;
/// Fotogramas de la entrada.
const STEPS: i32 = 8;

static WINDOW: AtomicIsize = AtomicIsize::new(0);
static UI: Mutex<Option<Ui>> = Mutex::new(None);

#[derive(Clone, Copy, PartialEq)]
enum Hit { App(usize), Power, Settings }
struct Ui {
    dpi: i32, panel: Rect, back: Vec<u32>, query: String, sel: usize, scroll: i32,
    apps: Vec<App>, uses: Vec<(String, f32)>, cells: Vec<(usize, Rect)>, heads: Vec<(&'static str, i32)>, tall: i32,
    before: Win, active: bool, step: i32, mouse: (i32, i32),
    /// Último dibujo: la animación de entrada solo lo mueve.
    image: Option<Canvas>,
}

impl Ui {
    fn s(&self, n: i32) -> i32 { n * self.dpi / 96 }
    /// Zona con desplazamiento, relativa al panel.
    fn view(&self) -> Rect { let t = self.s(TOP); Rect { x: self.s(PAD), y: t, w: self.panel.w - 2 * self.s(PAD), h: self.panel.h - t - self.s(14) } }
    /// Coloca iconos (o resultados) en coordenadas del contenido.
    fn arrange(&mut self) {
        let v = self.view();
        self.cells.clear();
        self.heads.clear();
        let mut y = 0;
        if self.query.trim().is_empty() {
            let of = |k: Kind| (0..self.apps.len()).filter(|i| self.apps[*i].kind == k).collect::<Vec<_>>();
            let (w, h) = (v.w / COLS as i32, self.s(CELL));
            for (name, list) in [("Frecuentes", apps::frequent(&self.apps, &self.uses, COLS)), ("Aplicaciones", of(Kind::App)), ("Herramientas de Windows", of(Kind::Tool))] {
                if list.is_empty() { continue }
                self.heads.push((name, y));
                y += self.s(28);
                for (n, i) in list.iter().enumerate() { self.cells.push((*i, Rect { x: (n % COLS) as i32 * w, y: y + (n / COLS) as i32 * h, w, h })) }
                y += list.len().div_ceil(COLS) as i32 * h + self.s(6);
            }
        } else {
            for i in apps::search(&self.apps, &self.uses, &self.query).into_iter().take(40) {
                self.cells.push((i, Rect { x: 0, y, w: v.w, h: self.s(ROW) }));
                y += self.s(ROW);
            }
        }
        self.tall = y;
        self.sel = self.sel.min(self.cells.len().saturating_sub(1));
        self.scroll = self.scroll.clamp(0, (y - v.h).max(0));
    }
    fn reveal(&mut self) {
        let (v, Some((_, r))) = (self.view(), self.cells.get(self.sel).copied()) else { return };
        // En la primera fila de una sección, enseñar también su título.
        let top = self.heads.iter().map(|h| h.1).find(|y| *y < r.y && r.y - *y <= self.s(30)).unwrap_or(r.y);
        if top < self.scroll { self.scroll = top } else if r.y + r.h > self.scroll + v.h { self.scroll = r.y + r.h - v.h }
    }
    fn go(&mut self, k: u16) {
        let Some((_, r)) = self.cells.get(self.sel).copied() else { return };
        let n = self.cells.len();
        let vertical = |down: bool, steps: i32| {
            let mut at = (self.sel, r);
            for _ in 0..steps {
                let next = self.cells.iter().enumerate().filter(|(_, c)| if down { c.1.y > at.1.y } else { c.1.y < at.1.y })
                    .min_by_key(|(_, c)| ((c.1.y - at.1.y).abs(), (c.1.x - r.x).abs()));
                match next { Some((i, c)) => at = (i, c.1), None => break }
            }
            at.0
        };
        self.sel = match k {
            VK_LEFT => self.sel.saturating_sub(1),
            VK_RIGHT => (self.sel + 1).min(n - 1),
            VK_TAB => if win::shift() { (self.sel + n - 1) % n } else { (self.sel + 1) % n },
            VK_UP => vertical(false, 1),
            VK_DOWN => vertical(true, 1),
            VK_PRIOR => vertical(false, 4),
            VK_NEXT => vertical(true, 4),
            VK_HOME => 0,
            _ => n - 1,
        };
        self.reveal();
    }
    fn type_in(&mut self, f: impl FnOnce(&mut String)) { f(&mut self.query); (self.sel, self.scroll) = (0, 0); self.arrange() }
    fn search_box(&self) -> Rect { Rect { x: self.s(PAD), y: self.s(20), w: self.panel.w - 2 * self.s(PAD), h: self.s(46) } }
    fn button(&self, i: i32) -> Rect { let (b, w) = (self.search_box(), self.s(38)); Rect { x: b.x + b.w - self.s(6) - w * (i + 1), y: b.y, w, h: b.h } }
    /// Qué hay en un punto relativo al panel.
    fn hit(&self, x: i32, y: i32) -> Option<Hit> {
        if self.button(0).contains(x, y) { return Some(Hit::Power) }
        if self.button(1).contains(x, y) { return Some(Hit::Settings) }
        let v = self.view();
        if !v.contains(x, y) { return None }
        self.cells.iter().position(|c| c.1.contains(x - v.x, y - v.y + self.scroll)).map(Hit::App)
    }
}

/// Lienzo: una imagen de 32 bits sobre la que pintan GDI, GDI+ y nuestro código.
struct Canvas { dc: HDC, bmp: HBITMAP, old: HGDIOBJ, g: *mut GpGraphics, px: *mut u32, w: i32, h: i32, clip: (i32, i32), face: String }
// Solo se usa en el hilo principal; hace falta para guardarlo en `UI`.
unsafe impl Send for Canvas {}
impl Drop for Canvas {
    fn drop(&mut self) { unsafe { GdipDeleteGraphics(self.g); SelectObject(self.dc, self.old); DeleteObject(self.bmp); DeleteDC(self.dc); } }
}
impl Canvas {
    unsafe fn new(w: i32, h: i32) -> Canvas {
        bar::gdip();
        let dc = CreateCompatibleDC(null_mut());
        let mut bi: BITMAPINFO = zeroed();
        bi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
        bi.bmiHeader.biWidth = w;
        bi.bmiHeader.biHeight = -h;
        bi.bmiHeader.biPlanes = 1;
        bi.bmiHeader.biBitCount = 32;
        let mut p = null_mut();
        let bmp = CreateDIBSection(dc, &bi, DIB_RGB_COLORS, &mut p, null_mut(), 0);
        let old = SelectObject(dc, bmp);
        SetBkMode(dc, TRANSPARENT as _);
        let mut g = null_mut();
        GdipCreateFromHDC(dc, &mut g);
        GdipSetSmoothingMode(g, SmoothingModeAntiAlias);
        Canvas { dc, bmp, old, g, px: p as *mut u32, w, h, clip: (0, h), face: bar::FACE.lock().map(|f| f.clone()).unwrap_or_default() }
    }
    #[allow(clippy::mut_from_ref)]
    unsafe fn pixels(&self) -> &mut [u32] { GdiFlush(); std::slice::from_raw_parts_mut(self.px, (self.w * self.h) as usize) }
    unsafe fn clip(&mut self, r: Rect) {
        self.clip = (r.y, r.y + r.h);
        let rgn = CreateRectRgn(r.x, r.y, r.x + r.w, r.y + r.h);
        SelectClipRgn(self.dc, rgn);
        DeleteObject(rgn);
        GdipSetClipRectI(self.g, r.x, r.y, r.w, r.h, CombineModeReplace);
    }
    unsafe fn round(&self, r: Rect, radius: i32, fill: u32, edge: u32) {
        let (x, y, w, h) = (r.x as f32, r.y as f32, r.w as f32 - 1.0, r.h as f32 - 1.0);
        let d = (radius as f32 * 2.0).min(w).min(h);
        let mut path: *mut GpPath = null_mut();
        GdipCreatePath(FillModeAlternate, &mut path);
        for (px, py, a) in [(x, y, 180.0), (x + w - d, y, 270.0), (x + w - d, y + h - d, 0.0), (x, y + h - d, 90.0)] { GdipAddPathArc(path, px, py, d, d, a, 90.0); }
        GdipClosePathFigure(path);
        let mut b: *mut GpSolidFill = null_mut();
        GdipCreateSolidFill(fill, &mut b);
        GdipFillPath(self.g, b as *mut GpBrush, path);
        GdipDeleteBrush(b as *mut GpBrush);
        if edge != 0 {
            let mut pen: *mut GpPen = null_mut();
            GdipCreatePen1(edge, 1.0, UnitPixel, &mut pen);
            GdipDrawPath(self.g, pen, path);
            GdipDeletePen(pen);
        }
        GdipDeletePath(path);
        GdipFlush(self.g, FlushIntentionSync);
    }
    /// Escribe y devuelve el ancho. `face` vacía: la letra de la barra.
    #[allow(clippy::too_many_arguments)]
    unsafe fn text(&self, s: &str, r: Rect, face: &str, px: i32, weight: i32, c: u32, flags: u32) -> i32 {
        let mut lf: LOGFONTW = zeroed();
        lf.lfHeight = -px;
        lf.lfWeight = weight;
        lf.lfQuality = CLEARTYPE_QUALITY as _;
        for (d, c) in lf.lfFaceName[..31].iter_mut().zip((if face.is_empty() { &self.face } else { face }).encode_utf16()) { *d = c }
        let f = CreateFontIndirectW(&lf);
        let old = SelectObject(self.dc, f);
        SetTextColor(self.dc, (c & 0xFF) << 16 | c & 0xFF00 | c >> 16);
        let t = wide(s);
        let mut m: RECT = zeroed();
        DrawTextW(self.dc, t.as_ptr(), -1, &mut m, DT_CALCRECT | DT_SINGLELINE | DT_NOPREFIX);
        let mut rc = RECT { left: r.x, top: r.y, right: r.x + r.w, bottom: r.y + r.h };
        // Alineado a la derecha se recorta por el principio: así se ve lo último que se escribe.
        let cut = if flags & DT_RIGHT != 0 { 0 } else { DT_END_ELLIPSIS };
        if r.w > 0 { DrawTextW(self.dc, t.as_ptr(), -1, &mut rc, flags | DT_NOPREFIX | cut); }
        SelectObject(self.dc, old);
        DeleteObject(f);
        m.right
    }
    /// Icono reducido por promedio de área.
    unsafe fn icon(&self, i: &Icon, x: i32, y: i32, n: i32) {
        let px = self.pixels();
        let k = i.n as f32 / n as f32;
        for dy in 0..n {
            let ty = y + dy;
            if ty < self.clip.0 || ty >= self.clip.1 { continue }
            for dx in 0..n {
                let (x0, x1, y0, y1) = (dx as f32 * k, (dx + 1) as f32 * k, dy as f32 * k, (dy + 1) as f32 * k);
                let (mut c, mut area) = ([0.0f32; 4], 0.0f32);
                for sy in y0 as usize..(y1.ceil() as usize).min(i.n) {
                    for sx in x0 as usize..(x1.ceil() as usize).min(i.n) {
                        let a = (x1.min(sx as f32 + 1.0) - x0.max(sx as f32)) * (y1.min(sy as f32 + 1.0) - y0.max(sy as f32));
                        let p = i.px[sy * i.n + sx];
                        for (j, v) in c.iter_mut().enumerate() { *v += (p >> (j * 8) & 255) as f32 * a }
                        area += a;
                    }
                }
                let d = &mut px[(ty * self.w + x + dx) as usize];
                let (old, keep) = (*d, 1.0 - c[3] / area / 255.0);
                *d = (0..3).fold(0, |o, j| o | ((c[j] / area + (old >> (j * 8) & 255) as f32 * keep).min(255.0) as u32) << (j * 8));
            }
        }
    }
}

/// Dibuja el panel con su sombra; el alfa va ya multiplicado.
unsafe fn render(u: &Ui) -> Canvas {
    let m = u.s(SHADOW);
    let (pw, ph) = (u.panel.w, u.panel.h);
    let mut c = Canvas::new(pw + 2 * m, ph + 2 * m);
    let (w, h) = (c.w, c.h);
    let px = c.pixels();
    for y in 0..ph { px[((y + m) * w + m) as usize..][..pw as usize].copy_from_slice(&u.back[(y * pw) as usize..][..pw as usize]) }
    let at = |r: Rect| Rect { x: r.x + m, y: r.y + m, ..r };
    let line = DT_SINGLELINE | DT_VCENTER;

    let b = u.search_box();
    c.round(at(b), b.h / 2, 0x5008_0812, 0x40FF_FFFF);
    c.text("\u{E721}", at(Rect { x: b.x + u.s(6), w: u.s(40), ..b }), GLYPH, u.s(16), 400, CYAN, DT_CENTER | line);
    let field = Rect { x: b.x + u.s(48), w: b.w - u.s(48 + 92), ..b };
    if u.query.is_empty() { c.text("Buscar aplicaciones", at(Rect { x: field.x + u.s(6), ..field }), "", u.s(17), 400, DIM, line); }
    let typed = u.query.replace(' ', "\u{A0}");
    let long = c.text(&typed, Rect { w: 0, ..field }, "", u.s(17), 400, FG, DT_SINGLELINE);
    c.text(&typed, at(field), "", u.s(17), 400, FG, line | if long > field.w { DT_RIGHT } else { 0 });
    c.round(at(Rect { x: field.x + long.min(field.w) + u.s(1), y: b.y + u.s(13), w: u.s(2) + 1, h: b.h - u.s(26) }), 1, 0xFF00_0000 | CYAN, 0);
    for (i, g) in [(0, "\u{E7E8}"), (1, "\u{E713}")] { c.text(g, at(u.button(i)), GLYPH, u.s(15), 400, DIM, DT_CENTER | line); }

    let v = u.view();
    let vis = at(v);
    c.clip(vis);
    let place = |r: Rect| Rect { x: r.x + vis.x, y: r.y + vis.y - u.scroll, ..r };
    let seen = |r: Rect| r.y + r.h > vis.y && r.y < vis.y + vis.h;
    for (name, y) in &u.heads {
        let r = place(Rect { x: u.s(8), y: *y, w: v.w, h: u.s(26) });
        if seen(r) { c.text(name, r, "", u.s(12), 600, DIM, line); }
    }
    let list = !u.query.trim().is_empty();
    for (n, (i, r)) in u.cells.iter().enumerate() {
        let (a, r) = (&u.apps[*i], place(*r));
        if !seen(r) { continue }
        if n == u.sel { c.round(Rect { x: r.x + u.s(2), y: r.y + u.s(1), w: r.w - u.s(4), h: r.h - u.s(2) }, u.s(14), 0x2AFF_FFFF, 0xB000_0000 | CYAN) }
        let (size, x, y) = if list { (u.s(30), r.x + u.s(14), r.y + (r.h - u.s(30)) / 2) } else { (u.s(44), r.x + (r.w - u.s(44)) / 2, r.y + u.s(10)) };
        match &a.icon {
            Some(icon) => c.icon(icon, x, y, size),
            None => { c.text("\u{ECAA}", Rect { x, y, w: size, h: size }, GLYPH, size * 2 / 3, 400, DIM, DT_CENTER | line); }
        }
        if list {
            c.text(&a.name, Rect { x: r.x + u.s(58), w: r.w - u.s(58 + 120), ..r }, "", u.s(14), 400, FG, line);
            let what = if n == u.sel { "Intro para abrir" } else { match a.kind { Kind::App => "", Kind::Tool => "Windows", Kind::Doc => "Documento" } };
            c.text(what, Rect { x: r.x + r.w - u.s(116), w: u.s(100), ..r }, "", u.s(11), 400, DIM, line | DT_RIGHT);
        } else {
            c.text(&a.name, Rect { x: r.x + u.s(6), y: r.y + u.s(59), w: r.w - u.s(12), h: u.s(34) }, "", u.s(12), 400, FG, DT_CENTER | DT_WORDBREAK | DT_EDITCONTROL);
        }
    }
    if u.cells.is_empty() {
        let mid = Rect { y: vis.y + vis.h / 2 - u.s(40), h: u.s(30), ..vis };
        c.text(&if u.apps.is_empty() { "Cargando aplicaciones…".to_string() } else { format!("Nada se llama «{}»", u.query.trim()) }, mid, "", u.s(16), 400, FG, DT_CENTER | line);
        if !u.apps.is_empty() { c.text("Intro para buscarlo en Internet", Rect { y: mid.y + u.s(30), ..mid }, "", u.s(12), 400, DIM, DT_CENTER | line); }
    }
    c.clip(Rect { x: 0, y: 0, w, h });
    if u.tall > v.h {
        let len = (v.h * v.h / u.tall).max(u.s(30));
        c.round(Rect { x: vis.x + vis.w + u.s(9), y: vis.y + (v.h - len) * u.scroll / (u.tall - v.h), w: u.s(4) + 1, h: len }, u.s(2), 0x60FF_FFFF, 0);
    }
    c.round(Rect { x: m, y: m, w: pw, h: ph }, u.s(RADIUS), 0, 0x58FF_FFFF);

    // Esquinas redondas y sombra: distancia con signo al borde del panel.
    let (hw, hh, rad, size) = (pw as f32 / 2.0, ph as f32 / 2.0, u.s(RADIUS) as f32, m as f32);
    let edge = |x: i32, y: i32, down: f32| {
        let dx = (x as f32 + 0.5 - size - hw).abs() - hw + rad;
        let dy = (y as f32 + 0.5 - size - hh - down).abs() - hh + rad;
        dx.max(dy).min(0.0) + (dx.max(0.0).powi(2) + dy.max(0.0).powi(2)).sqrt() - rad
    };
    let px = c.pixels();
    for y in 0..h {
        for x in 0..w {
            let p = &mut px[(y * w + x) as usize];
            let inside = (0.5 - edge(x, y, 0.0)).clamp(0.0, 1.0);
            if inside >= 1.0 { *p |= 0xFF00_0000; continue }
            let far = (1.0 - edge(x, y, size * 0.2).max(0.0) / (size * 0.8)).clamp(0.0, 1.0);
            let dark = far * far * 0.5 * (1.0 - inside);
            let old = *p;
            let part = |sh: u32| ((old >> sh & 255) as f32 * inside) as u32;
            *p = part(0) | part(8) << 8 | part(16) << 16 | (((inside + dark) * 255.0) as u32) << 24;
        }
    }
    c
}

/// Copia de lo que hay en pantalla en `r`.
unsafe fn screen(r: Rect) -> Vec<u32> {
    let c = Canvas::new(r.w, r.h);
    let s = GetDC(null_mut());
    BitBlt(c.dc, 0, 0, r.w, r.h, s, r.x, r.y, SRCCOPY);
    ReleaseDC(null_mut(), s);
    c.pixels().to_vec()
}
fn new(area: Rect, dpi: i32, before: Win) -> Ui {
    let (w, h) = ((W * dpi / 96).min(area.w - 40), (H * dpi / 96).min(area.h - 40));
    let panel = Rect { x: area.x + (area.w - w) / 2, y: area.y + (area.h - h) / 2, w, h };
    let back = glass::panel(&unsafe { screen(panel) }, w as usize, h as usize);
    let mut u = Ui { dpi, panel, back, query: String::new(), sel: 0, scroll: 0, apps: apps::all(), uses: apps::uses(), cells: vec![], heads: vec![],
        tall: 0, before, active: false, step: 0, mouse: win::cursor(), image: None };
    u.arrange();
    u
}

fn hwnd() -> HWND { WINDOW.load(Relaxed) as HWND }
pub fn is_open() -> bool { UI.lock().is_ok_and(|u| u.is_some()) }
/// El catálogo cambió (desde otro hilo).
pub fn changed() { if !hwnd().is_null() { unsafe { PostMessageW(hwnd(), WM_APP, 0, 0); } } }
/// Estado para las pruebas.
pub fn dump() -> String {
    let Ok(u) = UI.lock() else { return String::new() };
    match u.as_ref() {
        Some(u) => format!("Lanzador:abierto:{}:{}:{}|{}|{}|{}|{}\n", u.query, u.cells.len(), u.cells.get(u.sel).map_or("", |c| &u.apps[c.0].name), u.panel.x, u.panel.y, u.panel.w, u.panel.h),
        None => "Lanzador:cerrado|0|0|0|0\n".into(),
    }
}

fn show(w: HWND) {
    let Ok(mut g) = UI.lock() else { return };
    let Some(u) = g.as_mut() else { return };
    unsafe {
        let c = match u.image.take() { Some(c) => c, None => render(u) };
        // Entra subiendo un poco mientras aparece.
        let ease = 1.0 - (1.0 - (u.step as f32 / STEPS as f32).min(1.0)).powi(3);
        let m = u.s(SHADOW);
        let at = POINT { x: u.panel.x - m, y: u.panel.y - m + ((1.0 - ease) * u.s(14) as f32) as i32 };
        let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: (ease * 255.0) as u8, AlphaFormat: AC_SRC_ALPHA as u8 };
        UpdateLayeredWindow(w, null_mut(), &at, &SIZE { cx: c.w, cy: c.h }, c.dc, &POINT { x: 0, y: 0 }, 0, &blend, ULW_ALPHA);
        u.image = Some(c);
    }
}
/// Cambia el estado y lo vuelve a dibujar.
fn with(f: impl FnOnce(&mut Ui)) {
    {
        let Ok(mut g) = UI.lock() else { return };
        let Some(u) = g.as_mut() else { return };
        f(u);
        u.image = None;
    }
    show(hwnd());
}

pub fn toggle(area: Rect) {
    if is_open() { return close(true) }
    apps::refresh();
    unsafe {
        if hwnd().is_null() {
            let (inst, class) = (GetModuleHandleW(null()), wide("HyprwinLauncher"));
            let mut wc: WNDCLASSW = zeroed();
            wc.lpfnWndProc = Some(proc);
            wc.hInstance = inst;
            wc.lpszClassName = class.as_ptr();
            wc.hCursor = LoadCursorW(null_mut(), IDC_ARROW);
            RegisterClassW(&wc);
            WINDOW.store(CreateWindowExW(WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_TOPMOST, class.as_ptr(), wide("Aplicaciones").as_ptr(), WS_POPUP,
                area.x, area.y, 10, 10, null_mut(), null_mut(), inst, null()) as isize, Relaxed);
        }
        let w = hwnd();
        if w.is_null() { return win::log("no pude crear el panel de aplicaciones") }
        SetWindowPos(w, HWND_TOPMOST, area.x, area.y, 10, 10, SWP_NOACTIVATE);
        let u = new(area, GetDpiForWindow(w).max(96) as i32, win::foreground());
        if let Ok(mut g) = UI.lock() { *g = Some(u) }
        show(w);
        ShowWindow(w, SW_SHOWNOACTIVATE);
        win::activate(w as Win);
        SetTimer(w, 1, 12, None);
    }
}
/// `back`: devuelve el foco a la ventana de antes.
pub fn close(back: bool) {
    let Some(u) = UI.lock().ok().and_then(|mut g| g.take()) else { return };
    unsafe {
        KillTimer(hwnd(), 1);
        if back && win::foreground() == hwnd() as Win {
            if win::exists(u.before) && win::visible(u.before) { win::activate(u.before) } else { win::focus_desktop() }
        }
        ShowWindow(hwnd(), SW_HIDE);
    }
}
fn open_selected(admin: bool) {
    let found = UI.lock().ok().and_then(|g| g.as_ref().map(|u| (u.cells.get(u.sel).map(|c| u.apps[c.0].clone()), u.query.trim().to_string())));
    match found {
        Some((Some(a), _)) => { close(false); apps::launch(&a, admin) }
        Some((None, q)) if !q.is_empty() => {
            close(false);
            let q: String = q.bytes().map(|b| if b.is_ascii_alphanumeric() { (b as char).to_string() } else { format!("%{b:02X}") }).collect();
            win::open("open", &format!("https://duckduckgo.com/?q={q}"), "el navegador");
        }
        _ => {}
    }
}

unsafe extern "system" fn proc(w: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let ctrl = || GetKeyState(VK_CONTROL as i32) < 0;
    let hit = || {
        let p = (lp as u16 as i16 as i32, (lp >> 16) as u16 as i16 as i32);
        UI.lock().ok().and_then(|g| g.as_ref().and_then(|u| u.hit(p.0 - u.s(SHADOW), p.1 - u.s(SHADOW))))
    };
    match m {
        WM_ACTIVATE if wp & 0xFFFF != 0 => { if let Ok(mut g) = UI.try_lock() { if let Some(u) = g.as_mut() { u.active = true } } }
        WM_ACTIVATE => {
            let was = UI.try_lock().is_ok_and(|g| g.as_ref().is_some_and(|u| u.active));
            if was { close(false) }
        }
        WM_TIMER => {
            let (mut draw, mut retry) = (false, false);
            if let Ok(mut g) = UI.lock() {
                if let Some(u) = g.as_mut() {
                    u.step += 1;
                    draw = u.step <= STEPS;
                    retry = !u.active && u.step % 8 == 0;
                    if !draw && (u.active || u.step > 120) { KillTimer(w, 1); }
                }
            }
            if draw { show(w) }
            if retry { win::activate(w as Win) }
        }
        WM_APP => with(|u| { u.apps = apps::all(); u.uses = apps::uses(); u.arrange() }),
        WM_KEYDOWN => match wp as u16 {
            VK_ESCAPE => {
                // Primero borra lo escrito; otra vez, cierra.
                let typed = UI.lock().is_ok_and(|g| g.as_ref().is_some_and(|u| !u.query.is_empty()));
                if typed { with(|u| u.type_in(|q| q.clear())) } else { close(true) }
            }
            VK_RETURN => open_selected(ctrl() && win::shift()),
            VK_BACK => with(|u| u.type_in(|q| if ctrl() { q.clear() } else { q.pop(); })),
            k @ (VK_LEFT | VK_RIGHT | VK_UP | VK_DOWN | VK_TAB | VK_HOME | VK_END | VK_PRIOR | VK_NEXT) => with(|u| u.go(k)),
            _ => {}
        },
        WM_CHAR => if let Some(c) = char::from_u32(wp as u32).filter(|c| !c.is_control()) {
            with(|u| if u.query.chars().count() < 60 && !(c == ' ' && u.query.is_empty()) { u.type_in(|q| q.push(c)) })
        },
        WM_MOUSEMOVE => {
            // Al abrirse bajo el cursor no debe cambiar la selección: solo si el ratón se mueve de verdad.
            let now = win::cursor();
            let over = hit();
            let mut new = None;
            if let Ok(mut g) = UI.lock() {
                if let Some(u) = g.as_mut() {
                    if let Some(Hit::App(i)) = over { if u.mouse != now && u.sel != i { new = Some(i) } }
                    u.mouse = now;
                }
            }
            if let Some(i) = new { with(|u| u.sel = i) }
        }
        WM_MOUSEWHEEL => {
            let up = (wp >> 16) as u16 as i16 as i32;
            with(|u| u.scroll = (u.scroll - up * u.s(CELL) / 120).clamp(0, (u.tall - u.view().h).max(0)))
        }
        WM_LBUTTONUP => match hit() {
            Some(Hit::App(i)) => {
                if let Ok(mut g) = UI.lock() { if let Some(u) = g.as_mut() { u.sel = i } }
                open_selected(false)
            }
            Some(Hit::Power) => { close(true); push(Ev::Action("sysmenu".into(), String::new())) }
            Some(Hit::Settings) => { close(false); win::open("open", "ms-settings:", "Configuración") }
            None => {}
        },
        WM_CLOSE => close(true),
        _ => return DefWindowProcW(w, m, wp, lp),
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    /// Vista previa sobre la pantalla real: LAUNCHER_OUT=x.bmp cargo test -- --ignored launcher_preview
    #[test] #[ignore] fn launcher_preview() {
        let out = std::env::var("LAUNCHER_OUT").unwrap();
        unsafe { windows_sys::Win32::System::Com::CoInitializeEx(null(), 2); apps::load().unwrap() }
        *bar::FACE.lock().unwrap() = "Segoe UI Variable Text".into();
        for (n, q) in ["", "stu", "manual", "zzzz"].iter().enumerate() {
            let mut u = new(Rect { x: 0, y: 0, w: 1366, h: 768 }, 96, 0);
            if n == 0 { u.uses = ["Bitwig Studio", "Zen", "Terminal", "Spotify", "Claude"].iter().enumerate().filter_map(|(i, n)| Some((u.apps.iter().find(|a| a.name == *n)?.id.clone(), 9.0 - i as f32))).collect() }
            u.query = q.to_string();
            u.arrange();
            let t = std::time::Instant::now();
            let c = unsafe { render(&u) };
            println!("{q:?}: {} elementos, dibujado en {} ms", u.cells.len(), t.elapsed().as_millis());
            let m = u.s(SHADOW);
            let under = unsafe { screen(Rect { x: u.panel.x - m, y: u.panel.y - m, w: c.w, h: c.h }) };
            let mut f = b"BM".to_vec();
            for v in [54 + c.w * c.h * 4, 0, 54, 40, c.w, -c.h, 1 | 32 << 16, 0, 0, 0, 0, 0, 0] { f.extend(v.to_le_bytes()) }
            for (p, b) in unsafe { c.pixels() }.iter().zip(under) {
                let a = *p >> 24;
                let mix = |s: u32| ((*p >> s & 255) + (b >> s & 255) * (255 - a) / 255).min(255);
                f.extend((mix(0) | mix(8) << 8 | mix(16) << 16).to_le_bytes());
            }
            std::fs::write(out.replace(".bmp", &format!("{n}.bmp")), f).unwrap();
        }
    }
}
