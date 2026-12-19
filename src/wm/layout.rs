//! Aplica el estado a las ventanas reales y lo guarda para el guardián.
use super::*;

impl Wm {
    pub(super) fn apply(&mut self) {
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
                        // Ventana nueva aún sin pintar: tapar su sitio antes de llevarla, o se vería en blanco allí.
                        if i.reveal.is_some() && i.target != Some(*r) { if let Some(v) = self.covers.get_mut(w) { v.push(Cover::new(*r)) } }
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
        tray::workspace(wsid::local(self.mons[self.cur_mon].ws) + 1);
        self.update_bar();
        tray::settle_soon();
    }

    /// Lista de ventanas ocultas en disco: el proceso guardián las recupera si hyprwin muere.
    pub(super) fn save_hidden(&self) {
        let mut v: Vec<Win> = self.hidden.keys().copied().collect();
        if self.bar_hidden { v.extend(win::taskbars()) }
        let text: String = v.iter().map(|w| format!("{w} {}\n", win::pid(*w))).collect();
        let text = self.bare.iter().fold(text, |t, (w, st)| t + &format!("frame {w} {} {st}\n", win::pid(*w)));
        let text = self.areas.iter().fold(text, |t, (_, a)| t + &format!("area {} {} {} {}\n", a.x, a.y, a.w, a.h));
        let text = self.info.iter().filter(|(_, i)| i.reveal.is_some()).fold(text, |t, (w, _)| t + &format!("alpha {w} {}\n", win::pid(*w)));
        if let Err(e) = std::fs::write(config::dir().join("hidden.txt"), text) { win::log(format!("no pude guardar hidden.txt: {e}")) }
    }

    /// Segunda pasada: algunas apps ajustan su tamaño tarde (DPI, restaurar maximizado).
    /// Muestra las ventanas nuevas que ya tuvieron tiempo de colocarse y pintarse. `all`: todas ya.
    pub(super) fn reveal(&mut self, all: bool) {
        let mut waiting = false;
        for (w, i) in self.info.iter_mut() {
            let Some(t) = i.reveal else { continue };
            if all || t.elapsed() >= REVEAL { i.reveal = None; win::alpha(*w, None); self.covers.remove(w); } else { waiting = true }
        }
        if waiting { tray::settle_soon() }
    }
    pub(super) fn settle(&mut self) {
        if self.drag.is_some() { return }
        self.check_focus();
        self.reveal(false);
        let shown = self.shown();
        for (w, i) in &self.info {
            if let Some(t) = i.target.filter(|_| shown.contains(&i.ws)) { if win::rect(*w) != t { win::place(*w, t, None) } }
        }
        self.update_bar();
    }
}
