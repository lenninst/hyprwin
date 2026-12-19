//! Qué ventanas gestionamos y cómo entran y salen de un workspace.
use super::*;

impl Wm {
    /// None = no la gestionamos; Some(true) = flotante.
    pub(super) fn classify(&mut self, w: Win) -> Option<bool> {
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
        // Diálogos, avisos, instaladores y ventanas secundarias flotan en vez de ocupar un hueco del tiling:
        // sin borde redimensionable, sin botón de maximizar, con marco de diálogo o dependientes de otra ventana.
        let dialog = class == "#32770" || ex & WS_EX_DLGMODALFRAME != 0 || win::owned(w) || st & WS_MAXIMIZEBOX == 0;
        // Y las pequeñas, por el tamaño con el que se abrieron (no el de su hueco si ya estuvieron colocadas).
        let size = self.origs.get(&w).map_or(r, |o| o.0);
        let area = self.mons[self.mon_at(size.center())].work;
        let small = size.w * 5 < area.w * 2 && size.h * 2 < area.h;
        let mut float = st & WS_THICKFRAME == 0 || dialog || small;
        match self.rule(w, &title, &class, &["float", "tile", "ignore"]).as_deref() {
            Some("ignore") => return None,
            Some("float") => float = true,
            Some("tile") => float = false,
            _ => {}
        }
        if !win::controllable(w) { self.refused.insert(w); return None }
        Some(float)
    }
    pub(super) fn rule(&self, w: Win, title: &str, class: &str, kinds: &[&str]) -> Option<String> {
        let exe = if self.cfg.rules.iter().any(|r| r.field == "exe") { win::exe(w) } else { String::new() };
        self.cfg.rules.iter().find(|r| kinds.iter().any(|k| r.action.starts_with(k)) && match r.field.as_str() {
            "exe" => exe == r.value, "class" => class == r.value, _ => title.contains(&r.value),
        }).map(|r| r.action.clone())
    }

    /// Permiso de administrador (UAC) aplazado. Si quien lo pide no está en primer plano, Windows no oscurece
    /// la pantalla: deja un botón parpadeante en la barra de tareas, que con la nuestra no se ve. Activar esa
    /// ventana hace que Windows muestre ya el aviso. Devuelve si `w` es una de ellas.
    pub(super) fn elevation_prompt(&mut self, w: Win) -> bool {
        const CLASSES: [&str; 2] = ["$$$Secure UAP Dummy Window Class For Interim Dialog", "Credential Dialog Xaml Host"];
        if !CLASSES.contains(&win::class(w).as_str()) { return false }
        // Una sola vez por ventana: el barrido periódico no debe robar el foco una y otra vez.
        if win::visible(w) && self.refused.insert(w) {
            win::log(format!("{} aviso de administrador aplazado: lo muestro", tray::now()));
            win::restore(w);
        }
        true
    }

