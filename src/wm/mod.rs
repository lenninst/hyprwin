//! Estado del gestor: workspaces, monitores, foco y acciones.
mod actions;
mod events;
mod focus;
mod layout;
mod taskbar;
mod windows;
mod workspaces;

use crate::{app::Ev, domain::{config::{self, Config}, tree::*, workspace::{self as wsid, PER, SCRATCH}}, platform::{input, systray::{self, Click}, tray, win}, services::{apps, audio}, ui::{bar::{self, Bar}, cover::Cover, glass, launcher}};
use std::{collections::{HashMap, HashSet}, ops::{Index, IndexMut}, sync::atomic::Ordering::Relaxed, time::{Duration, Instant}};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

/// Cuánto espera una ventana nueva, invisible, a estar colocada y pintada antes de mostrarse.
const REVEAL: Duration = Duration::from_millis(250);
/// Punto que obliga a dividir (nunca a entrar en un grupo) colocando a la derecha/abajo.
const FORCE_SPLIT: Option<(i32, i32)> = Some((i32::MAX, i32::MAX));

#[derive(Default)]
struct Workspace { tree: Tree, floating: Vec<Win>, full: Option<(Win, bool)>, last: Option<Win>, style: Style }
impl Workspace { fn empty(&self) -> bool { self.tree.first().is_none() && self.floating.is_empty() } }

/// Todos los workspaces: los de cada monitor, por id (ver `domain::workspace`), y el scratchpad.
#[derive(Default)]
struct Spaces { list: Vec<Workspace>, scratch: Workspace }
impl Index<usize> for Spaces {
    type Output = Workspace;
    fn index(&self, s: usize) -> &Workspace { if s == SCRATCH { &self.scratch } else { &self.list[s] } }
}
impl IndexMut<usize> for Spaces {
    fn index_mut(&mut self, s: usize) -> &mut Workspace { if s == SCRATCH { &mut self.scratch } else { &mut self.list[s] } }
}

struct Info {
    /// `auto`: flota solo porque su workspace está en estilo ventanas; `free`: dónde estaba al flotar así.
    auto: bool, free: Option<Rect>,
    ws: usize, floating: bool, pinned: bool, top: bool, alpha: bool,
    orig: Rect, was_zoomed: bool, frect: Option<Rect>, target: Option<Rect>, shown: Instant,
    /// Ventana nueva invisible hasta esta hora: así no se ve en blanco ni saltando hasta su hueco.
    reveal: Option<Instant>,
}
struct Drag { win: Win, resize: bool, start: (i32, i32), last: (i32, i32), rect: Rect }
enum Focus { None, Win(Win), Desktop }

pub struct Wm {
    ws: Spaces, mons: Vec<win::Mon>, cur_mon: usize, prev: usize, scratch: bool,
    /// Nombre del monitor dueño de cada bloque de workspaces; un monitor conserva su bloque al reconectarse.
    blocks: Vec<String>,
    info: HashMap<Win, Info>, hidden: HashMap<Win, Instant>, refused: HashSet<Win>,
    focused: Option<Win>, pending: Focus, want: Option<(Win, u8)>, want_desktop: u8, drag: Option<Drag>, hover: Win,
    gaps: bool, bar_hidden: bool, bar_on: bool, bars: Vec<Bar>, icons: HashMap<Win, isize>, origs: HashMap<Win, (Rect, bool)>, minimized: Vec<Win>,
    /// Área de trabajo que Windows daba a cada monitor (monitor, área) antes de ocultar su barra.
    areas: Vec<(Rect, Rect)>,
    /// Ventanas a las que quitamos el marco, con su estilo original.
    bare: HashMap<Win, u32>,
    /// Tapas sobre ventanas nuevas que aún no se han pintado (ver `ui::cover`).
    covers: HashMap<Win, Vec<Cover>>,
    titles: bool, cfg: Config, only_class: Option<String>, pub quit: bool,
}

fn dir(s: &str) -> Option<Dir> {
    Some(match s.trim() { "l" => Dir::L, "r" => Dir::R, "u" => Dir::U, "d" => Dir::D, _ => return None })
}

impl Wm {
    pub fn new() -> Wm {
        let mut wm = Wm {
            ws: Spaces::default(), mons: vec![], cur_mon: 0, prev: 0, scratch: false, blocks: vec![],
            info: HashMap::new(), hidden: HashMap::new(), refused: HashSet::new(), focused: None, pending: Focus::None, want: None, want_desktop: 0,
            drag: None, hover: 0, gaps: true, bar_hidden: false, bar_on: false, bars: vec![], icons: HashMap::new(), origs: HashMap::new(), minimized: vec![], areas: vec![], bare: HashMap::new(), covers: HashMap::new(), titles: false, cfg: config::load(),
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
    /// Monitor en el que se ve un workspace.
    fn mon_of(&self, s: usize) -> usize {
        if s == SCRATCH { return self.cur_mon }
        let name = &self.blocks[wsid::block(s)];
        self.mons.iter().position(|m| &m.name == name).unwrap_or(self.cur_mon)
    }
    /// Bloque de workspaces de un monitor.
    fn block_of(&self, m: usize) -> usize { self.blocks.iter().position(|b| *b == self.mons[m].name).unwrap_or(0) }
    /// El workspace `n` (desde 0) del monitor `m`.
    fn ws_on(&self, m: usize, n: usize) -> usize { wsid::id(self.block_of(m), n) }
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
        self.focused.and_then(|w| self.info.get(&w)).map(|i| i.ws).filter(|s| shown.contains(s) && (*s == SCRATCH || self.mon_of(*s) == self.cur_mon))
            .unwrap_or(if self.scratch { SCRATCH } else { self.mons[self.cur_mon].ws })
    }
    /// Ventanas de un workspace: primero las colocadas, después las sueltas.
    fn members(&self, s: usize) -> Vec<Win> {
        let ws = &self.ws[s];
        ws.tree.layout(Rect::default()).iter().map(|x| x.0).chain(ws.floating.iter().copied()).collect()
    }
    fn contains(&self, s: usize, w: Win) -> bool { self.info.get(&w).is_some_and(|i| i.ws == s) }
    fn active(&self) -> Option<Win> { self.focused.filter(|w| self.info.contains_key(w)) }
    fn mon_at(&self, p: (i32, i32)) -> usize { self.mons.iter().position(|m| m.full.contains(p.0, p.1)).unwrap_or(self.cur_mon) }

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

    pub fn cleanup(&mut self) {
        self.reveal(true);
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
}
