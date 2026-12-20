//! Parser con la sintaxis de hyprland.conf (bind, bindd, binde, $variables...).
use super::tree::Style;
use std::{collections::HashMap, path::PathBuf};

pub const DEFAULT: &str = include_str!("../../hyprwin.conf");
pub const SUPER: u8 = 1;
pub const CTRL: u8 = 2;
pub const SHIFT: u8 = 4;
pub const ALT: u8 = 8;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Key { Vk(u16), Scan(u32), WheelDown, WheelUp, Mouse(u16) }

#[derive(Clone, Debug)]
pub struct Bind { pub mods: u8, pub key: Key, pub repeat: bool, pub desc: String, pub cmd: String, pub arg: String, pub label: String }

#[derive(Clone, Debug)]
pub struct Rule { pub action: String, pub field: String, pub value: String }

#[derive(Clone, Debug)]
pub struct Config {
    pub gaps_in: i32, pub gaps_out: i32, pub active: u32, pub inactive: u32,
    pub follow_mouse: bool, pub title_bars: bool, pub launcher: bool, pub bar: bool, pub bar_font: i32, pub bar_face: String, pub bar_weight: i32, pub bar_icon: i32, pub bar_tray: i32, pub bar_tint: u8, pub opacity: u8,
    /// Estilo con el que empiezan los workspaces.
    pub default_style: Style,
    pub binds: Vec<Bind>, pub rules: Vec<Rule>, pub exec_once: Vec<String>, pub errors: Vec<String>,
}

pub fn dir() -> PathBuf {
    std::env::var_os("HYPRWIN_DIR").map(PathBuf::from).unwrap_or_else(||
        PathBuf::from(std::env::var_os("USERPROFILE").unwrap_or_default()).join(".config").join("hyprwin"))
}
pub fn path() -> PathBuf { dir().join("hyprwin.conf") }

pub fn load() -> Config {
    let _ = std::fs::create_dir_all(dir());
    if !path().exists() { let _ = std::fs::write(path(), DEFAULT); }
    match std::fs::read_to_string(path()) {
        Ok(t) => parse(&t),
        Err(e) => { let mut c = parse(DEFAULT); c.errors.push(format!("no pude leer la configuración: {e}")); c }
    }
}

const COMMANDS: &[&str] = &["killactive", "togglefloating", "fullscreen", "togglesplit", "popwindow",
    "movefocus", "swapwindow", "workspace", "movetoworkspace", "movetoworkspacesilent", "togglespecialworkspace",
    "movecurrentworkspacetomonitor", "cyclenext", "focusmonitor", "resizeactive", "togglegroup", "moveoutofgroup",
    "moveintogroup", "changegroupactive", "togglegaps", "toggletransparency", "togglebar", "exec", "browser", "webapp",
    "launchorfocus", "sendshortcut", "lock", "sysmenu", "keybindings", "editconfig", "reload", "exit",
    "notifytime", "notifybattery", "windowstyle", "minimize", "launcher", "toggletitlebars", "movewindow", "resizewindow", "dumpbar",
    "movewindowtomonitor", "focuswindow"];

pub fn parse_mods(s: &str) -> Result<u8, String> {
    s.split(|c: char| c.is_whitespace() || c == '+' || c == '_').filter(|x| !x.is_empty()).try_fold(0, |m, x| {
        Ok(m | match x.to_uppercase().as_str() {
            "SUPER" | "WIN" | "MOD4" => SUPER,
            "CTRL" | "CONTROL" => CTRL,
            "SHIFT" => SHIFT,
            "ALT" => ALT,
            _ => return Err(format!("modificador desconocido '{x}'")),
        })
    })
}

