//! Estado del gestor: workspaces, monitores, foco y acciones.
use crate::{apps, audio, bar::{self, Bar}, config::{self, Config}, glass, launcher, input, systray::{self, Click}, tray, tree::*, win, Ev};
use std::{collections::{HashMap, HashSet}, sync::atomic::Ordering::Relaxed, time::{Duration, Instant}};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const SCRATCH: usize = 10;
/// Punto que obliga a dividir (nunca a entrar en un grupo) colocando a la derecha/abajo.
const FORCE_SPLIT: Option<(i32, i32)> = Some((i32::MAX, i32::MAX));

#[derive(Default)]
struct Workspace { tree: Tree, floating: Vec<Win>, full: Option<(Win, bool)>, last: Option<Win>, mon: usize, style: Style }
impl Workspace { fn empty(&self) -> bool { self.tree.first().is_none() && self.floating.is_empty() } }

struct Info {
    /// `auto`: flota solo porque su workspace está en estilo ventanas; `free`: dónde estaba al flotar así.
    auto: bool, free: Option<Rect>,
    ws: usize, floating: bool, pinned: bool, top: bool, alpha: bool,
    orig: Rect, was_zoomed: bool, frect: Option<Rect>, target: Option<Rect>, shown: Instant,
}
struct Drag { win: Win, resize: bool, start: (i32, i32), last: (i32, i32), rect: Rect }
enum Focus { None, Win(Win), Desktop }

pub struct Wm {
    ws: Vec<Workspace>, mons: Vec<win::Mon>, cur_mon: usize, prev: usize, scratch: bool,
    info: HashMap<Win, Info>, hidden: HashMap<Win, Instant>, refused: HashSet<Win>,
    focused: Option<Win>, pending: Focus, want: Option<(Win, u8)>, want_desktop: u8, drag: Option<Drag>, hover: Win,
    gaps: bool, bar_hidden: bool, bar_on: bool, bars: Vec<Bar>, icons: HashMap<Win, isize>, origs: HashMap<Win, (Rect, bool)>, minimized: Vec<Win>,
    /// Área de trabajo que Windows daba a cada monitor (monitor, área) antes de ocultar su barra.
    areas: Vec<(Rect, Rect)>,
    /// Ventanas a las que quitamos el marco, con su estilo original.
    bare: HashMap<Win, u32>, titles: bool, cfg: Config, only_class: Option<String>, pub quit: bool,
}

fn dir(s: &str) -> Option<Dir> {
    Some(match s.trim() { "l" => Dir::L, "r" => Dir::R, "u" => Dir::U, "d" => Dir::D, _ => return None })
}

impl Wm {
    pub fn new() -> Wm {
        let mut wm = Wm {
            ws: (0..=SCRATCH).map(|_| Workspace::default()).collect(), mons: vec![], cur_mon: 0, prev: 0, scratch: false,
            info: HashMap::new(), hidden: HashMap::new(), refused: HashSet::new(), focused: None, pending: Focus::None, want: None, want_desktop: 0,
            drag: None, hover: 0, gaps: true, bar_hidden: false, bar_on: false, bars: vec![], icons: HashMap::new(), origs: HashMap::new(), minimized: vec![], areas: vec![], bare: HashMap::new(), titles: false, cfg: config::load(),
            only_class: std::env::var("HYPRWIN_ONLY_CLASS").ok(), quit: false,
        };
        wm.use_config();
        wm.refresh_monitors();
        if wm.cfg.bar { wm.set_bar(true) }
        for w in win::windows().into_iter().rev() { wm.manage(w, true) }
        let fg = win::foreground();
        if wm.info.contains_key(&fg) { wm.set_focus(fg) }
        wm.apply();
        for c in wm.cfg.exec_once.clone() { wm.exec(&c) }
        wm
    }

    fn use_config(&mut self) {
        if let Ok(mut b) = input::BINDS.write() { *b = self.cfg.binds.clone() }
        self.titles = self.cfg.title_bars;
        input::LAUNCHER.store(self.cfg.launcher, Relaxed);
        if self.cfg.launcher { apps::refresh() }
        input::FOLLOW.store(self.cfg.follow_mouse, Relaxed);
        bar::FONT.store(self.cfg.bar_font, Relaxed);
        bar::WEIGHT.store(self.cfg.bar_weight, Relaxed);
        if let Ok(mut f) = bar::FACE.lock() { *f = self.cfg.bar_face.clone() }
        glass::TINT.store(self.cfg.bar_tint, Relaxed);
        glass::refresh();
        bar::ICON.store(self.cfg.bar_icon, Relaxed);
        bar::TRAY.store(self.cfg.bar_tray, Relaxed);
        bar::invalidate();
        if !self.cfg.errors.is_empty() {
            win::log(format!("errores de configuración: {}", self.cfg.errors.join("; ")));
            tray::notify("Errores en hyprwin.conf", &self.cfg.errors.join("\n"));
        }
    }

    // ---------- Consultas

    fn shown(&self) -> Vec<usize> { self.mons.iter().map(|m| m.ws).chain(self.scratch.then_some(SCRATCH)).collect() }
    fn mon_of(&self, s: usize) -> usize { if s == SCRATCH { self.cur_mon } else { self.ws[s].mon.min(self.mons.len() - 1) } }
    fn work(&self, s: usize) -> Rect {
        let i = self.mon_of(s);
        let r = if self.bar_hidden { self.mons[i].full } else { self.mons[i].work };
        let h = self.bars.get(i).map_or(0, |b| b.h);
        Rect { y: r.y + h, h: r.h - h, ..r }
    }
    fn gap(&self) -> (i32, i32) { if self.gaps { (self.cfg.gaps_in, self.cfg.gaps_out) } else { (0, 0) } }
    /// Zona de tiling. Cada ventana se encoge después gaps_in, por eso aquí se resta.
    fn area(&self, s: usize) -> Rect {
        let (r, (i, o)) = (self.work(s), self.gap());
        r.shrink(o - i + if s == SCRATCH { r.w.min(r.h) / 12 } else { 0 })
    }
    fn cur(&self) -> usize {
        let shown = self.shown();
        self.focused.and_then(|w| self.info.get(&w)).map(|i| i.ws).filter(|s| shown.contains(s))
            .unwrap_or(if self.scratch { SCRATCH } else { self.mons[self.cur_mon].ws })
    }
    fn contains(&self, s: usize, w: Win) -> bool { self.info.get(&w).is_some_and(|i| i.ws == s) }
    fn active(&self) -> Option<Win> { self.focused.filter(|w| self.info.contains_key(w)) }
    fn mon_at(&self, p: (i32, i32)) -> usize { self.mons.iter().position(|m| m.full.contains(p.0, p.1)).unwrap_or(self.cur_mon) }

    // ---------- Ventanas

