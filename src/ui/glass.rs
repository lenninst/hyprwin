//! Fondo de cristal de la barra: el fondo de pantalla que hay detrás, desenfocado, con brillo en los bordes.
//! Se calcula aquí y no con el desenfoque de Windows, que desaparece si los efectos de transparencia están apagados.
use crate::{domain::tree::Rect, platform::win::{self, wide}, ui::bar};
use std::{collections::HashMap, mem::{size_of, zeroed}, ptr::{null, null_mut}, sync::{atomic::{AtomicU8, Ordering::Relaxed}, mpsc::{channel, Sender}, Arc, LazyLock, Mutex}, time::Duration};
use windows_sys::Win32::{Graphics::Gdi::*, Storage::Xps::PrintWindow, UI::WindowsAndMessaging::*};

/// Cuánto se oscurece el cristal (0 transparente, 255 liso).
pub static TINT: AtomicU8 = AtomicU8::new(115);
const DARK: [f32; 3] = [0x1E as f32, 0x16 as f32, 0x16 as f32]; // azul, verde, rojo

pub type Pixels = Arc<Vec<u32>>;
static DONE: LazyLock<Mutex<HashMap<isize, (Rect, Pixels)>>> = LazyLock::new(Default::default);
static WAKE: LazyLock<Mutex<Sender<()>>> = LazyLock::new(|| {
    let (tx, rx) = channel();
    std::thread::spawn(move || loop {
        // Al avisar, y cada poco por si el fondo es una presentación.
        let _ = rx.recv_timeout(Duration::from_secs(20));
        while rx.try_recv().is_ok() {}
        update();
    });
    Mutex::new(tx)
});

/// Vuelve a calcular el cristal de todas las barras, en segundo plano.
pub fn refresh() { if let Ok(t) = WAKE.lock() { let _ = t.send(()); } }
pub fn get(bar: isize, w: i32, h: i32) -> Option<Pixels> {
    DONE.lock().ok()?.get(&bar).filter(|g| g.0.w == w && g.0.h == h).map(|g| g.1.clone())
}

fn update() {
    let bars = bar::windows();
    let Ok(mut done) = DONE.lock() else { return };
    done.retain(|b, _| bars.contains(b));
    drop(done);
    if bars.is_empty() { return }
    let Some((origin, px)) = desktop() else { return };
    for b in bars {
        let r = win::raw_rect(b);
        if r.w <= 0 || r.h <= 0 { continue }
        let new = glass(&px, origin, r, TINT.load(Relaxed) as f32 / 255.0);
        let Ok(mut done) = DONE.lock() else { return };
        if done.get(&b).is_some_and(|o| o.0 == r && *o.1 == new) { continue }
        done.insert(b, (r, Arc::new(new)));
        drop(done);
        bar::invalidate();
    }
}

/// Imagen del escritorio sin ventanas, con su rectángulo en pantalla.
fn desktop() -> Option<(Rect, Vec<u32>)> {
    unsafe {
        let w = FindWindowW(wide("Progman").as_ptr(), null());
        if w.is_null() || IsHungAppWindow(w) != 0 { return None }
        let r = win::raw_rect(w as isize);
        if r.w <= 0 || r.h <= 0 { return None }
        let screen = GetDC(null_mut());
        let dc = CreateCompatibleDC(screen);
        let bmp = CreateCompatibleBitmap(screen, r.w, r.h);
        let old = SelectObject(dc, bmp);
        let ok = PrintWindow(w, dc, 2); // 2: contenido completo, también lo pintado por la GPU
        SelectObject(dc, old);
        let mut bi: BITMAPINFO = zeroed();
        bi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
        bi.bmiHeader.biWidth = r.w;
        bi.bmiHeader.biHeight = -r.h;
        bi.bmiHeader.biPlanes = 1;
        bi.bmiHeader.biBitCount = 32;
        let mut px = vec![0u32; (r.w * r.h) as usize];
        let lines = GetDIBits(dc, bmp, 0, r.h as u32, px.as_mut_ptr() as *mut _, &mut bi, DIB_RGB_COLORS);
        DeleteObject(bmp);
        DeleteDC(dc);
        ReleaseDC(null_mut(), screen);
        (ok != 0 && lines == r.h).then_some((r, px))
    }
}