pub fn parse_key(s: &str) -> Option<Key> {
    let u = s.trim().to_uppercase();
    // Los code:N de Hyprland son scancode + 8, así funcionan igual en cualquier distribución de teclado.
    if let Some(n) = u.strip_prefix("CODE:") { return n.parse::<u32>().ok().filter(|n| *n > 8).map(|n| Key::Scan(n - 8)) }
    if let Some(n) = u.strip_prefix('F').and_then(|n| n.parse::<u16>().ok()) {
        return (1..=24).contains(&n).then(|| Key::Vk(0x6F + n));
    }
    let b = u.as_bytes();
    if b.len() == 1 && b[0].is_ascii_alphanumeric() { return Some(Key::Vk(b[0] as u16)) }
    Some(Key::Vk(match u.as_str() {
        "MOUSE_DOWN" => return Some(Key::WheelDown),
        "MOUSE_UP" => return Some(Key::WheelUp),
        "MOUSE:272" => return Some(Key::Mouse(0)),
        "MOUSE:273" => return Some(Key::Mouse(1)),
        "LEFT" => 0x25, "UP" => 0x26, "RIGHT" => 0x27, "DOWN" => 0x28,
        "RETURN" | "ENTER" => 0x0D, "SPACE" => 0x20, "TAB" => 0x09, "ESCAPE" | "ESC" => 0x1B, "BACKSPACE" => 0x08,
        "DELETE" => 0x2E, "INSERT" => 0x2D, "HOME" => 0x24, "END" => 0x23, "PAGE_UP" => 0x21, "PAGE_DOWN" => 0x22,
        "PRINT" => 0x2C, "COMMA" => 0xBC, "PERIOD" => 0xBE, "MINUS" => 0xBD, "PLUS" | "EQUAL" => 0xBB, "SLASH" => 0xBF,
        "XF86AUDIORAISEVOLUME" => 0xAF, "XF86AUDIOLOWERVOLUME" => 0xAE, "XF86AUDIOMUTE" => 0xAD,
        _ => return None,
    }))
}

/// RRGGBB -> COLORREF (BBGGRR).
fn color(s: &str) -> Option<u32> {
    let v = u32::from_str_radix(s.trim().trim_start_matches('#'), 16).ok().filter(|v| *v <= 0xFFFFFF)?;
    Some((v & 0xFF) << 16 | v & 0xFF00 | v >> 16)
}

fn bind(flags: &str, v: &str) -> Result<Bind, String> {
    let d = flags.contains('d');
    let mut p = v.splitn(if d { 5 } else { 4 }, ',').map(|x| x.trim().to_string());
    let mut next = || p.next().unwrap_or_default();
    let (m, k) = (next(), next());
    let desc = if d { next() } else { String::new() };
    let (mut cmd, mut arg) = (next().to_lowercase(), next());
    if cmd == "layoutmsg" { cmd = std::mem::take(&mut arg) }
    if !COMMANDS.contains(&cmd.as_str()) { return Err(format!("acción desconocida '{cmd}'")) }
    let key = parse_key(&k).ok_or(format!("tecla desconocida '{k}'"))?;
    let shown = match key {
        Key::Scan(n @ 2..=11) => ((n - 1) % 10).to_string(),
        Key::Scan(12) => "(tecla a la derecha del 0)".into(),
        Key::Scan(13) => "(segunda a la derecha del 0)".into(),
        Key::WheelDown => "rueda abajo".into(),
        Key::WheelUp => "rueda arriba".into(),
        Key::Mouse(0) => "clic izquierdo".into(),
        Key::Mouse(_) => "clic derecho".into(),
        _ => k,
    };
    let label = m.split_whitespace().map(String::from).chain([shown]).collect::<Vec<_>>().join(" + ");
    Ok(Bind { mods: parse_mods(&m)?, key, repeat: flags.contains('e'), desc, cmd, arg, label })
}

pub fn parse(text: &str) -> Config {
    let mut c = Config { gaps_in: 5, gaps_out: 10, active: 0xFFCC33, inactive: 0x595959, follow_mouse: true, title_bars: false, launcher: true, bar: true, bar_font: 12, bar_face: "Segoe UI Variable Text".into(), bar_weight: 400, bar_icon: 14, bar_tray: 11, bar_tint: 115, opacity: 230, default_style: Style::Float,
        binds: vec![], rules: vec![], exec_once: vec![], errors: vec![] };
    let mut vars: HashMap<String, String> = HashMap::new();
    for (i, raw) in text.lines().enumerate() {
        // Como en Hyprland: '#' inicia comentario y '##' es un '#' literal.
        let line = raw.trim_start_matches('\u{feff}').replace("##", "\u{1}");
        let line = line.split('#').next().unwrap_or("").replace('\u{1}', "#");
        let line = line.trim();
        if line.is_empty() { continue }
        let Some((k, v)) = line.split_once('=') else { c.errors.push(format!("línea {}: falta '='", i + 1)); continue };
        let (k, mut v) = (k.trim(), v.trim().to_string());
        let mut names: Vec<_> = vars.keys().cloned().collect();
        names.sort_by_key(|n| std::cmp::Reverse(n.len()));
        for n in names { v = v.replace(&n, &vars[&n]) }
        if let Err(e) = option(&mut c, &mut vars, k, &v) { c.errors.push(format!("línea {}: {e}", i + 1)) }
    }
    c
}