    /// None = no la gestionamos; Some(true) = flotante.
    fn classify(&mut self, w: Win) -> Option<bool> {
        if !win::exists(w) || !win::visible(w) || win::iconic(w) || win::cloaked(w) || !win::is_root(w) { return None }
        let (ex, st) = (win::ex_style(w), self.bare.get(&w).copied().unwrap_or_else(|| win::style(w)));
        if ex & (WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT) != 0 { return None }
        if win::owned(w) && ex & WS_EX_APPWINDOW == 0 { return None }
        if win::pid(w) == std::process::id() || self.refused.contains(&w) { return None }
        let (title, class) = (win::title(w).to_lowercase(), win::class(w).to_lowercase());
        if title.is_empty() || ["progman", "workerw", "shell_traywnd", "shell_secondarytraywnd", "windows.ui.core.corewindow",
            "xamlexplorerhostislandwindow", "foregroundstaging", "topleveldefaultwindowclass"].contains(&class.as_str()) { return None }
        if self.only_class.as_ref().is_some_and(|c| c.to_lowercase() != class) { return None }
        let r = win::raw_rect(w);
        if r.w <= 1 || r.h <= 1 { return None }
        let mut float = st & WS_THICKFRAME == 0;
        match self.rule(w, &title, &class, &["float", "tile", "ignore"]).as_deref() {
            Some("ignore") => return None,
            Some("float") => float = true,
            Some("tile") => float = false,
            _ => {}
        }
        if !win::controllable(w) { self.refused.insert(w); return None }
        Some(float)
    }
    fn rule(&self, w: Win, title: &str, class: &str, kinds: &[&str]) -> Option<String> {
        let exe = if self.cfg.rules.iter().any(|r| r.field == "exe") { win::exe(w) } else { String::new() };
        self.cfg.rules.iter().find(|r| kinds.iter().any(|k| r.action.starts_with(k)) && match r.field.as_str() {
            "exe" => exe == r.value, "class" => class == r.value, _ => title.contains(&r.value),
        }).map(|r| r.action.clone())
    }

    fn manage(&mut self, w: Win, initial: bool) {
        if self.info.contains_key(&w) { return }
        let Some(floating) = self.classify(w) else { return };
        let ruled = self.rule(w, &win::title(w).to_lowercase(), &win::class(w).to_lowercase(), &["workspace"])
            .and_then(|a| a[9..].trim().parse::<usize>().ok()).filter(|n| (1..=SCRATCH).contains(n)).map(|n| n - 1);
        let orig = win::rect(w);
        let s = ruled.unwrap_or_else(|| if initial { self.mons[self.mon_at(orig.center())].ws } else { self.cur() });
        // El tamaño original es el de la primera vez: minimizar y restaurar no debe cambiarlo.
        let (orig, was_zoomed) = *self.origs.entry(w).or_insert((orig, win::zoomed(w)));
        self.info.insert(w, Info { auto: false, free: None, ws: s, floating, pinned: false, top: false, alpha: false, orig, was_zoomed,
            frect: None, target: None, shown: Instant::now() });
        self.ws[s].full = None;
        self.attach(w, s, None);
        win::border(w, self.cfg.inactive);
        if initial { return }
        if self.shown().contains(&s) { self.pending = Focus::Win(w); self.set_focus(w); self.apply() } else { self.switch(s) }
    }

    fn unmanage(&mut self, w: Win) {
        if !self.info.contains_key(&w) { return }
        let s = self.info[&w].ws;
        self.detach(w);
        self.info.remove(&w);
        self.hidden.remove(&w);
        if self.drag.as_ref().is_some_and(|d| d.win == w) { self.drag = None }
        if self.focused == Some(w) {
            self.focused = None;
            // Si el usuario ya está en otra ventana (p. ej. un diálogo), no le robamos el foco.
            let fg = win::foreground();
            if fg == 0 || fg == w || self.info.contains_key(&fg) || win::class(fg) == "Progman" || win::class(fg) == "Shell_TrayWnd" { self.focus_ws(s) }
        }
        self.apply();
    }

    fn detach(&mut self, w: Win) {
        let Some(s) = self.info.get(&w).map(|i| i.ws) else { return };
        let ws = &mut self.ws[s];
        let near = if ws.tree.leaf(w).is_some() { ws.tree.remove(w) } else { None };
        ws.floating.retain(|x| *x != w);
        if ws.full.is_some_and(|f| f.0 == w) { ws.full = None }
        if ws.last == Some(w) { ws.last = near }
    }
    fn attach(&mut self, w: Win, s: usize, cursor: Option<(i32, i32)>) {
        let loose = self.ws[s].style == Style::Float;
        // Antes de medirla o colocarla: el marco cambia su tamaño visible.
        if loose || self.info[&w].floating { self.reframe(w) }
        if let Some(i) = self.info.get_mut(&w) {
            if loose && !i.floating {
                (i.floating, i.auto) = (true, true);
                let tiled = i.target.take().is_some();
                self.let_loose(w, s, tiled);
            } else if !loose && i.auto {
                if !win::zoomed(w) { i.free = Some(win::rect(w)) }
                (i.floating, i.auto) = (false, false);
            }
        }
        let (area, float) = (self.area(s), self.info[&w].floating);
        let ws = &mut self.ws[s];
        if float { ws.floating.push(w) } else { ws.tree.insert(w, ws.last, area, cursor) }
        ws.last = Some(w);
        if let Some(i) = self.info.get_mut(&w) { i.ws = s }
    }

