//! Catálogo de aplicaciones instaladas (las del menú Inicio), con iconos, uso y búsqueda.
use crate::{domain::config, platform::win, ui::launcher};
use std::{collections::HashMap, mem::{size_of, zeroed}, ptr::null_mut, sync::{atomic::{AtomicBool, Ordering::Relaxed}, Arc, Mutex}, time::{Duration, Instant}};
use windows::{core::{Interface, HSTRING}, Win32::{Foundation::SIZE, System::Com::*, UI::Shell::*}};
use windows_sys::Win32::Graphics::Gdi::*;

/// Lado con el que se guardan los iconos; al dibujar se reducen a lo que haga falta.
const ICON: i32 = 64;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind { App, Tool, Doc }
/// Píxeles BGRA con el alfa ya multiplicado.
pub struct Icon { pub n: usize, pub px: Vec<u32> }
#[derive(Clone)]
pub struct App { pub id: String, pub name: String, pub key: String, pub kind: Kind, pub icon: Option<Arc<Icon>> }

static APPS: Mutex<Vec<App>> = Mutex::new(vec![]);
static USES: Mutex<Vec<(String, f32)>> = Mutex::new(vec![]);
static LOADED: Mutex<Option<Instant>> = Mutex::new(None);
static BUSY: AtomicBool = AtomicBool::new(false);

pub fn all() -> Vec<App> { APPS.lock().map(|a| a.clone()).unwrap_or_default() }
pub fn uses() -> Vec<(String, f32)> { USES.lock().map(|u| u.clone()).unwrap_or_default() }
fn uses_file() -> std::path::PathBuf { config::dir().join("frecuentes.txt") }

/// Lee el catálogo en segundo plano, si no se leyó hace poco.
pub fn refresh() {
    if LOADED.lock().is_ok_and(|l| l.is_some_and(|t| t.elapsed() < Duration::from_secs(60))) || BUSY.swap(true, Relaxed) { return }
    std::thread::spawn(|| {
        if let Ok(mut u) = USES.lock() {
            if u.is_empty() {
                *u = std::fs::read_to_string(uses_file()).unwrap_or_default().lines().filter_map(|l| { let (n, id) = l.split_once('\t')?; Some((id.to_string(), n.parse().ok()?)) }).collect();
            }
        }
        unsafe { let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED); }
        if let Err(e) = unsafe { load() } { win::log(format!("no pude leer las aplicaciones: {e}")) }
        unsafe { CoUninitialize() }
        if let Ok(mut l) = LOADED.lock() { *l = Some(Instant::now()) }
        BUSY.store(false, Relaxed);
    });
}

pub unsafe fn load() -> windows::core::Result<()> {
    let folder: IShellItem = SHCreateItemFromParsingName(&HSTRING::from("shell:AppsFolder"), None)?;
    let list: IEnumShellItems = folder.BindToHandler(None, &BHID_EnumItems)?;
    let old: HashMap<String, Arc<Icon>> = all().into_iter().filter_map(|a| Some((a.id, a.icon?))).collect();
    let text = |i: &IShellItem, k: SIGDN| -> windows::core::Result<String> {
        let p = i.GetDisplayName(k)?;
        let s = p.to_string().unwrap_or_default();
        CoTaskMemFree(Some(p.0 as *const _));
        Ok(s)
    };
    let mut v: Vec<(App, IShellItem)> = vec![];
    loop {
        let mut one = [None];
        let mut n = 0;
        if list.Next(&mut one, Some(&mut n)).is_err() || n == 0 { break }
        let Some(item) = one[0].take() else { break };
        let (Ok(name), Ok(id)) = (text(&item, SIGDN_NORMALDISPLAY), text(&item, SIGDN_PARENTRELATIVEPARSING)) else { continue };
        v.push((App { kind: kind(&name, &id), key: plain(&name), icon: old.get(&id).cloned(), name, id }, item));
    }
    v.sort_by(|a, b| (a.0.kind as u8, &a.0.key).cmp(&(b.0.kind as u8, &b.0.key)));
    let publish = |v: &[(App, IShellItem)]| {
        if let Ok(mut a) = APPS.lock() { *a = v.iter().map(|x| x.0.clone()).collect() }
        launcher::changed();
    };
    publish(&v);
    let mut fresh = 0;
    for i in 0..v.len() {
        if v[i].0.icon.is_some() { continue }
        v[i].0.icon = image(&v[i].1).ok().flatten().map(Arc::new);
        fresh += 1;
        if fresh % 16 == 0 { publish(&v) }
    }
    if fresh > 0 { publish(&v) }
    Ok(())
}

