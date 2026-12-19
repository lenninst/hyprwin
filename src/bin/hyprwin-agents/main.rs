//! hyprwin-agents: panel de terminal con las sesiones de Claude Code y su consumo,
//! al estilo de los paneles TUI de Omarchy. Se abre con `$mainMod CTRL, I`.
//!
//! Solo lee ~/.claude; nunca escribe ahí. El coste es el equivalente en precios de la
//! API (si usas un plan de suscripción, no es lo que pagas, pero sirve para comparar).
mod clock;
mod data;
mod price;
mod host;
mod term;

use data::{Call, Session, Store, Usage};
use std::collections::HashMap;
use std::fmt::Write as _;
use std::time::{Duration, Instant};
use term::{Key, Term};

/// Color 0xRRGGBB.
type Color = u32;
const FG: Color = 0xe4e8fb;
const DIM: Color = 0x6b7194;
const LAV: Color = 0xb4befe;
const GREEN: Color = 0x9ece6a;
const YELLOW: Color = 0xe0af68;
const LINE: Color = 0x2f3349;

const SPIN: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

struct App {
    store: Store,
    sessions: Vec<Session>,
    sel: usize,
    top: usize,
    tab: usize,
    off: i64,
    tick: usize,
    note: Option<(String, Instant)>,
}

// ---- utilidades de texto ----

fn width(s: &str) -> usize { s.chars().count() }

/// Corta a `w` columnas (con "…") y rellena con espacios.
fn fit(s: &str, w: usize) -> String {
    let s: String = s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    if width(&s) > w {
        if w == 0 { return String::new() }
        let mut t: String = s.chars().take(w - 1).collect();
        t.push('…');
        t
    } else {
        format!("{s}{}", " ".repeat(w - width(&s)))
    }
}

fn rfit(s: &str, w: usize) -> String { if width(s) >= w { fit(s, w) } else { format!("{}{s}", " ".repeat(w - width(s))) } }

fn tok(n: u64) -> String {
    match n {
        n if n < 1_000 => n.to_string(),
        n if n < 1_000_000 => format!("{:.1} K", n as f64 / 1e3),
        n if n < 1_000_000_000 => format!("{:.2} M", n as f64 / 1e6),
        n => format!("{:.2} B", n as f64 / 1e9),
    }
}

fn usd(x: f64) -> String {
    // Ojo: sumar una lista vacía de f64 da -0.0.
    if x <= 0.0 { "$0.00".into() } else if x < 0.005 { "<$0.01".into() } else { format!("${x:.2}") }
}

fn hhmm(t: i64, off: i64) -> String {
    let s = (t + off).rem_euclid(86400);
    let (m, d) = clock::month_day(clock::day(t, off));
    format!("{d:02}/{m:02} {:02}:{:02}", s / 3600, s % 3600 / 60)
}

// ---- dibujo ----

struct Frame { buf: String, w: usize, h: usize }

impl Frame {
    fn put(&mut self, x: usize, y: usize, c: Color, bold: bool, s: &str) {
        if y >= self.h || x >= self.w { return }
        let s = fit(s, width(s).min(self.w - x));
        let _ = write!(self.buf, "\x1b[{};{}H\x1b[{}38;2;{};{};{}m{s}\x1b[0m", y + 1, x + 1, if bold { "1;" } else { "" }, c >> 16, (c >> 8) & 255, c & 255);
    }
    fn rule(&mut self, y: usize) { let w = self.w; self.put(0, y, LINE, false, &"─".repeat(w)) }
}

struct Totals { usage: Usage, cost: f64, calls: usize }

fn totals<'a>(calls: impl Iterator<Item = &'a Call>) -> Totals {
    let mut t = Totals { usage: Usage::default(), cost: 0.0, calls: 0 };
    for c in calls { t.usage.add(&c.usage); t.cost += c.cost.unwrap_or(0.0); t.calls += 1 }
    t
}

impl App {
    fn all(&self) -> impl Iterator<Item = &Call> { self.sessions.iter().flat_map(|s| s.calls.iter()) }

    fn reload(&mut self) {
        let id = self.sessions.get(self.sel).map(|s| s.id.clone());
        self.sessions = self.store.load();
        // Mantener seleccionada la misma sesión aunque cambie el orden.
        if let Some(i) = id.and_then(|id| self.sessions.iter().position(|s| s.id == id)) { self.sel = i }
        self.sel = self.sel.min(self.sessions.len().saturating_sub(1));
    }