    fn reframe(&mut self, w: Win) { if let Some(st) = self.bare.remove(&w) { win::frame(w, Some(st)) } }
    /// Quita la barra de título a las ventanas colocadas y se la devuelve a las sueltas.
    fn title_bars(&mut self, shown: &[Win]) {
        let mut strip = vec![];
        for w in shown.iter().copied() {
            let known = self.bare.contains_key(&w);
            let mut hide = !self.titles && !self.info[&w].floating;
            if !hide && !known { continue }
            if hide && self.cfg.rules.iter().any(|r| r.action == "titlebar") {
                hide = self.rule(w, &win::title(w).to_lowercase(), &win::class(w).to_lowercase(), &["titlebar"]).is_none();
            }
            if !hide { self.reframe(w) }
            else if known && win::style(w) & WS_CAPTION == WS_CAPTION || !known && win::has_title(w) { strip.push(w) }
        }
        if strip.is_empty() { return }
        for w in &strip { self.bare.entry(*w).or_insert_with(|| win::style(*w)); }
        self.save_hidden(); // antes de tocarlas: el guardián debe poder devolverlas
        for w in strip { win::frame(w, None) }
    }
    /// Tamaño razonable para una ventana que pasa a flotar.
    fn float_size(&self, w: Win, area: Rect) -> (i32, i32) {
        let o = self.info[&w].orig;
        if o.w < area.w * 9 / 10 && o.h < area.h * 9 / 10 && o.w > 200 && o.h > 150 { (o.w, o.h) } else { (area.w * 6 / 10, area.h * 7 / 10) }
    }
    /// Coloca una ventana en un workspace de ventanas sueltas. Si ya está bien donde está, no la toca.
    fn let_loose(&self, w: Win, s: usize, tiled: bool) {
        let area = self.work(s);
        let fits = |r: Rect| r.x >= area.x && r.y >= area.y && r.x + r.w <= area.x + area.w && r.y + r.h <= area.y + area.h;
        if !tiled && !win::zoomed(w) && fits(win::rect(w)) { return }
        let (dw, dh) = self.float_size(w, area);
        let n = self.ws[s].floating.len() as i32 % 8;
        let cascade = Rect { x: area.x + (40 + 36 * n).min(area.w - dw), y: area.y + (24 + 36 * n).min(area.h - dh), w: dw, h: dh };
        win::place(w, self.info[&w].free.filter(|r| fits(*r)).unwrap_or(cascade), None);
    }
    fn set_style(&mut self, s: usize, style: Style) {
        let old = std::mem::replace(&mut self.ws[s].style, style);
        if old == style { return }
        self.ws[s].tree.grid = style == Style::Grid;
        if let Some((w, _)) = self.ws[s].full.take() {
            if let Some(r) = self.info.get_mut(&w).and_then(|i| i.frect.take()) { win::place(w, r, None) }
        }
        let last = self.ws[s].last;
        let change: Vec<Win> = if style == Style::Float { self.ws[s].tree.layout(Rect::default()).iter().map(|x| x.0).collect() }
            else if old == Style::Float { self.ws[s].floating.iter().copied().filter(|w| self.info[w].auto).collect() } else { vec![] };
        for w in change { self.detach(w); self.attach(w, s, None) }
        self.ws[s].last = last;
        self.apply();
    }

    // ---------- Foco

    fn set_focus(&mut self, w: Win) {
        let Some(s) = self.info.get(&w).map(|i| i.ws) else { return };
        if let Some(old) = self.focused.filter(|o| *o != w && self.info.contains_key(o)) { win::border(old, self.cfg.inactive) }
        win::border(w, self.cfg.active);
        self.focused = Some(w);
        if s != SCRATCH { self.cur_mon = self.mon_of(s) }
        self.ws[s].last = Some(w);
        if let Some(l) = self.ws[s].tree.leaf_mut(w) { if let Some(i) = l.wins.iter().position(|x| *x == w) { l.active = i } }
        tray::workspace(self.mons[self.cur_mon].ws + 1);
    }
    fn focus(&mut self, w: Win) { self.set_focus(w); self.activate(w); tray::settle_soon() }
    fn activate(&mut self, w: Win) { self.want = Some((w, 3)); self.want_desktop = 0; win::activate(w) }
    /// Si Windows no nos concedió el foco pedido, insistir unas pocas veces.
    fn check_focus(&mut self) {
        // Tras un menú, nuestra ventana oculta no debe quedarse con el teclado.
        if win::foreground() == crate::main_hwnd() as Win {
            match self.active() { Some(w) => self.activate(w), None => win::focus_desktop() }
            tray::settle_soon();
        }
        // Workspace vacío: que no quede activa una ventana que acabamos de ocultar.
        if self.want_desktop > 0 {
            self.want_desktop -= 1;
            if self.hidden.contains_key(&win::foreground()) { win::focus_desktop(); tray::settle_soon() } else { self.want_desktop = 0 }
        }
        let Some((w, n)) = self.want.take() else { return };
        let clicking = input::down(1) || input::down(2);
        if n == 0 || clicking || win::has_focus(w) || !self.info.contains_key(&w) || self.hidden.contains_key(&w) { return }
        self.set_focus(w);
        win::activate(w);
        self.want = Some((w, n - 1));
        tray::settle_soon();
    }
    /// Elige qué ventana recibe el foco en un workspace; se aplica dentro de `apply`.
    fn focus_ws(&mut self, s: usize) {
        let ws = &self.ws[s];
        let w = ws.last.filter(|w| self.contains(s, *w)).or(ws.tree.first()).or(ws.floating.last().copied());
        match w {
            Some(w) => { self.set_focus(w); self.pending = Focus::Win(w) }
            None => {
                if let Some(old) = self.active() { win::border(old, self.cfg.inactive) }
                self.focused = None;
                self.pending = Focus::Desktop;
            }
        }
    }
    fn goto(&mut self, w: Win) {
        let Some(s) = self.info.get(&w).map(|i| i.ws) else { return };
        self.ws[s].last = Some(w);
        if s == SCRATCH { self.scratch = true; self.focus_ws(s); self.apply() }
        else if self.shown().contains(&s) { self.focus(w) }
        else { self.switch(s) }
    }

    // ---------- Aplicar el estado a las ventanas reales

    fn apply(&mut self) {
        let shown = self.shown();
        let gi = self.gap().0;
        let mut place: Vec<(Win, Option<Rect>, bool)> = vec![];
        for s in &shown {
            let ws = &self.ws[*s];
            let full = ws.full.map(|(w, real)| {
                let r = if real { self.mons[self.mon_of(*s)].full } else { self.work(*s).shrink(self.gap().1) };
                (w, r, real)
            });
            let tiles = ws.tree.layout(self.area(*s)).into_iter().map(|(w, r)| (w, Some(r.shrink(gi))));
            for (w, r) in tiles.chain(ws.floating.iter().map(|w| (*w, None))) {
                let i = &self.info[&w];
                let top = *s == SCRATCH || (i.floating && i.top) || i.pinned;
                place.push(match full { Some((f, r, real)) if f == w => (w, Some(r), top || real), _ => (w, r, top) });
            }
        }
        self.title_bars(&place.iter().map(|p| p.0).collect::<Vec<_>>());
        for (w, r, top) in &place {
            let mon = self.mons[self.mon_of(self.info[w].ws)].full;
            let Some(i) = self.info.get_mut(w) else { continue };
            // La app se puso a sí misma en pantalla completa (vídeo, juego, F11): no tocar.
            let own_full = win::style(*w) & WS_CAPTION != WS_CAPTION && win::raw_rect(*w) == mon && i.target != Some(mon);
            let is_top = win::ex_style(*w) & WS_EX_TOPMOST != 0;
            if !own_full {
                match r {
                    Some(r) => {
                        i.target = Some(*r);
                        if win::rect(*w) != *r { win::place(*w, *r, (is_top != *top).then_some(*top)) } else if is_top != *top { win::set_top(*w, *top) }
                    }
                    None => {
                        i.target = None;
                        if is_top != *top && (*top || !i.floating || i.auto) { win::set_top(*w, *top) }
                    }
                }
            }
            if self.hidden.remove(w).is_some() { i.shown = Instant::now(); win::show(*w, true) }
        }
        match std::mem::replace(&mut self.pending, Focus::None) {
            Focus::Win(w) => self.activate(w),
            Focus::Desktop => { self.want = None; self.want_desktop = 3; win::focus_desktop() }
            Focus::None => {}
        }
        let hide: Vec<Win> = self.info.iter().filter(|(w, i)| !shown.contains(&i.ws) && !self.hidden.contains_key(w)).map(|x| *x.0).collect();
        for w in &hide { self.hidden.insert(*w, Instant::now()); }
        self.save_hidden();
        for w in hide { win::show(w, false) }
        tray::workspace(self.mons[self.cur_mon].ws + 1);
        self.update_bar();
        tray::settle_soon();
    }