unsafe fn image(item: &IShellItem) -> windows::core::Result<Option<Icon>> {
    let bmp = item.cast::<IShellItemImageFactory>()?.GetImage(SIZE { cx: ICON, cy: ICON }, SIIGBF_ICONONLY)?.0 as HBITMAP;
    let mut b: BITMAP = zeroed();
    GetObjectW(bmp, size_of::<BITMAP>() as i32, &mut b as *mut _ as *mut _);
    let n = b.bmWidth;
    let mut icon = None;
    if n > 0 && n == b.bmHeight {
        let mut bi: BITMAPINFO = zeroed();
        bi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
        bi.bmiHeader.biWidth = n;
        bi.bmiHeader.biHeight = -n;
        bi.bmiHeader.biPlanes = 1;
        bi.bmiHeader.biBitCount = 32;
        let mut px = vec![0u32; (n * n) as usize];
        let dc = GetDC(null_mut());
        GetDIBits(dc, bmp, 0, n as u32, px.as_mut_ptr() as *mut _, &mut bi, DIB_RGB_COLORS);
        ReleaseDC(null_mut(), dc);
        if px.iter().all(|p| p >> 24 == 0) { for p in &mut px { *p |= 0xFF00_0000 } }
        icon = Some(Icon { n: n as usize, px });
    }
    DeleteObject(bmp);
    Ok(icon)
}

/// En el panel solo se muestran programas; manuales, webs y desinstaladores salen al buscarlos.
fn kind(name: &str, id: &str) -> Kind {
    let (n, i) = (plain(name), id.to_lowercase());
    let file = i.rsplit('\\').next().unwrap_or("");
    if i.starts_with("http") || n.starts_with("uninstall") || n.starts_with("desinstalar") || file.starts_with("unins") || n.contains(" docs") || n.contains("documentation") { return Kind::Doc }
    if i.contains('\\') && !i.contains('!') && !["exe", "msc", "bat", "cmd", "cpl", "lnk"].iter().any(|x| file.rsplit_once('.').is_some_and(|f| f.1 == *x)) { return Kind::Doc }
    // Carpetas System32, SysWOW64 y Windows.
    if ["{1ac14e77", "{d65231b0", "{f38bf404"].iter().any(|p| i.starts_with(p)) { Kind::Tool } else { Kind::App }
}

/// Minúsculas y sin acentos.
pub fn plain(s: &str) -> String {
    s.to_lowercase().chars().map(|c| match c {
        'á' | 'à' | 'ä' | 'â' | 'ã' => 'a', 'é' | 'è' | 'ë' | 'ê' => 'e', 'í' | 'ì' | 'ï' | 'î' => 'i',
        'ó' | 'ò' | 'ö' | 'ô' | 'õ' => 'o', 'ú' | 'ù' | 'ü' | 'û' => 'u', 'ñ' => 'n', 'ç' => 'c', c => c,
    }).collect()
}

