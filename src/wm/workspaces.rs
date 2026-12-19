//! Workspaces y monitores.
use super::*;

impl Wm {
    pub(super) fn switch(&mut self, n: usize) {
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
    pub(super) fn target_ws(&self, a: &str) -> Option<usize> {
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
    pub(super) fn move_to(&mut self, w: Win, s: usize, follow: bool) {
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
    pub(super) fn translate(&self, wins: &[Win], from: Rect, to: Rect) {
        if from == to { return }
        for w in wins.iter().filter(|w| self.info[w].floating) {
            let r = win::rect(*w);
            win::place(*w, Rect { x: r.x - from.x + to.x, y: r.y - from.y + to.y, w: r.w.min(to.w), h: r.h.min(to.h) }, None);
        }
    }
    pub(super) fn move_ws_to_monitor(&mut self, d: Dir) {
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
    pub(super) fn refresh_monitors(&mut self) {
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
}