    // ---------- Barra

    /// Muestra la barra propia y oculta la de Windows, o al revés.
    fn set_bar(&mut self, on: bool) {
        self.bar_on = on;
        self.hide_taskbar(on);
        systray::enable(on);
        audio::enable(on);
        self.find_minimized();
        self.sync_bars();
        self.fit_area();
    }
    /// Sin la barra de Windows, las ventanas maximizadas deben llegar justo hasta la nuestra.
    fn fit_area(&mut self) {
        if !self.bar_hidden {
            for (_, a) in std::mem::take(&mut self.areas) { win::set_work(a) }
        } else {
            for (i, m) in win::monitors().into_iter().enumerate() {
                let h = self.bars.get(i).map_or(0, |b| b.h);
                let want = Rect { y: m.full.y + h, h: m.full.h - h, ..m.full };
                if m.work == want { continue }
                self.areas.retain(|a| a.0 != m.full);
                self.areas.push((m.full, m.work));
                self.save_hidden(); // antes de cambiarla: el guardián debe poder devolverla
                win::set_work(want);
            }
        }
        for (m, n) in self.mons.iter_mut().zip(win::monitors()) { if m.full == n.full { m.work = n.work } }
        self.save_hidden();
    }
    fn hide_taskbar(&mut self, hide: bool) {
        self.bar_hidden = hide;
        self.save_hidden();
        for t in win::taskbars() { win::show(t, !hide) }
    }
    fn sync_bars(&mut self) {
        if !self.bar_on { return self.bars.clear() }
        self.bars.truncate(self.mons.len());
        for (i, m) in self.mons.iter().enumerate() {
            if let Some(b) = self.bars.get_mut(i) { b.place(m.full) } else { self.bars.push(Bar::new(m.full)) }
        }
        glass::refresh();
    }
    fn icon(&mut self, w: Win) -> isize {
        *self.icons.entry(w).or_insert_with(|| win::window_icon(w))
    }
    /// Sin la barra de Windows, las minimizadas solo se pueden recuperar desde la nuestra.
    fn find_minimized(&mut self) {
        self.minimized = win::windows().into_iter().filter(|w| win::iconic(*w) && win::visible(*w) && win::is_app(*w)).collect();
        self.minimized.sort();
    }
    fn go_any(&mut self, w: Win) { if self.info.contains_key(&w) { self.goto(w) } else if win::exists(w) { win::restore(w) } }

    /// Va a la app que está sonando; si hay varias, deja elegir.
    fn audio_menu(&mut self) {
        let a = audio::status();
        let all: Vec<(Win, u32)> = win::windows().into_iter().filter(|w| (win::visible(*w) || self.hidden.contains_key(w)) && (self.info.contains_key(w) || win::is_app(*w))).map(|w| (w, win::pid(w))).collect();
        let tray = systray::list();
        // (texto, ventana, icono de bandeja)
        let mut items: Vec<(String, Win, Option<(Win, u32)>)> = vec![];
        for s in &a.sources {
            let chain = win::ancestry(s.pid);
            let mut v: Vec<Win> = chain.iter().map(|p| all.iter().filter(|x| x.1 == *p).map(|x| x.0).collect::<Vec<_>>()).find(|v| !v.is_empty()).unwrap_or_default();
            if v.is_empty() {
                let exe = format!("{}.exe", s.name.to_lowercase());
                v = all.iter().map(|x| x.0).filter(|w| win::exe(*w) == exe).collect();
            }
            let exact: Vec<Win> = v.iter().copied().filter(|w| { let t = win::title(*w); a.titles.iter().any(|x| t.contains(x.as_str())) }).collect();
            if !exact.is_empty() { v = exact }
            if v.is_empty() { items.push((s.name.clone(), 0, tray.iter().find(|i| chain.contains(&win::pid(i.hwnd))).map(|i| (i.hwnd, i.id)))) }
            for w in v { if !items.iter().any(|i| i.1 == w) { items.push((format!("{}:  {}", s.name, win::title(w).chars().take(60).collect::<String>()), w, None)) } }
        }
        // Lo que no tiene adónde ir (sonidos del sistema) solo estorba en la lista.
        if items.iter().any(|i| i.1 != 0 || i.2.is_some()) { items.retain(|i| i.1 != 0 || i.2.is_some()) }
        let pick = match items.len() {
            0 => return,
            1 => 0,
            _ => {
                let names: Vec<String> = items.iter().map(|i| i.0.replace('&', "&&")).collect();
                let n = tray::popup(self.menu_pos(), 0, &names.iter().map(|n| (n.as_str(), false)).collect::<Vec<_>>());
                if n == 0 { return }
                n - 1
            }
        };
        match items[pick] {
            (_, 0, Some((h, id))) => systray::click(h, id, Click::Left),
            (ref name, 0, None) => tray::notify("hyprwin", &format!("{name} suena sin ventana abierta")),
            (_, w, _) => self.go_any(w),
        }
    }
    /// Bajo la barra, para que el cursor no quede encima del menú y altere la selección.
    fn menu_pos(&self) -> (i32, i32) {
        let p = win::cursor();
        let i = self.mon_at(p);
        (p.0, self.mons[i].full.y + self.bars.get(i).map_or(0, |b| b.h) + 4)
    }
    fn more_icons(&mut self) {
        let v = systray::list();
        let names: Vec<String> = v.iter().map(|i| if i.tip.is_empty() { win::exe(i.hwnd) } else { i.tip.lines().next().unwrap_or("").replace('&', "&&") }).collect();
        let n = tray::popup(self.menu_pos(), 0, &names.iter().map(|n| (n.as_str(), false)).collect::<Vec<_>>());
        if let Some(i) = v.get(n.wrapping_sub(1)) { systray::click(i.hwnd, i.id, Click::Left) }
    }

