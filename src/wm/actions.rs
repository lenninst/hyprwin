//! Acciones de los atajos (`bind = ..., accion, argumento`).
use super::*;

impl Wm {
    pub(super) fn exec(&self, a: &str) { let (f, p) = win::split_cmd(a); if !f.is_empty() { win::run(f, p) } }

    /// Todas las ventanas visibles con su rectángulo lógico.
    pub(super) fn rects(&self) -> Vec<(Win, Rect)> {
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
            // Como en Hyprland: `pid:N` o `class:programa.exe`.
            "focuswindow" => {
                let a = arg.trim();
                let hit = |w: Win| match a.split_once(':') {
                    Some(("pid", n)) => n.trim().parse() == Ok(win::pid(w)),
                    Some(("class", e)) => win::exe(w) == e.trim().to_lowercase(),
                    _ => false,
                };
                if let Some(w) = self.info.keys().copied().find(|w| hit(*w)) { self.goto(w) }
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
            "focusmonitor" => if let Some(m) = self.target_mon(if arg.trim().is_empty() { "+1" } else { arg }) { self.focus_monitor(m) },
            "movewindowtomonitor" => if let (Some(w), Some(m)) = (active, self.target_mon(arg)) { self.move_to_monitor(w, m, None) },
            "cyclenext" => {
                let ws = &self.ws[s];
                let v: Vec<Win> = ws.tree.layout(self.area(s)).iter().map(|x| x.0).chain(ws.floating.iter().copied()).collect();
                if v.is_empty() { return }
                let i = active.and_then(|w| v.iter().position(|x| *x == w)).unwrap_or(0);
                self.focus(v[(i + if arg == "prev" { v.len() - 1 } else { 1 }) % v.len()]);
            }
            // `movewindow, mon:X`: lleva la ventana a otro monitor (X: l/r/u/d, +1/-1 o su número).
            "movewindow" if arg.trim().starts_with("mon:") => {
                if let (Some(w), Some(m)) = (active, self.target_mon(&arg.trim()[4..])) { self.move_to_monitor(w, m, None) }
            }
            "movefocus" | "swapwindow" | "movewindow" | "moveintogroup" => {
                let Some(d) = dir(arg) else { return };
                let all = self.rects();
                let Some(w) = active else {
                    // Workspace vacío: el foco salta al monitor de al lado, tenga o no ventanas.
                    if cmd == "movefocus" {
                        match self.mon_toward(self.cur_mon, d) { Some(m) => self.focus_monitor(m), None => if let Some(x) = all.first() { self.focus(x.0) } }
                    }
                    return;
                };
                let Some(r) = all.iter().find(|x| x.0 == w).map(|x| x.1) else { return };
                let a = self.info[&w].ws;
                let Some(n) = neighbor(r, d, &all) else {
                    // Nada en esa dirección en este monitor: pasar al monitor vecino aunque esté vacío.
                    let Some(m) = self.mon_toward(self.mon_of(a), d) else { return };
                    match cmd {
                        "movefocus" => self.focus_monitor(m),
                        "swapwindow" | "movewindow" => self.move_to_monitor(w, m, None),
                        _ => {}
                    }
                    return;
                };
                let b = self.info[&n].ws;
                let tiled = !self.info[&w].floating && !self.info[&n].floating;
                match cmd {
                    "movefocus" => self.focus(n),
                    "swapwindow" | "movewindow" if tiled && a == b => { self.ws[a].tree.swap(w, n); self.apply() }
                    // Entre monitores: la ventana pasa al workspace vecino, junto a la de ese borde.
                    "swapwindow" | "movewindow" if a != b => self.move_to_monitor(w, self.mon_of(b), Some(n)),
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
                let s = arg.split_whitespace().find_map(|x| x.parse::<usize>().ok()).filter(|n| *n < self.ws.list.len()).unwrap_or(s);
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
                // En el monitor que tiene el ratón.
                launcher::toggle(self.mons[self.mon_at(win::cursor())].full);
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
                let c = self.mons[self.mon_at(win::cursor())].full.center();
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