/// Media móvil sobre una fila o columna, repitiendo los extremos.
fn blur(v: &mut [[f32; 3]], start: usize, step: usize, n: usize, radius: usize, tmp: &mut Vec<[f32; 3]>) {
    tmp.clear();
    tmp.extend((0..n).map(|i| v[start + i * step]));
    let at = |i: isize| tmp[i.clamp(0, n as isize - 1) as usize];
    let r = radius as isize;
    let mut sum = [0.0f32; 3];
    for i in -r..=r { for c in 0..3 { sum[c] += at(i)[c] } }
    for i in 0..n as isize {
        v[start + i as usize * step] = sum.map(|s| s / (2 * r + 1) as f32);
        for c in 0..3 { sum[c] += at(i + r + 1)[c] - at(i - r)[c] }
    }
}

fn glass(px: &[u32], o: Rect, b: Rect, tint: f32) -> Vec<u32> {
    let (w, h) = (b.w as usize, b.h as usize);
    // Se toma también lo de debajo: los bordes curvan la imagen como una lente.
    let tall = h * 3;
    let mut v: Vec<[f32; 3]> = (0..tall * w).map(|i| {
        let x = (b.x - o.x + (i % w) as i32).clamp(0, o.w - 1);
        let y = (b.y - o.y + (i / w) as i32).clamp(0, o.h - 1);
        let p = px[(y * o.w + x) as usize];
        [p & 255, p >> 8 & 255, p >> 16 & 255].map(|c| c as f32)
    }).collect();
    let (mut tmp, radius) = (vec![], (h / 4).max(2));
    for _ in 0..3 {
        for y in 0..tall { blur(&mut v, y * w, 1, w, radius, &mut tmp) }
        for x in 0..w { blur(&mut v, x, w, tall, radius, &mut tmp) }
    }
    let luma = |p: [f32; 3]| p[0] * 0.11 + p[1] * 0.59 + p[2] * 0.3;
    // Donde el fondo es claro se oscurece más, para que el texto se siga leyendo.
    const BRIGHT: f32 = 72.0;
    let mut out = Vec::with_capacity(w * h);
    for y in 0..h {
        let t = y as f32 / (h - 1).max(1) as f32;
        let sy = ((t + t.powi(4) * 1.6) * (h - 1) as f32) as usize;
        let shine = (1.0 - t * 2.0).max(0.0) * 0.07 + if y == 0 { 0.16 } else { 0.0 } + if y == h - 1 { 0.14 } else { 0.0 };
        let shine = shine * (1.0 - tint).min(0.6) / 0.6;
        for x in 0..w {
            let p = v[sy.min(tall - 1) * w + x];
            let l = luma(p);
            let after = l * (1.0 - tint) + luma(DARK) * tint;
            let dim = if after > BRIGHT { BRIGHT * (after / BRIGHT).powf(0.25) / after } else { 1.0 };
            let c: [u32; 3] = std::array::from_fn(|i| {
                let vivid = (l + (p[i] - l) * 1.5).clamp(0.0, 255.0);
                let c = (vivid + (DARK[i] - vivid) * tint) * dim;
                (c + (255.0 - c) * shine).round() as u32
            });
            out.push(c[0] | c[1] << 8 | c[2] << 16);
        }
    }
    out
}