/// Cuánto encaja una palabra buscada en un nombre ya normalizado.
fn fit(key: &str, q: &str) -> Option<i32> {
    let words = || key.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty());
    let initials: String = words().filter_map(|w| w.chars().next()).collect();
    Some(if key == q { 1000 } else if key.starts_with(q) { 800 } else if words().any(|w| w.starts_with(q)) { 600 }
        else if q.len() > 1 && initials.starts_with(q) { 500 } else if key.contains(q) { 300 }
        else {
            // Letras sueltas en orden, empezando por el principio de una palabra: "vstdio" -> "visual studio".
            if q.chars().count() < 3 { return None }
            let start = key.char_indices().find(|(i, c)| Some(*c) == q.chars().next() && (*i == 0 || !key[..*i].ends_with(|p: char| p.is_alphanumeric())))?.0;
            let mut rest = key[start..].chars();
            if !q.chars().all(|c| rest.any(|k| k == c)) { return None }
            100
        })
}
/// Posiciones de `apps` que encajan con la búsqueda, la mejor primero.
pub fn search(apps: &[App], uses: &[(String, f32)], q: &str) -> Vec<usize> {
    let q = plain(q.trim());
    let words: Vec<&str> = q.split_whitespace().collect();
    let mut v: Vec<(i32, usize)> = apps.iter().enumerate().filter_map(|(i, a)| {
        let each = || words.iter().map(|w| fit(&a.key, w)).sum::<Option<i32>>().map(|s| s / words.len().max(1) as i32);
        let mut s = fit(&a.key, &q).or_else(each)?;
        s += match a.kind { Kind::App => 0, Kind::Tool => -60, Kind::Doc => -450 };
        s += uses.iter().find(|u| u.0 == a.id).map_or(0, |u| (u.1 * 40.0).min(240.0) as i32);
        Some((s * 8 - a.key.len() as i32, i))
    }).collect();
    v.sort_by_key(|x| (-x.0, x.1));
    v.into_iter().map(|x| x.1).collect()
}
/// Las más usadas, dando más peso a lo reciente.
pub fn frequent(apps: &[App], uses: &[(String, f32)], n: usize) -> Vec<usize> {
    let mut u: Vec<_> = uses.iter().filter_map(|(id, s)| Some((*s, apps.iter().position(|a| a.id == *id)?))).collect();
    u.sort_by(|a, b| b.0.total_cmp(&a.0));
    u.into_iter().take(n).map(|x| x.1).collect()
}

pub fn launch(a: &App, admin: bool) {
    if let Ok(mut u) = USES.lock() {
        for x in u.iter_mut() { x.1 *= 0.95 }
        match u.iter_mut().find(|x| x.0 == a.id) { Some(x) => x.1 += 1.0, None => u.push((a.id.clone(), 1.0)) }
        u.retain(|x| x.1 > 0.05);
        let t: String = u.iter().map(|(id, n)| format!("{n:.3}\t{id}\n")).collect();
        if let Err(e) = std::fs::write(uses_file(), t) { win::log(format!("no pude guardar las frecuentes: {e}")) }
    }
    win::open(if admin { "runas" } else { "open" }, &format!("shell:AppsFolder\\{}", a.id), &a.name);
}

#[cfg(test)]
mod tests {
    use super::*;
    fn app(name: &str, id: &str) -> App { App { id: id.into(), name: name.into(), key: plain(name), kind: kind(name, id), icon: None } }
    #[test] fn kinds() {
        for (n, i, k) in [("Brave", "Brave", Kind::App), ("Calculadora", "Microsoft.WindowsCalculator_8wekyb3d8bbwe!App", Kind::App),
            ("Ample Bass", "http://www.amplesound.net/", Kind::Doc), ("Diva User Guide", "C:\\u-he\\Diva user guide.pdf", Kind::Doc),
            ("Desinstalar Telegram", "C:\\T\\unins000.exe", Kind::Doc), ("configs", "C:\\Users\\x\\Ample Sound", Kind::Doc),
            ("Lupa", "{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\\magnify.exe", Kind::Tool), ("FL Studio 2025", "{6D809377}\\Image-Line\\FL64.exe", Kind::App)] { assert_eq!(kind(n, i), k, "{n}") }
    }
    #[test] fn ranking() {
        let v = [app("Diva User Guide", "C:\\a.pdf"), app("Visual Studio Installer", "vs"), app("Explorador de archivos", "e"), app("Cámara", "c"), app("Calculadora", "k"), app("FL Studio 2025", "fl"), app("Terminal", "t")];
        let top = |q: &str| search(&v, &[], q).first().map(|i| v[*i].name.clone()).unwrap_or_default();
        for (q, n) in [("cam", "Cámara"), ("CÁM", "Cámara"), ("studio", "FL Studio 2025"), ("vsi", "Visual Studio Installer"), ("archivos", "Explorador de archivos"),
            ("vstudio", "Visual Studio Installer"), ("diva", "Diva User Guide"), ("archivos explorador", "Explorador de archivos"), ("xyz", "")] { assert_eq!(top(q), n, "{q}") }
        assert_eq!(v[search(&v, &[("k".into(), 5.0)], "ca")[0]].name, "Calculadora");
        assert_eq!(v[search(&v, &[], "ca")[0]].name, "Cámara");
    }
}