    fn update_bar(&mut self) {
        if self.bars.is_empty() { return }
        let groups: Vec<Vec<Win>> = self.ws[..SCRATCH].iter().map(|ws| ws.tree.layout(Rect::default()).iter().map(|x| x.0).chain(ws.floating.iter().copied()).collect()).collect();
        let apps = groups.into_iter().map(|g| g.into_iter().map(|w| (w, self.icon(w))).collect()).collect();
        let minimized = self.minimized.clone().into_iter().map(|w| (w, self.icon(w))).collect();
        let styles = self.ws[..SCRATCH].iter().map(|w| w.style).collect();
        let d = bar::Data { styles, apps, minimized, focused: self.focused.unwrap_or(0), ..Default::default() };
        bar::set(d);
        let fg = win::foreground();
        let cover = (fg != 0 && !["Progman", "WorkerW"].contains(&win::class(fg).as_str())).then(|| (win::raw_rect(fg), win::rect(fg)));
        for (b, m) in self.bars.iter_mut().zip(&self.mons) { b.update(m.ws, !cover.is_some_and(|c| c.0 == m.full || c.1 == m.full)) }
    }

    /// Lista de ventanas ocultas en disco: el proceso guardián las recupera si hyprwin muere.
    fn save_hidden(&self) {
        let mut v: Vec<Win> = self.hidden.keys().copied().collect();
        if self.bar_hidden { v.extend(win::taskbars()) }
        let text: String = v.iter().map(|w| format!("{w} {}\n", win::pid(*w))).collect();
        let text = self.bare.iter().fold(text, |t, (w, st)| t + &format!("frame {w} {} {st}\n", win::pid(*w)));
        let text = self.areas.iter().fold(text, |t, (_, a)| t + &format!("area {} {} {} {}\n", a.x, a.y, a.w, a.h));
        if let Err(e) = std::fs::write(config::dir().join("hidden.txt"), text) { win::log(format!("no pude guardar hidden.txt: {e}")) }
    }

    /// Segunda pasada: algunas apps ajustan su tamaño tarde (DPI, restaurar maximizado).
    fn settle(&mut self) {
        if self.drag.is_some() { return }
        self.check_focus();
        let shown = self.shown();
        for (w, i) in &self.info {
            if let Some(t) = i.target.filter(|_| shown.contains(&i.ws)) { if win::rect(*w) != t { win::place(*w, t, None) } }
        }
        self.update_bar();
    }

    pub fn cleanup(&mut self) {
        self.bars.clear();
        systray::enable(false);
        if self.bar_hidden { for t in win::taskbars() { win::show(t, true) } }
        for (_, a) in std::mem::take(&mut self.areas) { win::set_work(a) }
        for (w, st) in std::mem::take(&mut self.bare) { win::frame(w, Some(st)) }
        for (w, i) in &self.info {
            if self.hidden.contains_key(w) { win::show(*w, true) }
            if i.alpha { win::alpha(*w, None) }
            win::border(*w, win::BORDER_DEFAULT);
            win::place(*w, i.orig, i.top.then_some(false).or(Some(false)));
            if i.was_zoomed { win::maximize(*w) }
        }
        let _ = std::fs::remove_file(config::dir().join("hidden.txt"));
    }

    // ---------- Workspaces y monitores

    fn switch(&mut self, n: usize) {
        let cur = self.mons[self.cur_mon].ws;
        self.scratch = false;
        if let Some(m) = self.mons.iter().position(|m| m.ws == n) { self.cur_mon = m } else {
            let m = if self.ws[n].empty() { self.cur_mon } else { self.mon_of(n) };
            let old = self.mons[m].ws;
            let pins: Vec<Win> = self.ws[old].floating.iter().copied().filter(|w| self.info[w].pinned).collect();
            self.mons[m].ws = n;
            self.ws[n].mon = m;
            self.cur_mon = m;
            let last = self.ws[n].last;
            for w in pins { self.detach(w); self.attach(w, n, None) }
            if last.is_some() { self.ws[n].last = last }
        }
        if n != cur { self.prev = cur }
        self.focus_ws(n);
        self.apply();
    }
    fn target_ws(&self, a: &str) -> Option<usize> {
        let a = a.trim();
        if a.starts_with("special") { return Some(SCRATCH) }
        if a == "previous" { return Some(self.prev) }
        let cur = self.mons[self.cur_mon].ws;
        if let Some(d) = a.strip_prefix('e') {
            let d: i32 = d.parse().ok()?;
            let open: Vec<usize> = (0..SCRATCH).filter(|s| *s == cur || !self.ws[*s].empty()).collect();
            let i = open.iter().position(|s| *s == cur)? as i32;
            return Some(open[(i + d).rem_euclid(open.len() as i32) as usize]);
        }
        a.parse::<usize>().ok().filter(|n| (1..=SCRATCH).contains(n)).map(|n| n - 1)
    }
    fn move_to(&mut self, w: Win, s: usize, follow: bool) {
        let old = self.info[&w].ws;
        if old == s { return }
        let from = self.mons[self.mon_of(old)].full;
        let floats = self.info[&w].floating;
        self.detach(w);
        if s != SCRATCH && self.ws[s].empty() && !self.shown().contains(&s) { self.ws[s].mon = self.cur_mon }
        self.attach(w, s, None);
        // Si cambió de tiling a suelta, ya está colocada en su destino.
        if floats { self.translate(&[w], from, self.mons[self.mon_of(s)].full) }
        if follow { self.switch(s) } else { self.focus_ws(old); self.apply() }
    }
    /// Lleva ventanas flotantes a la misma posición relativa en otro monitor.
    fn translate(&self, wins: &[Win], from: Rect, to: Rect) {
        if from == to { return }
        for w in wins.iter().filter(|w| self.info[w].floating) {
            let r = win::rect(*w);
            win::place(*w, Rect { x: r.x - from.x + to.x, y: r.y - from.y + to.y, w: r.w.min(to.w), h: r.h.min(to.h) }, None);
        }
    }
    fn move_ws_to_monitor(&mut self, d: Dir) {
        let (a, s) = (self.cur_mon, self.mons[self.cur_mon].ws);
        let rects: Vec<(Win, Rect)> = self.mons.iter().enumerate().map(|(i, m)| (i as Win, m.full)).collect();
        let Some(b) = neighbor(self.mons[a].full, d, &rects).map(|b| b as usize) else { return };
        let shown = self.shown();
        let free = |s: &usize| !shown.contains(s);
        let Some(fill) = (0..SCRATCH).filter(free).find(|s| !self.ws[*s].empty() && self.ws[*s].mon == a)
            .or_else(|| (0..SCRATCH).filter(free).find(|s| self.ws[*s].empty())) else { return };
        self.mons[b].ws = s;
        self.ws[s].mon = b;
        self.mons[a].ws = fill;
        self.ws[fill].mon = a;
        self.cur_mon = b;
        self.translate(&self.ws[s].floating, self.mons[a].full, self.mons[b].full);
        self.focus_ws(s);
        self.apply();
    }
    fn refresh_monitors(&mut self) {
        let new = win::monitors();
        if new.is_empty() { return }
        let old = std::mem::replace(&mut self.mons, new);
        let mut used = vec![];
        for m in &mut self.mons {
            let keep = old.iter().find(|o| o.name == m.name).map(|o| o.ws);
            m.ws = keep.unwrap_or(usize::MAX);
            used.extend(keep);
        }
        for i in 0..self.mons.len() {
            if self.mons[i].ws == usize::MAX {
                let s = (0..SCRATCH).find(|s| !used.contains(s) && (old.is_empty() || self.ws[*s].empty())).or((0..SCRATCH).find(|s| !used.contains(s))).unwrap_or(0);
                used.push(s);
                self.mons[i].ws = s;
            }
        }
        for ws in &mut self.ws {
            ws.mon = old.get(ws.mon).and_then(|o| self.mons.iter().position(|m| m.name == o.name)).unwrap_or(0);
        }
        for (i, m) in self.mons.iter().enumerate() { self.ws[m.ws].mon = i }
        self.cur_mon = self.cur_mon.min(self.mons.len() - 1);
        self.sync_bars();
    }

