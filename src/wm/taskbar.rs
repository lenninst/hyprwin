//! Barra propia: mostrarla, ocultar la de Windows y sus menús.
use super::*;

impl Wm {
    /// Muestra la barra propia y oculta la de Windows, o al revés.
    pub(super) fn set_bar(&mut self, on: bool) {
        self.bar_on = on;
        self.hide_taskbar(on);
        systray::enable(on);
        audio::enable(on);
        self.find_minimized();
        self.sync_bars();
        self.fit_area();
    }
    /// Sin la barra de Windows, las ventanas maximizadas deben llegar justo hasta la nuestra.
    pub(super) fn fit_area(&mut self) {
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
    pub(super) fn hide_taskbar(&mut self, hide: bool) {
        self.bar_hidden = hide;
        self.save_hidden();
        for t in win::taskbars() { win::show(t, !hide) }
    }
    pub(super) fn sync_bars(&mut self) {
        if !self.bar_on { return self.bars.clear() }
        self.bars.truncate(self.mons.len());
        for (i, m) in self.mons.iter().enumerate() {
            if let Some(b) = self.bars.get_mut(i) { b.place(m.full) } else { self.bars.push(Bar::new(m.full)) }
        }
        glass::refresh();
    }
    pub(super) fn icon(&mut self, w: Win) -> isize {
        *self.icons.entry(w).or_insert_with(|| win::window_icon(w))
    }
    /// Sin la barra de Windows, las minimizadas solo se pueden recuperar desde la nuestra.
    pub(super) fn find_minimized(&mut self) {
        self.minimized = win::windows().into_iter().filter(|w| win::iconic(*w) && win::visible(*w) && win::is_app(*w)).collect();
        self.minimized.sort();
    }
    pub(super) fn go_any(&mut self, w: Win) { if self.info.contains_key(&w) { self.goto(w) } else if win::exists(w) { win::restore(w) } }

    /// Va a la app que está sonando; si hay varias, deja elegir.
    pub(super) fn audio_menu(&mut self) {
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
    pub(super) fn menu_pos(&self) -> (i32, i32) {
        let p = win::cursor();
        let i = self.mon_at(p);
        (p.0, self.mons[i].full.y + self.bars.get(i).map_or(0, |b| b.h) + 4)
    }
    pub(super) fn more_icons(&mut self) {
        let v = systray::list();
        let names: Vec<String> = v.iter().map(|i| if i.tip.is_empty() { win::exe(i.hwnd) } else { i.tip.lines().next().unwrap_or("").replace('&', "&&") }).collect();
        let n = tray::popup(self.menu_pos(), 0, &names.iter().map(|n| (n.as_str(), false)).collect::<Vec<_>>());
        if let Some(i) = v.get(n.wrapping_sub(1)) { systray::click(i.hwnd, i.id, Click::Left) }
    }

    pub(super) fn update_bar(&mut self) {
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
}