fn option(c: &mut Config, vars: &mut HashMap<String, String>, k: &str, v: &str) -> Result<(), String> {
    let bad = || format!("valor no válido para {k}: '{v}'");
    let gap = || v.parse::<i32>().map(|n| n.clamp(0, 200)).map_err(|_| bad());
    match k {
        _ if k.starts_with('$') => { vars.insert(k.into(), v.into()); }
        "unbind" => {
            let (m, key) = v.split_once(',').ok_or_else(bad)?;
            let (m, key) = (parse_mods(m)?, parse_key(key).ok_or_else(bad)?);
            c.binds.retain(|b| b.mods != m || b.key != key);
        }
        _ if k.starts_with("bind") => c.binds.push(bind(&k[4..], v)?),
        "exec-once" => c.exec_once.push(v.into()),
        "windowrule" => {
            let (a, m) = v.split_once(',').ok_or_else(bad)?;
            let (f, x) = m.trim().split_once(':').ok_or_else(bad)?;
            if !["exe", "class", "title"].contains(&f) { return Err(bad()) }
            c.rules.push(Rule { action: a.trim().to_lowercase(), field: f.into(), value: x.trim().to_lowercase() });
        }
        "gaps_in" => c.gaps_in = gap()?,
        "gaps_out" => c.gaps_out = gap()?,
        "active_border" => c.active = color(v).ok_or_else(bad)?,
        "inactive_border" => c.inactive = color(v).ok_or_else(bad)?,
        "follow_mouse" => c.follow_mouse = matches!(v, "1" | "true" | "yes"),
        "default_style" => c.default_style = match v.to_lowercase().as_str() {
            "dwindle" | "tiling" => Style::Dwindle, "grid" => Style::Grid, "float" => Style::Float, _ => return Err(bad()),
        },
        "bar_font_size" => c.bar_font = v.parse::<i32>().map_err(|_| bad())?.clamp(8, 18),
        "bar_icon_size" => c.bar_icon = v.parse::<i32>().map_err(|_| bad())?.clamp(10, 20),
        "bar_tray_size" => c.bar_tray = v.parse::<i32>().map_err(|_| bad())?.clamp(8, 20),
        "bar_opacity" => c.bar_tint = (v.parse::<f32>().map_err(|_| bad())?.clamp(0.0, 1.0) * 255.0) as u8,
        "bar_font" => c.bar_face = v.into(),
        "bar_font_weight" => c.bar_weight = v.parse::<i32>().map_err(|_| bad())?.clamp(100, 900),
        "launcher" => c.launcher = matches!(v, "1" | "true" | "yes"),
        "title_bars" => c.title_bars = matches!(v, "1" | "true" | "yes"),
        "bar" => c.bar = matches!(v, "1" | "true" | "yes"),
        "opacity" => c.opacity = (v.parse::<f32>().map_err(|_| bad())?.clamp(0.2, 1.0) * 255.0) as u8,
        _ => return Err(format!("opción desconocida '{k}'")),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn default_is_valid_and_unique() {
        let c = parse(DEFAULT);
        assert!(c.errors.is_empty(), "{:?}", c.errors);
        assert!(c.binds.len() > 100);
        for (i, a) in c.binds.iter().enumerate() {
            assert!(!c.binds[i + 1..].iter().any(|b| a.mods == b.mods && a.key == b.key), "duplicado {}", a.label);
        }
    }
    #[test] fn default_style() {
        assert_eq!(parse("").default_style, Style::Float);
        assert_eq!(parse("default_style = dwindle").default_style, Style::Dwindle);
        assert_eq!(parse("default_style = grid").default_style, Style::Grid);
        assert_eq!(parse("default_style = otro").errors.len(), 1);
    }
    #[test] fn syntax() {
        let c = parse("$m = SUPER\nbindd = $m SHIFT, code:10, Uno, movetoworkspace, 1 # x\nbind = $m, X, exec, a, b ##c\nbind = $m, X, nada,\nunbind = $m, X");
        assert_eq!(c.binds.len(), 1);
        assert_eq!((c.binds[0].mods, c.binds[0].key), (SUPER | SHIFT, Key::Scan(2)));
        assert_eq!(c.errors.len(), 1);
        assert_eq!(parse("bind = SUPER, X, exec, a, b ##c").binds[0].arg, "a, b #c");
    }
}