    pub(super) fn manage(&mut self, w: Win, initial: bool) {
        if self.info.contains_key(&w) || self.elevation_prompt(w) { return }
        let Some(floating) = self.classify(w) else { return };
        // Cuanto antes: muchas apps (Alacritty, por ejemplo) se muestran en blanco antes de su primer fotograma.
        // Las que ya son translúcidas por su cuenta no se tocan, porque quitarles el estilo las rompería.
        let fade = !initial && !self.origs.contains_key(&w) && win::ex_style(w) & WS_EX_LAYERED == 0;
        if fade {
            // Primero la tapa, que aparece al instante; ocultarla espera a que la app atienda el mensaje.
            self.covers.insert(w, vec![Cover::new(win::raw_rect(w))]);
            win::alpha(w, Some(0));
        }
        let ruled = self.rule(w, &win::title(w).to_lowercase(), &win::class(w).to_lowercase(), &["workspace"])
            .and_then(|a| a[9..].trim().parse::<usize>().ok()).filter(|n| (1..=PER).contains(n)).map(|n| n - 1);
        let orig = win::rect(w);
        // Al arrancar, y al volver de minimizada, cada ventana se queda en el monitor donde está;
        // las nuevas se abren en el monitor que tiene el ratón.
        let new = !initial && !self.origs.contains_key(&w);
        let m = if new { self.mon_at(win::cursor()) } else { self.mon_at(orig.center()) };
        let s = match ruled {
            Some(n) => self.ws_on(m, n),
            None if self.scratch && self.mon_of(SCRATCH) == m && !initial => SCRATCH,
            None => self.mons[m].ws,
        };
        // El tamaño original es el de la primera vez: minimizar y restaurar no debe cambiarlo.
        let (orig, was_zoomed) = *self.origs.entry(w).or_insert((orig, win::zoomed(w)));
        self.info.insert(w, Info { auto: false, free: None, ws: s, floating, pinned: false, top: false, alpha: false, orig, was_zoomed,
            frect: None, target: None, shown: Instant::now(), reveal: fade.then(Instant::now) });
        self.ws[s].full = None;
        self.attach(w, s, None);
        // Una flotante que la app abrió en otro monitor se centra en el suyo.
        if new && floating && self.mon_at(orig.center()) != m {
            let a = self.work(s);
            let (fw, fh) = (orig.w.min(a.w), orig.h.min(a.h));
            win::place(w, Rect { x: a.x + (a.w - fw) / 2, y: a.y + (a.h - fh) / 2, w: fw, h: fh }, None);
        }
        win::border(w, self.cfg.inactive);
        if initial { return }
        if self.shown().contains(&s) { self.pending = Focus::Win(w); self.set_focus(w); self.apply() } else { self.switch(s) }
    }

    pub(super) fn unmanage(&mut self, w: Win) {
        if !self.info.contains_key(&w) { return }
        let s = self.info[&w].ws;
        // Si deja de estar gestionada antes de mostrarse, que no se quede invisible.
        if self.info[&w].reveal.is_some() && win::exists(w) { win::alpha(w, None) }
        self.covers.remove(&w);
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

    pub(super) fn detach(&mut self, w: Win) {
        let Some(s) = self.info.get(&w).map(|i| i.ws) else { return };
        let ws = &mut self.ws[s];
        let near = if ws.tree.leaf(w).is_some() { ws.tree.remove(w) } else { None };
        ws.floating.retain(|x| *x != w);
        if ws.full.is_some_and(|f| f.0 == w) { ws.full = None }
        if ws.last == Some(w) { ws.last = near }
    }
    pub(super) fn attach(&mut self, w: Win, s: usize, cursor: Option<(i32, i32)>) {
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

    pub(super) fn reframe(&mut self, w: Win) { if let Some(st) = self.bare.remove(&w) { win::frame(w, Some(st)) } }
    /// Quita la barra de título a las ventanas colocadas y se la devuelve a las sueltas.
    pub(super) fn title_bars(&mut self, shown: &[Win]) {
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
    pub(super) fn float_size(&self, w: Win, area: Rect) -> (i32, i32) {
        let o = self.info[&w].orig;
        if o.w < area.w * 9 / 10 && o.h < area.h * 9 / 10 && o.w > 200 && o.h > 150 { (o.w, o.h) } else { (area.w * 6 / 10, area.h * 7 / 10) }
    }
    /// Coloca una ventana en un workspace de ventanas sueltas. Si ya está bien donde está, no la toca.
    pub(super) fn let_loose(&self, w: Win, s: usize, tiled: bool) {
        let area = self.work(s);
        let fits = |r: Rect| r.x >= area.x && r.y >= area.y && r.x + r.w <= area.x + area.w && r.y + r.h <= area.y + area.h;
        if !tiled && !win::zoomed(w) && fits(win::rect(w)) { return }
        let (dw, dh) = self.float_size(w, area);
        let n = self.ws[s].floating.len() as i32 % 8;
        let cascade = Rect { x: area.x + (40 + 36 * n).min(area.w - dw), y: area.y + (24 + 36 * n).min(area.h - dh), w: dw, h: dh };
        win::place(w, self.info[&w].free.filter(|r| fits(*r)).unwrap_or(cascade), None);
    }
    pub(super) fn set_style(&mut self, s: usize, style: Style) {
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

    pub(super) fn set_floating(&mut self, w: Win, on: bool, pin: bool) {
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
}