    fn status(&self, s: &Session) -> (String, Color) {
        match &s.live {
            None => ("  cerrada".into(), DIM),
            Some(l) => match l.status.as_str() {
                "busy" => (format!("{} trabajando", SPIN[self.tick % SPIN.len()]), GREEN),
                "waiting" if l.waiting.as_deref().is_some_and(|w| w.contains("permission")) => ("◆ pide permiso".into(), YELLOW),
                "waiting" => ("◆ te espera".into(), YELLOW),
                _ => ("○ en pausa".into(), LAV),
            },
        }
    }

    fn draw(&mut self, t: &Term) {
        let (w, h) = t.size();
        // Actualización sincronizada: la terminal muestra el cuadro entero de una vez.
        let mut f = Frame { buf: "\x1b[?2026h\x1b[2J".into(), w, h };
        if f.w < 40 || f.h < 12 {
            f.put(1, 0, YELLOW, false, "Ventana demasiado pequeña");
        } else {
            self.header(&mut f);
            if self.tab == 0 { self.list(&mut f) } else { self.usage(&mut f) }
            self.footer(&mut f);
        }
        f.buf += "\x1b[?2026l";
        t.raw(&f.buf);
    }

    fn header(&self, f: &mut Frame) {
        let now = clock::now();
        let today = clock::day(now, self.off);
        let five = totals(self.all().filter(|c| c.ts >= now - 5 * 3600)).cost;
        let day = totals(self.all().filter(|c| clock::day(c.ts, self.off) == today)).cost;
        let week = totals(self.all().filter(|c| clock::day(c.ts, self.off) > today - 7)).cost;
        f.put(1, 0, LAV, true, "■ Agentes");
        let open = self.sessions.iter().filter(|s| s.live.is_some()).count();
        let busy = self.sessions.iter().filter(|s| s.live.as_ref().is_some_and(|l| l.status == "busy")).count();
        f.put(12, 0, DIM, false, &format!("{open} abiertas · {busy} trabajando"));
        let right = format!("5 h {}  ·  hoy {}  ·  7 días {}", usd(five), usd(day), usd(week));
        let x = f.w.saturating_sub(width(&right) + 1);
        f.put(x, 0, FG, false, &right);
        let tabs = [" Sesiones ", " Consumo "];
        let mut x = 1;
        for (i, t) in tabs.iter().enumerate() {
            if i == self.tab { f.put(x, 1, LAV, true, &format!("▌{t}")) } else { f.put(x, 1, DIM, false, &format!(" {t}")) }
            x += width(t) + 2;
        }
        f.rule(2);
    }

    fn footer(&self, f: &mut Frame) {
        let y = f.h - 1;
        match &self.note {
            Some((n, t)) if t.elapsed() < Duration::from_secs(3) => f.put(1, y, YELLOW, false, n),
            _ => f.put(1, y, DIM, false, "↑↓ elegir · Enter ir a la ventana · e carpeta · Tab vista · r recargar · q salir"),
        }
    }

    fn list(&mut self, f: &mut Frame) {
        let detail = 8;
        let rows = f.h.saturating_sub(4 + detail + 1).max(1);
        if self.sel < self.top { self.top = self.sel }
        if self.sel >= self.top + rows { self.top = self.sel + 1 - rows }
        let wide = f.w >= 100;
        let (st, proj, model, ago, tk, cost) = (15, if wide { 16 } else { 0 }, if wide { 11 } else { 0 }, 11, 10, 10);
        let title = f.w.saturating_sub(st + proj + model + ago + tk + cost + 4).max(8);
        let mut head = format!(" {}{}", fit("estado", st), fit("sesión", title));
        if wide { head += &fit("proyecto", proj); head += &fit("modelo", model) }
        head += &format!("{}{}{}", rfit("actividad", ago), rfit("tokens", tk), rfit("coste", cost));
        f.put(0, 3, DIM, false, &head);
        if self.sessions.is_empty() { f.put(2, 5, DIM, false, "No hay sesiones en ~/.claude/projects"); }
        let now = clock::now();
        for (row, (i, s)) in self.sessions.iter().enumerate().skip(self.top).take(rows).enumerate() {
            let y = 4 + row;
            let sel = i == self.sel;
            let (label, c) = self.status(s);
            let base = if s.live.is_some() { FG } else { DIM };
            f.put(0, y, LAV, true, if sel { "▌" } else { " " });
            f.put(1, y, c, false, &fit(&label, st));
            let mut x = 1 + st;
            f.put(x, y, if sel { LAV } else { base }, sel, &fit(&s.title, title - 1));
            x += title;
            if wide {
                f.put(x, y, DIM, false, &fit(&s.project(), proj - 1)); x += proj;
                f.put(x, y, DIM, false, &fit(&s.model().map(price::short).unwrap_or_default(), model)); x += model;
            }
            f.put(x, y, DIM, false, &rfit(&clock::ago(now - s.last), ago)); x += ago;
            f.put(x, y, base, false, &rfit(&tok(s.usage().total()), tk)); x += tk;
            f.put(x, y, base, false, &rfit(&usd(s.cost()), cost));
        }
        let y0 = f.h - 1 - detail;
        f.rule(y0);
        if let Some(s) = self.sessions.get(self.sel) { self.detail(f, s, y0 + 1) }
    }