    // ---------- Eventos

    pub fn handle(&mut self, e: Ev) {
        match e {
            Ev::Action(c, a) => self.action(&c, &a),
            Ev::Window(k, w) => self.window_event(k, w),
            Ev::Move => { input::MOVE_PENDING.store(false, Relaxed); if self.drag.is_some() { self.drag_move(win::cursor()) } else { self.hovered() } }
            Ev::DragStart(resize, p) => {
                let w = win::at_point(p);
                if self.info.contains_key(&w) {
                    self.focus(w);
                    self.drag = Some(Drag { win: w, resize, start: p, last: p, rect: win::rect(w) });
                }
            }
            Ev::DragEnd(p) => { self.drag_move(p); if let Some(d) = self.drag.take() { self.drop_at(d.win, d.resize, p) } }
            Ev::Notify(t) => tray::notify("hyprwin", &t),
            Ev::Display => { self.refresh_monitors(); self.apply() }
            Ev::Settle => self.settle(),
            Ev::Sweep => self.sweep(),
            Ev::Goto(w) => self.go_any(w),
            Ev::AudioMenu => { self.audio_menu(); tray::settle_soon() }
            Ev::MoreIcons => { self.more_icons(); tray::settle_soon() }
            Ev::TrayMenu => if let Some(c) = tray::menu() { self.action(c, "") },
        }
    }

    fn sweep(&mut self) {
        self.refused.retain(|w| win::exists(*w));
        self.origs.retain(|w, _| win::exists(*w));
        self.bare.retain(|w, _| win::exists(*w));
        self.icons.retain(|_, i| *i != 0); // reintentar las que aún no tenían icono
        // Explorer vuelve a mostrar su barra a veces (al reiniciarse, por ejemplo).
        if self.bar_hidden && win::taskbars().iter().any(|t| win::visible(*t)) { self.hide_taskbar(true) }
        if self.bar_hidden { self.fit_area() }
        if self.bar_on {
            systray::keep_first();
            self.find_minimized();
            self.update_bar();
            let dead: Vec<Win> = self.icons.keys().copied().filter(|w| !win::exists(*w)).collect();
            for w in dead { if let Some(i) = self.icons.remove(&w) { unsafe { DestroyIcon(i as HICON); } } }
        }
        let gone: Vec<Win> = self.info.iter().filter(|(w, i)| !win::exists(**w)
            || (!self.hidden.contains_key(w) && i.shown.elapsed() > Duration::from_secs(1) && (!win::visible(**w) || win::iconic(**w)))).map(|x| *x.0).collect();
        for w in gone { self.unmanage(w) }
        if self.drag.is_none() { for w in win::windows() { self.manage(w, false) } }
    }

    fn window_event(&mut self, k: u32, w: Win) {
        let known = self.info.contains_key(&w);
        match k {
            EVENT_OBJECT_DESTROY => if known && !win::exists(w) { self.unmanage(w) },
            EVENT_OBJECT_HIDE | EVENT_OBJECT_CLOAKED => {
                let recent = self.info.get(&w).is_some_and(|i| i.shown.elapsed() < Duration::from_secs(1));
                if known && !self.hidden.contains_key(&w) && !recent && (!win::visible(w) || win::cloaked(w)) { self.unmanage(w) }
            }
            EVENT_SYSTEM_MINIMIZESTART => { self.find_minimized(); if known { self.unmanage(w) } }
            EVENT_OBJECT_SHOW | EVENT_OBJECT_UNCLOAKED | EVENT_SYSTEM_MINIMIZEEND => {
                // Una app oculta en otro workspace se ha mostrado sola: ir a ella.
                let woke = self.hidden.get(&w).is_some_and(|t| t.elapsed() > Duration::from_millis(500)) && win::visible(w);
                if k == EVENT_SYSTEM_MINIMIZEEND { self.minimized.retain(|x| *x != w) }
                if woke { self.goto(w) } else { self.manage(w, false) }
            }
            EVENT_SYSTEM_FOREGROUND => {
                let fg = win::foreground();
                if self.want.is_some_and(|x| x.0 == fg) { self.want = None }
                if !self.info.contains_key(&fg) { self.manage(fg, false) }
                else if let Some(t) = self.hidden.get(&fg) { if t.elapsed() > Duration::from_millis(500) && win::visible(fg) { self.goto(fg) } }
                else if self.focused != Some(fg) { self.set_focus(fg) }
                self.update_bar();
            }
            EVENT_SYSTEM_MOVESIZEEND => if known && self.drag.is_none() {
                let Some(t) = self.info[&w].target else { return };
                let r = win::rect(w);
                if (r.w - t.w).abs() < 3 && (r.h - t.h).abs() < 3 { self.drop_at(w, false, win::cursor()); return }
                let (s, area) = (self.info[&w].ws, self.area(self.info[&w].ws));
                let tree = &mut self.ws[s].tree;
                tree.resize(w, r.x - t.x, true, Some(false), area);
                tree.resize(w, r.x + r.w - t.x - t.w, true, Some(true), area);
                tree.resize(w, r.y - t.y, false, Some(false), area);
                tree.resize(w, r.y + r.h - t.y - t.h, false, Some(true), area);
                self.apply();
            },
            _ => {}
        }
    }

    fn hovered(&mut self) {
        let w = win::at_point(win::cursor());
        if w == self.hover { return }
        self.hover = w;
        // Entre ventanas sueltas, enfocar las trae al frente: hacerlo al pasar el ratón sería un baile.
        let busy = input::down(1) || input::down(2) || self.info.get(&w).is_some_and(|i| self.ws[i.ws].style == Style::Float);
        if !busy && self.info.contains_key(&w) && self.focused != Some(w) && self.info.contains_key(&win::foreground()) { self.focus(w) }
    }