/// Cristal para un panel grande: se desenfoca en pequeño y se amplía, que da lo mismo y es mucho más rápido.
pub fn panel(px: &[u32], w: usize, h: usize) -> Vec<u32> {
    const K: usize = 6;
    const BRIGHT: f32 = 62.0;
    let (sw, sh) = (w.div_ceil(K), h.div_ceil(K));
    let mut v: Vec<[f32; 3]> = (0..sw * sh).map(|i| {
        let (x0, y0) = (i % sw * K, i / sw * K);
        let (mut c, mut n) = ([0.0f32; 3], 0.0);
        for y in y0..(y0 + K).min(h) {
            for x in x0..(x0 + K).min(w) {
                let p = px[y * w + x];
                for (j, c) in c.iter_mut().enumerate() { *c += (p >> (j * 8) & 255) as f32 }
                n += 1.0;
            }
        }
        c.map(|c| c / n)
    }).collect();
    let mut tmp = vec![];
    for _ in 0..3 {
        for y in 0..sh { blur(&mut v, y * sw, 1, sw, 4, &mut tmp) }
        for x in 0..sw { blur(&mut v, x, sw, sh, 4, &mut tmp) }
    }
    let tint = 0.4 + 0.6 * TINT.load(Relaxed) as f32 / 255.0;
    let luma = |p: [f32; 3]| p[0] * 0.11 + p[1] * 0.59 + p[2] * 0.3;
    for p in &mut v {
        let l = luma(*p);
        for c in 0..3 { let vivid = (l + (p[c] - l) * 1.6).clamp(0.0, 255.0); p[c] = vivid + (DARK[c] - vivid) * tint }
        let after = luma(*p).max(1.0);
        if after > BRIGHT { for c in p.iter_mut() { *c *= BRIGHT * (after / BRIGHT).powf(0.25) / after } }
    }
    let mut out = Vec::with_capacity(w * h);
    for y in 0..h {
        let fy = ((y as f32 + 0.5) / K as f32 - 0.5).clamp(0.0, (sh - 1) as f32);
        let (y0, ty) = (fy as usize, fy.fract());
        let y1 = (y0 + 1).min(sh - 1);
        // Luz que cae desde arriba.
        let shine = (1.0 - y as f32 / h as f32 * 2.5).max(0.0).powi(2) * 0.07;
        for x in 0..w {
            let fx = ((x as f32 + 0.5) / K as f32 - 0.5).clamp(0.0, (sw - 1) as f32);
            let (x0, tx) = (fx as usize, fx.fract());
            let x1 = (x0 + 1).min(sw - 1);
            let mut o = 0;
            for j in 0..3 {
                let a = v[y0 * sw + x0][j] * (1.0 - tx) + v[y0 * sw + x1][j] * tx;
                let b = v[y1 * sw + x0][j] * (1.0 - tx) + v[y1 * sw + x1][j] * tx;
                let c = a * (1.0 - ty) + b * ty;
                // Un punto de ruido evita las bandas en los degradados suaves.
                let noise = ((x * 73 ^ y * 151 ^ j * 31) & 7) as f32 / 8.0;
                o |= ((c + (255.0 - c) * shine + noise).clamp(0.0, 255.0) as u32) << (j * 8);
            }
            out.push(o);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    const O: Rect = Rect { x: 0, y: 0, w: 200, h: 100 };
    const B: Rect = Rect { x: 0, y: 0, w: 200, h: 26 };
    #[test] fn solid_and_readable() {
        assert!(glass(&vec![0xFFFFFF; 20000], O, B, 1.0).iter().all(|p| *p == 0x16161E));
        let white = glass(&vec![0xFFFFFF; 20000], O, B, 0.2);
        assert!(white[13 * 200 + 5] & 255 < 110, "{:x}", white[13 * 200 + 5]);
    }
    /// Vista previa con el fondo real: cargo test -- --ignored glass_preview
    #[test] #[ignore] fn glass_preview() {
        let (o, px) = desktop().unwrap();
        let b = Rect { h: 26, ..o };
        let g = glass(&px, o, b, TINT.load(Relaxed) as f32 / 255.0);
        let all: Vec<u32> = px[..(o.w * 60) as usize].iter().copied().chain(g).collect();
        let h = all.len() as i32 / o.w;
        let mut f = b"BM".to_vec();
        for n in [54 + all.len() as i32 * 4, 0, 54, 40, o.w, -h, 1 | 32 << 16, 0, 0, 0, 0, 0, 0] { f.extend(n.to_le_bytes()) }
        for p in all { f.extend(p.to_le_bytes()) }
        std::fs::write(std::env::var("GLASS_OUT").unwrap(), f).unwrap();
    }
}