    fn detail(&self, f: &mut Frame, s: &Session, y: usize) {
        let u = s.usage();
        let (label, c) = self.status(s);
        f.put(1, y, LAV, true, &s.title);
        f.put(1, y + 1, c, false, label.trim());
        let pid = s.live.as_ref().map(|l| format!(" · pid {}", l.pid)).unwrap_or_default();
        f.put(16, y + 1, DIM, false, &format!("{} · id {}{pid}", s.cwd, &s.id[..8.min(s.id.len())]));
        f.put(1, y + 2, DIM, false, &format!("inicio {} · última actividad {} · {} respuestas",
            hhmm(s.first, self.off), hhmm(s.last, self.off), s.calls.len()));
        f.put(1, y + 3, FG, false, &format!("entrada {} · salida {} · caché leída {} · caché escrita {}",
            tok(u.input), tok(u.output), tok(u.read), tok(u.write5m + u.write1h)));
        let mut by: HashMap<&str, f64> = HashMap::new();
        for c in &s.calls { *by.entry(&c.model).or_default() += c.cost.unwrap_or(0.0) }
        let mut by: Vec<_> = by.into_iter().collect();
        by.sort_by(|a, b| b.1.total_cmp(&a.1));
        let models: Vec<String> = by.iter().map(|(m, c)| format!("{} {}", price::short(m), usd(*c))).collect();
        f.put(1, y + 4, FG, false, &format!("coste API {}   {}", usd(s.cost()), models.join(" · ")));
        if let Some(p) = &s.prompt { f.put(1, y + 5, DIM, false, &format!("último mensaje: {p}")) }
    }

    fn usage(&self, f: &mut Frame) {
        let now = clock::now();
        let today = clock::day(now, self.off);
        let d = |c: &&Call| clock::day(c.ts, self.off);
        let periods: [(&str, Totals); 5] = [
            ("Últimas 5 h", totals(self.all().filter(|c| c.ts >= now - 5 * 3600))),
            ("Hoy", totals(self.all().filter(|c| d(c) == today))),
            ("7 días", totals(self.all().filter(|c| d(c) > today - 7))),
            ("30 días", totals(self.all().filter(|c| d(c) > today - 30))),
            ("Todo", totals(self.all())),
        ];
        let cols = [12usize, 12, 11, 11, 14, 16, 12];
        let names = ["", "respuestas", "entrada", "salida", "caché leída", "caché escrita", "coste API"];
        let row = |v: [String; 7]| v.iter().zip(cols).enumerate().map(|(i, (s, w))| if i == 0 { fit(s, w) } else { rfit(s, w) }).collect::<String>();
        f.put(1, 3, DIM, false, &row(names.map(String::from)));
        for (i, (name, t)) in periods.iter().enumerate() {
            let u = &t.usage;
            f.put(1, 4 + i, FG, false, &row([name.to_string(), t.calls.to_string(), tok(u.input), tok(u.output), tok(u.read), tok(u.write5m + u.write1h), usd(t.cost)]));
        }
        // Por modelo, últimos 30 días.
        let mut by: HashMap<&str, Totals> = HashMap::new();
        for c in self.all().filter(|c| d(c) > today - 30) {
            let t = by.entry(&c.model).or_insert(Totals { usage: Usage::default(), cost: 0.0, calls: 0 });
            t.usage.add(&c.usage); t.cost += c.cost.unwrap_or(0.0); t.calls += 1;
        }
        let mut by: Vec<_> = by.into_iter().collect();
        by.sort_by(|a, b| b.1.cost.total_cmp(&a.1.cost));
        let mut y = 10;
        f.put(1, y, LAV, true, "Por modelo · 30 días"); y += 1;
        for (m, t) in by.iter().take(5) {
            let u = &t.usage;
            f.put(1, y, FG, false, &row([price::short(m), t.calls.to_string(), tok(u.input), tok(u.output), tok(u.read), tok(u.write5m + u.write1h), usd(t.cost)]));
            y += 1;
        }
        // Gasto diario.
        y += 1;
        let days = f.h.saturating_sub(y + 3).min(14);
        if days < 2 { return }
        f.put(1, y, LAV, true, &format!("Por día · {days} días")); y += 1;
        let cost: Vec<f64> = (0..days as i64).map(|k| self.all().filter(|c| d(c) == today - k).filter_map(|c| c.cost).sum()).collect();
        let max = cost.iter().cloned().fold(0.0, f64::max).max(0.01);
        let bar = f.w.saturating_sub(24).min(60);
        for (k, c) in cost.iter().enumerate() {
            let (m, dd) = clock::month_day(today - k as i64);
            let n = (c / max * bar as f64).round() as usize;
            f.put(1, y + k, DIM, false, &format!("{dd:02}/{m:02}"));
            if *c <= 0.0 { f.put(8, y + k, LINE, false, "·"); continue }
            let n = n.max(1);
            f.put(8, y + k, if k == 0 { LAV } else { GREEN }, false, &"█".repeat(n));
            f.put(9 + n, y + k, FG, false, &usd(*c));
        }
    }

