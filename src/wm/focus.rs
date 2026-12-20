//! Foco: qué ventana lo tiene y cómo insistir cuando Windows no lo concede.
use super::*;

impl Wm {
    pub(super) fn set_focus(&mut self, w: Win) {
        let Some(s) = self.info.get(&w).map(|i| i.ws) else { return };
        if let Some(old) = self.focused.filter(|o| *o != w && self.info.contains_key(o)) { win::border(old, self.cfg.inactive) }
        win::border(w, self.cfg.active);
        self.focused = Some(w);
        if s != SCRATCH { self.cur_mon = self.mon_of(s) }
        self.ws[s].last = Some(w);
        if let Some(l) = self.ws[s].tree.leaf_mut(w) { if let Some(i) = l.wins.iter().position(|x| *x == w) { l.active = i } }
        tray::workspace(wsid::local(self.mons[self.cur_mon].ws) + 1);
    }
    pub(super) fn focus(&mut self, w: Win) { self.set_focus(w); self.activate(w); tray::settle_soon() }
    pub(super) fn activate(&mut self, w: Win) { self.want = Some((w, 3)); self.want_desktop = 0; win::activate(w) }
    /// Si Windows no nos concedió el foco pedido, insistir unas pocas veces.
    pub(super) fn check_focus(&mut self) {
        // Tras un menú, nuestra ventana oculta no debe quedarse con el teclado.
        if win::foreground() == crate::app::main_hwnd() as Win {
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
    /// Hace activo un monitor sin ventanas: quita el foco a la ventana del otro.
    pub(super) fn enter_monitor(&mut self, m: usize) {
        if let Some(old) = self.active() { win::border(old, self.cfg.inactive) }
        self.focused = None;
        self.cur_mon = m;
        tray::workspace(wsid::local(self.mons[m].ws) + 1);
        self.update_bar();
    }
    /// Elige qué ventana recibe el foco en un workspace; se aplica dentro de `apply`.
    pub(super) fn focus_ws(&mut self, s: usize) {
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
    pub(super) fn goto(&mut self, w: Win) {
        let Some(s) = self.info.get(&w).map(|i| i.ws) else { return };
        self.ws[s].last = Some(w);
        if s == SCRATCH { self.scratch = true; self.focus_ws(s); self.apply() }
        else if self.shown().contains(&s) { self.focus(w) }
        else { self.switch(s) }
    }

    pub(super) fn hovered(&mut self) {
        let p = win::cursor();
        let w = win::at_point(p);
        // Sobre un monitor vacío no hay ventana que enfocar, pero los atajos deben ir a él.
        let m = self.mon_at(p);
        if m != self.cur_mon && !self.scratch && !self.info.contains_key(&w) && self.ws[self.mons[m].ws].empty() { self.enter_monitor(m) }
        if w == self.hover { return }
        // Si hay un menú abierto, no damos la ventana por visitada: al cerrarse el menú,
        // el siguiente movimiento dentro de ella le dará el foco.
        if !self.may_steal() { return }
        self.hover = w;
        // Entre ventanas sueltas, enfocar las trae al frente: hacerlo al pasar el ratón sería un baile.
        let busy = input::down(1) || input::down(2) || self.info.get(&w).is_some_and(|i| self.ws[i.ws].style == Style::Float);
        if !busy && self.info.contains_key(&w) && self.focused != Some(w) { self.focus(w) }
    }

    /// ¿Puede el ratón quitarle el foco a lo que lo tiene? Sí a nuestras ventanas, al escritorio y a la
    /// barra; no a menús, al Inicio ni a otras ventanas emergentes, que se cerrarían al pasar por encima.
    fn may_steal(&self) -> bool {
        let fg = win::foreground();
        fg == 0 || self.info.contains_key(&fg) || self.hidden.contains_key(&fg)
            || ["Progman", "WorkerW", "HyprwinBar"].contains(&win::class(fg).as_str())
    }
}
