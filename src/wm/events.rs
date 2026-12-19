//! Eventos de Windows: aparición/desaparición de ventanas, arrastres y barrido periódico.
use super::*;

impl Wm {
    pub(super) fn sweep(&mut self) {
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

    pub(super) fn window_event(&mut self, k: u32, w: Win) {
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
                // Clic en el escritorio de otro monitor: ese pasa a ser el activo.
                // Si el escritorio lo enfocamos nosotros (workspace vacío), el ratón no cuenta.
                if self.want_desktop == 0 && ["Progman", "WorkerW"].contains(&win::class(fg).as_str()) {
                    let m = self.mon_at(win::cursor());
                    if m != self.cur_mon && !self.scratch { self.enter_monitor(m) }
                }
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

    pub(super) fn drag_move(&mut self, p: (i32, i32)) {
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
    pub(super) fn drop_at(&mut self, w: Win, resize: bool, p: (i32, i32)) {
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
}