    fn key(&mut self, k: Key) -> bool {
        let n = self.sessions.len();
        match k {
            Key::Char('q') | Key::Esc | Key::Ctrl('c') => return false,
            Key::Up | Key::Char('k') => self.sel = self.sel.saturating_sub(1),
            Key::Down | Key::Char('j') => self.sel = (self.sel + 1).min(n.saturating_sub(1)),
            Key::PageUp => self.sel = self.sel.saturating_sub(10),
            Key::PageDown => self.sel = (self.sel + 10).min(n.saturating_sub(1)),
            Key::Home | Key::Char('g') => self.sel = 0,
            Key::End | Key::Char('G') => self.sel = n.saturating_sub(1),
            Key::Tab | Key::Left | Key::Right | Key::Char('h') | Key::Char('l') => self.tab ^= 1,
            Key::Char('1') => self.tab = 0,
            Key::Char('2') => self.tab = 1,
            Key::Char('r') => { self.store = Store::new(); self.reload(); self.say("Recargado") }
            Key::Enter => if let Some(s) = self.sessions.get(self.sel) {
                let msg = match &s.live {
                    None => "La sesión está cerrada".to_string(),
                    Some(l) => match host::focus(l.pid) {
                        Ok(()) => return true,
                        Err(e) => e,
                    },
                };
                self.say(&msg);
            },
            Key::Char('e') => if let Some(s) = self.sessions.get(self.sel).filter(|s| !s.cwd.is_empty()) {
                let _ = std::process::Command::new("explorer.exe").arg(&s.cwd).spawn();
            },
            _ => {}
        }
        true
    }

    fn say(&mut self, s: &str) { self.note = Some((s.into(), Instant::now())) }
}

fn main() {
    let mut app = App { store: Store::new(), sessions: vec![], sel: 0, top: 0, tab: 0, off: clock::offset(), tick: 0, note: None };
    app.reload();
    let t = Term::open("Agentes");
    let mut last = Instant::now();
    loop {
        app.draw(&t);
        // Vaciar las teclas pendientes antes de volver a dibujar.
        let mut wait = 120;
        while let Some(ev) = t.poll(wait) {
            if let Some(k) = ev { if !app.key(k) { return } }
            wait = 0;
        }
        app.tick += 1;
        if last.elapsed() >= Duration::from_secs(2) { app.reload(); last = Instant::now() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formatos() {
        assert_eq!(usd(-0.0), "$0.00");
        assert_eq!(usd(0.001), "<$0.01");
        assert_eq!(usd(14.159), "$14.16");
        assert_eq!(tok(1_530_000), "1.53 M");
        assert_eq!(fit("abcdef", 4), "abc…");
        assert_eq!(rfit("ab", 4), "  ab");
    }
}
