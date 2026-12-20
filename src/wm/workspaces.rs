//! Workspaces y monitores. Cada monitor tiene su propio bloque de workspaces (ver `domain::workspace`).
use super::*;

impl Wm {
    /// Muestra el workspace `n` en su monitor y pasa el foco a él.
    pub(super) fn switch(&mut self, n: usize) {
        let m = self.mon_of(n);
        // Un workspace de un monitor desconectado no se puede mostrar en otro.
        if n != SCRATCH && self.block_of(m) != wsid::block(n) { return }
        let cur = self.mons[self.cur_mon].ws;
        self.scratch = false;
        let old = self.mons[m].ws;
        if old != n {
            // Las ventanas fijas siguen al monitor de un workspace a otro.
            let pins: Vec<Win> = self.ws[old].floating.iter().copied().filter(|w| self.info[w].pinned).collect();
            self.mons[m].ws = n;
            let last = self.ws[n].last;
            for w in pins { self.detach(w); self.attach(w, n, None) }
            if last.is_some() { self.ws[n].last = last }
        }
        self.cur_mon = m;
        if n != cur { self.prev = cur }
        self.focus_ws(n);
        self.apply();
    }
    /// Workspace al que se refiere el argumento de una acción. Los números son del monitor activo.
    pub(super) fn target_ws(&self, a: &str) -> Option<usize> {
        let a = a.trim();
        if a.starts_with("special") { return Some(SCRATCH) }
        if a == "previous" { return Some(self.prev) }
        // Id absoluto: lo usa la barra, que sabe de qué monitor es cada número.
        if let Some(k) = a.strip_prefix("id:") { return k.parse().ok().filter(|k| *k < self.ws.list.len()) }
        let cur = self.mons[self.cur_mon].ws;
        if let Some(d) = a.strip_prefix('e') {
            let d: i32 = d.parse().ok()?;
            let open: Vec<usize> = wsid::range(wsid::block(cur)).filter(|s| *s == cur || !self.ws[*s].empty()).collect();
            let i = open.iter().position(|s| *s == cur)? as i32;
            return Some(open[(i + d).rem_euclid(open.len() as i32) as usize]);
        }
        a.parse::<usize>().ok().filter(|n| (1..=PER).contains(n)).map(|n| self.ws_on(self.cur_mon, n - 1))
    }
    pub(super) fn move_to(&mut self, w: Win, s: usize, follow: bool) {
        let old = self.info[&w].ws;
        if old == s { return }
        let from = self.mons[self.mon_of(old)].full;
        let floats = self.info[&w].floating;
        self.detach(w);
        self.attach(w, s, None);
        // Si cambió de tiling a suelta, ya está colocada en su destino.
        if floats { self.translate(&[w], from, self.mons[self.mon_of(s)].full) }
        if follow { self.switch(s) } else { self.focus_ws(old); self.apply() }
    }
    /// Lleva ventanas flotantes a la misma posición relativa en otro monitor.
    pub(super) fn translate(&self, wins: &[Win], from: Rect, to: Rect) {
        if from == to { return }
        for w in wins.iter().filter(|w| self.info[w].floating) {
            let r = win::rect(*w);
            win::place(*w, Rect { x: r.x - from.x + to.x, y: r.y - from.y + to.y, w: r.w.min(to.w), h: r.h.min(to.h) }, None);
        }
    }
    /// Monitor vecino en una dirección.
    pub(super) fn mon_toward(&self, m: usize, d: Dir) -> Option<usize> {
        let rects: Vec<(Win, Rect)> = self.mons.iter().enumerate().map(|(i, m)| (i as Win, m.full)).collect();
        neighbor(self.mons[m].full, d, &rects).map(|b| b as usize)
    }
    /// Monitor según el argumento: `l`/`r`/`u`/`d`, `+1`/`-1` o su número desde 1.
    pub(super) fn target_mon(&self, a: &str) -> Option<usize> {
        let a = a.trim();
        if let Some(d) = dir(a) { return self.mon_toward(self.cur_mon, d) }
        let n = self.mons.len() as i32;
        if a.starts_with(['+', '-']) { return a.parse::<i32>().ok().map(|d| (self.cur_mon as i32 + d).rem_euclid(n) as usize) }
        a.parse::<usize>().ok().filter(|i| (1..=self.mons.len()).contains(i)).map(|i| i - 1)
    }
    /// Lleva una ventana al workspace visible de otro monitor y la sigue. `near`: colocarla junto a esa ventana.
    pub(super) fn move_to_monitor(&mut self, w: Win, m: usize, near: Option<Win>) {
        let s = self.info[&w].ws;
        if s == SCRATCH || m == self.mon_of(s) { return }
        let to = self.mons[m].ws;
        if near.is_some() { self.ws[to].last = near }
        self.move_to(w, to, true);
    }
    /// Pasa el foco a otro monitor aunque su workspace esté vacío.
    pub(super) fn focus_monitor(&mut self, m: usize) {
        self.cur_mon = m;
        self.scratch = false;
        self.focus_ws(self.mons[m].ws);
        self.apply();
    }
    /// Lleva todas las ventanas del workspace actual al mismo número del monitor vecino.
    pub(super) fn move_ws_to_monitor(&mut self, d: Dir) {
        let a = self.cur_mon;
        let Some(b) = self.mon_toward(a, d) else { return };
        let s = self.mons[a].ws;
        let to = self.ws_on(b, wsid::local(s));
        // El estilo viaja con el workspace; se pone antes de que lleguen las ventanas.
        let style = self.ws[s].style;
        if self.ws[to].style != style { self.set_style(to, style) }
        let wins = self.members(s);
        for w in &wins { self.detach(*w); self.attach(*w, to, None) }
        self.translate(&wins, self.mons[a].full, self.mons[b].full);
        self.switch(to);
    }
    /// Relee los monitores. Uno nuevo recibe su bloque de workspaces; las ventanas de uno desconectado
    /// pasan al mismo número de workspace del primer monitor.
    pub(super) fn refresh_monitors(&mut self) {
        let new = win::monitors();
        if new.is_empty() { return }
        let old = std::mem::replace(&mut self.mons, new);
        for m in 0..self.mons.len() {
            let name = self.mons[m].name.clone();
            let b = self.blocks.iter().position(|x| *x == name).unwrap_or_else(|| {
                self.blocks.push(name.clone());
                let style = self.cfg.default_style;
                self.ws.list.extend((0..PER).map(|_| Workspace { style, ..Default::default() }));
                self.blocks.len() - 1
            });
            self.mons[m].ws = old.iter().find(|o| o.name == name).map_or(wsid::id(b, 0), |o| o.ws);
        }
        self.cur_mon = self.cur_mon.min(self.mons.len() - 1);
        let alive: Vec<usize> = (0..self.mons.len()).map(|m| self.block_of(m)).collect();
        for b in (0..self.blocks.len()).filter(|b| !alive.contains(b)) {
            let from = old.iter().find(|o| o.name == self.blocks[b]).map(|o| o.full);
            for n in 0..PER {
                let to = self.ws_on(0, n);
                let wins = self.members(wsid::id(b, n));
                for w in &wins { self.detach(*w); self.attach(*w, to, None) }
                if let Some(f) = from { self.translate(&wins, f, self.mons[0].full) }
            }
        }
        if self.prev != SCRATCH && !alive.contains(&wsid::block(self.prev)) { self.prev = self.mons[self.cur_mon].ws }
        self.sync_bars();
    }
}