    fn drag_move(&mut self, p: (i32, i32)) {
        let Some(d) = &mut self.drag else { return };
        let (w, r) = (d.win, d.rect);
        let total = (p.0 - d.start.0, p.1 - d.start.1);
        let step = (p.0 - d.last.0, p.1 - d.last.1);
        d.last = p;
        let c = r.center();
        let (right, bottom) = (d.start.0 >= c.0, d.start.1 >= c.1);
        if !d.resize { win::place(w, Rect { x: r.x + total.0, y: r.y + total.1, ..r }, None); return }
        if self.info[&w].floating {
            let (dw, dh) = (if right { total.0 } else { -total.0 }, if bottom { total.1 } else { -total.1 });
            let n = Rect { x: if right { r.x } else { r.x + total.0 }, y: if bottom { r.y } else { r.y + total.1 }, w: (r.w + dw).max(150), h: (r.h + dh).max(80) };
            win::place(w, n, None);
        } else if step != (0, 0) {
            let s = self.info[&w].ws;
            let area = self.area(s);
            self.ws[s].tree.resize(w, step.0, true, Some(right), area);
            self.ws[s].tree.resize(w, step.1, false, Some(bottom), area);
            self.apply();
        }
    }
    /// Suelta una ventana: la tiling se coloca junto a la que haya bajo el cursor.
    fn drop_at(&mut self, w: Win, resize: bool, p: (i32, i32)) {
        let Some(i) = self.info.get(&w) else { return };
        let (old, float) = (i.ws, i.floating);
        let s = if old == SCRATCH { SCRATCH } else { self.mons[self.mon_at(p)].ws };
        if resize || (float && s == old) { return self.apply() }
        let moved = self.info[&w].target.is_none_or(|t| !t.contains(p.0, p.1));
        if float { self.detach(w); self.attach(w, s, None) } else if moved {
            self.detach(w);
            let at = self.ws[s].tree.layout(self.area(s)).iter().find(|x| x.1.contains(p.0, p.1)).map(|x| x.0);
            if at.is_some() { self.ws[s].last = at }
            self.attach(w, s, Some(p));
        }
        self.set_focus(w);
        self.apply();
    }

    // ---------- Acciones

    fn exec(&self, a: &str) { let (f, p) = win::split_cmd(a); if !f.is_empty() { win::run(f, p) } }

    fn set_floating(&mut self, w: Win, on: bool, pin: bool) {
        let s = self.info[&w].ws;
        self.detach(w);
        let area = self.work(s);
        if let Some(i) = self.info.get_mut(&w) { i.floating = on; i.top = on; i.pinned = pin; i.auto = false }
        self.attach(w, s, None);
        if on {
            let (dw, dh) = self.float_size(w, area);
            win::place(w, Rect { x: area.x + (area.w - dw) / 2, y: area.y + (area.h - dh) / 2, w: dw, h: dh }, Some(true));
        }
        self.set_focus(w);
        self.apply();
    }

    /// Todas las ventanas visibles con su rectángulo lógico.
    fn rects(&self) -> Vec<(Win, Rect)> {
        self.shown().iter().filter(|s| !self.scratch || **s == SCRATCH).flat_map(|s| {
            let ws = &self.ws[*s];
            let mut v = ws.tree.layout(self.area(*s));
            v.retain(|(w, _)| ws.tree.leaf(*w).is_some_and(|l| l.wins[l.active] == *w));
            v.extend(ws.floating.iter().map(|w| (*w, win::rect(*w))));
            v
        }).collect()
    }

    pub fn action(&mut self, cmd: &str, arg: &str) {
        let s = self.cur();
        let active = self.active();
        match cmd {
            "exec" => self.exec(arg),
            "browser" => {
                let b = win::browser();
                let l = b.to_lowercase();
                let fire = l.contains("firefox") || l.contains("zen") || l.contains("librewolf");
                win::run(&b, match (arg == "private", fire) {
                    (false, _) => "--new-window", (true, true) => "-private-window",
                    (true, _) if l.contains("msedge") => "--inprivate", _ => "--incognito",
                });
            }
            "webapp" => {
                let b = win::browser();
                let l = b.to_lowercase();
                if ["chrome", "msedge", "brave", "vivaldi", "chromium"].iter().any(|x| l.contains(x)) { win::run(&b, &format!("--app={arg}")) } else { win::run(arg, "") }
            }
            "launchorfocus" => {
                let (exe, c) = win::split_cmd(arg);
                match self.info.keys().copied().find(|w| win::exe(*w) == exe.to_lowercase()) { Some(w) => self.goto(w), None => self.exec(c) }
            }
            "sendshortcut" => if let Some((m, k)) = input::parse_combo(arg) { input::send_combo(m, k, false) },
            "workspace" => if let Some(n) = self.target_ws(arg).filter(|n| *n != SCRATCH) { self.switch(n) },
            "movetoworkspace" | "movetoworkspacesilent" => if let (Some(w), Some(n)) = (active, self.target_ws(arg)) {
                self.move_to(w, n, cmd == "movetoworkspace" && n != SCRATCH)
            },
            "togglespecialworkspace" => {
                self.scratch = !self.scratch;
                self.focus_ws(if self.scratch { SCRATCH } else { self.mons[self.cur_mon].ws });
                self.apply();
            }
            "movecurrentworkspacetomonitor" => if let Some(d) = dir(arg) { self.move_ws_to_monitor(d) },
            "focusmonitor" => {
                let n = self.mons.len() as i32;
                self.cur_mon = (self.cur_mon as i32 + arg.trim().parse::<i32>().unwrap_or(1)).rem_euclid(n) as usize;
                self.scratch = false;
                self.focus_ws(self.mons[self.cur_mon].ws);
                self.apply();
            }
            "cyclenext" => {
                let ws = &self.ws[s];
                let v: Vec<Win> = ws.tree.layout(self.area(s)).iter().map(|x| x.0).chain(ws.floating.iter().copied()).collect();
                if v.is_empty() { return }
                let i = active.and_then(|w| v.iter().position(|x| *x == w)).unwrap_or(0);
                self.focus(v[(i + if arg == "prev" { v.len() - 1 } else { 1 }) % v.len()]);
            }
            "movefocus" | "swapwindow" | "moveintogroup" => {
                let Some(d) = dir(arg) else { return };
                let all = self.rects();
                let Some(w) = active else { if cmd == "movefocus" { if let Some(x) = all.first() { self.focus(x.0) } } return };
                let Some(r) = all.iter().find(|x| x.0 == w).map(|x| x.1) else { return };
                let Some(n) = neighbor(r, d, &all) else { return };
                let (a, b) = (self.info[&w].ws, self.info[&n].ws);
                let tiled = !self.info[&w].floating && !self.info[&n].floating;
                match cmd {
                    "movefocus" => self.focus(n),
                    "swapwindow" if tiled && a == b => { self.ws[a].tree.swap(w, n); self.apply() }
                    "swapwindow" if tiled => {
                        // Entre monitores: la ventana pasa al workspace vecino, junto a la de ese borde.
                        self.detach(w);
                        self.ws[b].last = Some(n);
                        self.attach(w, b, None);
                        self.set_focus(w);
                        self.apply();
                    }
                    "moveintogroup" if tiled && self.ws[b].tree.leaf(n).is_some_and(|l| l.group) => {
                        self.detach(w);
                        self.ws[b].last = Some(n);
                        self.attach(w, b, None);
                        self.focus(w);
                        self.apply();
                    }
                    _ => {}
                }
            }
            "togglegroup" => if let Some(w) = active {
                let Some(l) = self.ws[s].tree.leaf_mut(w) else { return };
                l.group = !l.group;
                let rest: Vec<Win> = if l.group { vec![] } else { l.wins.iter().copied().filter(|x| *x != w).collect() };
                for x in rest { self.detach(x); self.ws[s].last = Some(w); self.attach(x, s, FORCE_SPLIT) }
                self.ws[s].last = Some(w);
                self.apply();
            },
            "moveoutofgroup" => if let Some(w) = active {
                if self.ws[s].tree.leaf(w).is_some_and(|l| l.wins.len() > 1) {
                    self.detach(w);
                    self.attach(w, s, FORCE_SPLIT);
                    self.apply();
                }
            },
            "changegroupactive" => if let Some(w) = active {
                let Some(l) = self.ws[s].tree.leaf(w).filter(|l| l.group) else { return };
                let n = l.wins.len();
                let i = match arg.trim() { "f" => (l.active + 1) % n, "b" => (l.active + n - 1) % n, x => x.parse::<usize>().unwrap_or(1).wrapping_sub(1) };
                if let Some(x) = l.wins.get(i).copied() { self.focus(x) }
            },
            "resizeactive" => if let Some(w) = active {
                let v: Vec<i32> = arg.split_whitespace().filter_map(|x| x.parse().ok()).collect();
                let [dx, dy] = v[..] else { return };
                if self.info[&w].floating {
                    let r = win::rect(w);
                    win::place(w, Rect { w: (r.w + dx).max(150), h: (r.h + dy).max(80), ..r }, None);
                } else {
                    let area = self.area(s);
                    self.ws[s].tree.resize(w, dx, true, None, area);
                    self.ws[s].tree.resize(w, dy, false, None, area);
                    self.apply();
                }
            },
            // "next", "dwindle", "grid" o "float"; la barra añade el número de su workspace.
            "windowstyle" => {
                let s = arg.split_whitespace().find_map(|x| x.parse::<usize>().ok()).filter(|n| *n < SCRATCH).unwrap_or(s);
                let style = match arg.split_whitespace().next() { Some("dwindle") => Style::Dwindle, Some("grid") => Style::Grid, Some("float") => Style::Float, _ => self.ws[s].style.next() };
                self.set_style(s, style);
            }
            "togglesplit" => if let Some(w) = active { self.ws[s].tree.toggle_split(w); self.apply() },
            "togglefloating" => if let Some(w) = active { let f = !self.info[&w].floating; self.set_floating(w, f, false) },
            "popwindow" => if let Some(w) = active { let p = !self.info[&w].pinned; self.set_floating(w, p, p) },
            "fullscreen" => if let Some(w) = active {
                let real = arg.trim() != "1";
                if self.ws[s].full == Some((w, real)) {
                    self.ws[s].full = None;
                    if let Some(r) = self.info.get_mut(&w).and_then(|i| i.frect.take()) { win::place(w, r, None) }
                } else {
                    if self.info[&w].floating && self.ws[s].full.is_none() { let r = win::rect(w); if let Some(i) = self.info.get_mut(&w) { i.frect = Some(r) } }
                    self.ws[s].full = Some((w, real));
                    win::activate(w);
                }
                self.apply();
            },
            "killactive" => {
                let fg = win::foreground();
                let shell = ["Progman", "WorkerW", "Shell_TrayWnd", "Shell_SecondaryTrayWnd"].contains(&win::class(fg).as_str());
                if fg != 0 && !shell && (self.only_class.is_none() || self.info.contains_key(&fg)) { win::close(fg) }
            }
            "launcher" => {
                if !self.cfg.launcher { return input::send_combo(config::CTRL, 0x1B, false) }
                // Un reintento de foco pendiente se lo quitaría al panel.
                (self.want, self.want_desktop) = (None, 0);
                launcher::toggle(self.mons[self.cur_mon].full);
            }
            "minimize" => if let Some(w) = active { win::minimize(w) },
            "toggletitlebars" => {
                self.titles = !self.titles;
                // También las minimizadas, que no pasan por `apply`.
                if self.titles { for w in self.bare.keys().copied().collect::<Vec<_>>() { self.reframe(w) } }
                self.apply();
            }
            "togglegaps" => { self.gaps = !self.gaps; self.apply() }
            "toggletransparency" => if let Some(w) = active {
                if let Some(i) = self.info.get_mut(&w) { i.alpha = !i.alpha; win::alpha(w, i.alpha.then_some(self.cfg.opacity)) }
            },
            "togglebar" => {
                if self.cfg.bar { self.set_bar(!self.bar_on) } else { self.hide_taskbar(!self.bar_hidden); self.fit_area() }
                self.apply();
            }
            "keybindings" => {
                let text: String = self.cfg.binds.iter().map(|b| format!("{:<45} {}\r\n", b.label, if b.desc.is_empty() { format!("{} {}", b.cmd, b.arg) } else { b.desc.clone() })).collect();
                let p = config::dir().join("atajos.txt");
                if std::fs::write(&p, text).is_ok() { win::run("notepad.exe", &format!("\"{}\"", p.display())) }
            }
            "editconfig" => win::run("notepad.exe", &format!("\"{}\"", config::path().display())),
            "reload" => {
                self.cfg = config::load();
                self.use_config();
                if self.cfg.bar != self.bar_on { self.set_bar(self.cfg.bar) }
                for w in self.info.keys() { win::border(*w, if Some(*w) == active { self.cfg.active } else { self.cfg.inactive }) }
                self.apply();
                if self.cfg.errors.is_empty() { tray::notify("hyprwin", "Configuración recargada") }
            }
            "sysmenu" => {
                let c = self.mons[self.cur_mon].full.center();
                let before = win::foreground();
                if !tray::system_menu(c) { win::activate(before) }
            }
            "dumpbar" => { let _ = std::fs::write(config::dir().join("bar.txt"), bar::dump()); }
            "lock" => tray::lock(),
            "notifytime" => tray::notify_time(),
            "notifybattery" => tray::notify_battery(),
            "autostart" => tray::toggle_autostart(),
            "pause" => { let p = !input::PAUSED.load(Relaxed); input::PAUSED.store(p, Relaxed); tray::notify("hyprwin", if p { "Atajos en pausa" } else { "Atajos activos" }) }
            "exit" => { win::log(format!("{} salida: {}", tray::now(), if arg.is_empty() { "menú o atajo" } else { arg })); self.quit = true }
            _ => win::log(format!("acción desconocida: {cmd} {arg}")),
        }
    }
}
