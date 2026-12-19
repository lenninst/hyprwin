//! Árbol dwindle: lógica pura, sin Win32.
pub type Win = isize;

#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Rect { pub x: i32, pub y: i32, pub w: i32, pub h: i32 }

impl Rect {
    pub fn shrink(self, n: i32) -> Rect {
        Rect { x: self.x + n, y: self.y + n, w: (self.w - 2 * n).max(1), h: (self.h - 2 * n).max(1) }
    }
    pub fn contains(self, x: i32, y: i32) -> bool {
        x >= self.x && y >= self.y && x < self.x + self.w && y < self.y + self.h
    }
    pub fn center(self) -> (i32, i32) { (self.x + self.w / 2, self.y + self.h / 2) }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Dir { L, R, U, D }

/// Estilo de ventanas de un workspace.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum Style { #[default] Dwindle, Grid, Float }
impl Style {
    pub fn next(self) -> Style { match self { Style::Dwindle => Style::Grid, Style::Grid => Style::Float, Style::Float => Style::Dwindle } }
}

#[derive(Debug)]
pub struct Leaf { pub wins: Vec<Win>, pub active: usize, pub group: bool }

#[derive(Debug)]
pub struct Split { horiz: bool, ratio: f32, a: Node, b: Node }

#[derive(Debug)]
pub enum Node { Leaf(Leaf), Split(Box<Split>) }

#[derive(Default, Debug)]
pub struct Tree { root: Option<Node>, pub grid: bool }

impl Split {
    fn rects(&self, r: Rect) -> (Rect, Rect) {
        if self.horiz {
            let w = (r.w as f32 * self.ratio) as i32;
            (Rect { w, ..r }, Rect { x: r.x + w, w: r.w - w, ..r })
        } else {
            let h = (r.h as f32 * self.ratio) as i32;
            (Rect { h, ..r }, Rect { y: r.y + h, h: r.h - h, ..r })
        }
    }
}

impl Node {
    fn single(w: Win) -> Node { Node::Leaf(Leaf { wins: vec![w], active: 0, group: false }) }

    fn leaf(&self, w: Win) -> Option<&Leaf> {
        match self {
            Node::Leaf(l) => l.wins.contains(&w).then_some(l),
            Node::Split(s) => s.a.leaf(w).or_else(|| s.b.leaf(w)),
        }
    }
    fn leaf_mut(&mut self, w: Win) -> Option<&mut Leaf> {
        match self {
            Node::Leaf(l) => if l.wins.contains(&w) { Some(l) } else { None },
            Node::Split(s) => if s.a.leaf(w).is_some() { s.a.leaf_mut(w) } else { s.b.leaf_mut(w) },
        }
    }
    fn first(&self) -> Win {
        match self { Node::Leaf(l) => l.wins[l.active], Node::Split(s) => s.a.first() }
    }
    fn last(&self) -> Win {
        match self { Node::Leaf(l) => l.wins[l.active], Node::Split(s) => s.b.last() }
    }
    fn layout(&self, r: Rect, out: &mut Vec<(Win, Rect)>) {
        match self {
            Node::Leaf(l) => out.extend(l.wins.iter().map(|w| (*w, r))),
            Node::Split(s) => {
                let (ra, rb) = s.rects(r);
                s.a.layout(ra, out);
                s.b.layout(rb, out);
            }
        }
    }
    fn leaves<'a>(&'a self, out: &mut Vec<&'a Leaf>) {
        match self { Node::Leaf(l) => out.push(l), Node::Split(s) => { s.a.leaves(out); s.b.leaves(out) } }
    }
    /// Sustituye la hoja que contiene `at` por una división con la ventana nueva.
    fn split_at(self, at: Win, new: Win, horiz: bool, new_first: bool) -> Node {
        match self {
            Node::Leaf(l) if l.wins.contains(&at) => {
                let (old, new) = (Node::Leaf(l), Node::single(new));
                let (a, b) = if new_first { (new, old) } else { (old, new) };
                Node::Split(Box::new(Split { horiz, ratio: 0.5, a, b }))
            }
            Node::Leaf(l) => Node::Leaf(l),
            Node::Split(s) => {
                let Split { horiz: h, ratio, a, b } = *s;
                Node::Split(Box::new(Split {
                    horiz: h, ratio,
                    a: a.split_at(at, new, horiz, new_first),
                    b: b.split_at(at, new, horiz, new_first),
                }))
            }
        }
    }
    /// Devuelve (árbol restante, ventana vecina a la que pasar el foco).
    fn remove(self, w: Win) -> (Option<Node>, Option<Win>) {
        match self {
            Node::Leaf(mut l) => {
                let Some(i) = l.wins.iter().position(|x| *x == w) else { return (Some(Node::Leaf(l)), None) };
                l.wins.remove(i);
                if l.wins.is_empty() { return (None, None) }
                if l.active > i || l.active >= l.wins.len() { l.active -= 1 }
                let n = l.wins[l.active];
                (Some(Node::Leaf(l)), Some(n))
            }
            Node::Split(s) => {
                let Split { horiz, ratio, a, b } = *s;
                let (a, b, near) = if a.leaf(w).is_some() {
                    let (a, n) = a.remove(w);
                    let n = n.or_else(|| Some(b.first()));
                    (a, Some(b), n)
                } else if b.leaf(w).is_some() {
                    let (b, n) = b.remove(w);
                    let n = n.or_else(|| Some(a.last()));
                    (Some(a), b, n)
                } else {
                    (Some(a), Some(b), None)
                };
                let node = match (a, b) {
                    (Some(a), Some(b)) => Some(Node::Split(Box::new(Split { horiz, ratio, a, b }))),
                    (a, b) => a.or(b),
                };
                (node, near)
            }
        }
    }
    fn toggle(&mut self, w: Win) -> bool {
        let Node::Split(s) = self else { return false };
        let in_a = s.a.leaf(w).is_some();
        let is_leaf = matches!(if in_a { &s.a } else { &s.b }, Node::Leaf(_));
        if is_leaf { s.horiz = !s.horiz; return true }
        if in_a { s.a.toggle(w) } else { s.b.toggle(w) }
    }
    fn resize(&mut self, w: Win, delta: i32, horiz: bool, want_a: Option<bool>, r: Rect) -> bool {
        let Node::Split(s) = self else { return false };
        let (ra, rb) = s.rects(r);
        let in_a = s.a.leaf(w).is_some();
        let done = if in_a { s.a.resize(w, delta, horiz, want_a, ra) } else { s.b.resize(w, delta, horiz, want_a, rb) };
        if done { return true }
        if s.horiz != horiz || want_a.is_some_and(|x| x != in_a) { return false }
        let total = if horiz { r.w } else { r.h }.max(1) as f32;
        s.ratio = (s.ratio + delta as f32 / total).clamp(0.1, 0.9);
        true
    }
    fn swap(&mut self, x: Win, y: Win) {
        match self {
            Node::Leaf(l) => for w in &mut l.wins {
                if *w == x { *w = y } else if *w == y { *w = x }
            },
            Node::Split(s) => { s.a.swap(x, y); s.b.swap(x, y) }
        }
    }
}

impl Tree {
    pub fn leaf(&self, w: Win) -> Option<&Leaf> { self.root.as_ref()?.leaf(w) }
    pub fn leaf_mut(&mut self, w: Win) -> Option<&mut Leaf> { self.root.as_mut()?.leaf_mut(w) }
    pub fn first(&self) -> Option<Win> { self.root.as_ref().map(|r| r.first()) }
    pub fn layout(&self, area: Rect) -> Vec<(Win, Rect)> {
        let mut v = vec![];
        let Some(r) = &self.root else { return v };
        if !self.grid { r.layout(area, &mut v); return v }
        let mut leaves = vec![];
        r.leaves(&mut leaves);
        for (l, r) in leaves.iter().zip(grid(leaves.len(), area)) { v.extend(l.wins.iter().map(|w| (*w, r))) }
        v
    }
    /// Inserta junto a `at`. `cursor` decide el lado al soltar con el ratón; si no, derecha/abajo.
    pub fn insert(&mut self, new: Win, at: Option<Win>, area: Rect, cursor: Option<(i32, i32)>) {
        let Some(root) = self.root.take() else { self.root = Some(Node::single(new)); return };
        let at = at.filter(|a| root.leaf(*a).is_some()).unwrap_or_else(|| root.last());
        self.root = Some(root);
        if cursor.is_none() {
            if let Some(l) = self.leaf_mut(at).filter(|l| l.group) {
                l.active += 1;
                l.wins.insert(l.active, new);
                return;
            }
        }
        let find = |v: Vec<(Win, Rect)>| v.iter().find(|x| x.0 == at).map(|x| x.1).unwrap_or(area);
        let mut inner = vec![];
        if let Some(n) = &self.root { n.layout(area, &mut inner) }
        let r = find(inner);
        let split = r.w >= r.h;
        // En rejilla solo importa el orden: antes o después de la ventana bajo el cursor.
        let (r, horiz) = if self.grid { (find(self.layout(area)), true) } else { (r, split) };
        let first = cursor.is_some_and(|(x, y)| { let c = r.center(); if horiz { x < c.0 } else { y < c.1 } });
        self.root = self.root.take().map(|n| n.split_at(at, new, split, first));
    }
    pub fn remove(&mut self, w: Win) -> Option<Win> {
        let (n, near) = self.root.take()?.remove(w);
        self.root = n;
        near
    }
    pub fn toggle_split(&mut self, w: Win) {
        if !self.grid && self.leaf(w).is_some() { if let Some(r) = &mut self.root { r.toggle(w); } }
    }
    pub fn swap(&mut self, a: Win, b: Win) { if let Some(r) = &mut self.root { r.swap(a, b) } }
    /// Mueve el borde compartido. `want_a`: Some(true)=borde derecho/inferior, Some(false)=izquierdo/superior.
    pub fn resize(&mut self, w: Win, delta: i32, horiz: bool, want_a: Option<bool>, area: Rect) {
        if delta == 0 || self.grid || self.leaf(w).is_none() { return }
        if let Some(r) = &mut self.root {
            if !r.resize(w, delta, horiz, want_a, area) { r.resize(w, delta, horiz, None, area); }
        }
    }
}

/// Reparte `n` celdas iguales; la última fila se estira para no dejar huecos.
fn grid(n: usize, r: Rect) -> Vec<Rect> {
    if n == 0 { return vec![] }
    let root = (n as f32).sqrt();
    let cols = if r.w >= r.h { root.ceil() } else { root.round() }.max(1.0) as usize;
    let rows = n.div_ceil(cols);
    let cut = |len: i32, i: usize, of: usize| len * i as i32 / of as i32;
    (0..n).map(|i| {
        let (y, x) = (i / cols, i % cols);
        let c = if y == rows - 1 { n - y * cols } else { cols };
        Rect { x: r.x + cut(r.w, x, c), y: r.y + cut(r.h, y, rows), w: cut(r.w, x + 1, c) - cut(r.w, x, c), h: cut(r.h, y + 1, rows) - cut(r.h, y, rows) }
    }).collect()
}

/// Vecino más cercano en una dirección; prefiere los que comparten borde.
pub fn neighbor(from: Rect, dir: Dir, all: &[(Win, Rect)]) -> Option<Win> {
    let c = from.center();
    all.iter().filter_map(|(w, r)| {
        let o = r.center();
        let (ahead, lap, side) = match dir {
            Dir::L | Dir::R => (
                if dir == Dir::L { c.0 - o.0 } else { o.0 - c.0 },
                (from.y + from.h).min(r.y + r.h) - from.y.max(r.y), (o.1 - c.1).abs()),
            Dir::U | Dir::D => (
                if dir == Dir::U { c.1 - o.1 } else { o.1 - c.1 },
                (from.x + from.w).min(r.x + r.w) - from.x.max(r.x), (o.0 - c.0).abs()),
        };
        (ahead > 0).then_some(((lap <= 0, ahead, side), *w))
    }).min_by_key(|x| x.0).map(|x| x.1)
}

#[cfg(test)]
mod tests {
    use super::*;
    const A: Rect = Rect { x: 0, y: 0, w: 1600, h: 900 };
    fn three() -> Tree {
        let mut t = Tree::default();
        for i in 1..=3 { t.insert(i, Some(i - 1), A, None) }
        t
    }
    fn rect(t: &Tree, w: Win) -> Rect { t.layout(A).iter().find(|x| x.0 == w).unwrap().1 }

    #[test] fn dwindle() {
        let t = three();
        assert_eq!(rect(&t, 1), Rect { x: 0, y: 0, w: 800, h: 900 });
        assert_eq!(rect(&t, 2), Rect { x: 800, y: 0, w: 800, h: 900 / 2 });
        assert_eq!(rect(&t, 3), Rect { x: 800, y: 450, w: 800, h: 450 });
    }
    #[test] fn remove_collapses() {
        let mut t = three();
        assert_eq!(t.remove(99), None);
        assert_eq!(t.remove(3), Some(2));
        assert_eq!(rect(&t, 2).h, 900);
        t.remove(1);
        assert_eq!(rect(&t, 2), A);
        t.remove(2);
        assert!(t.first().is_none());
    }
    #[test] fn toggle_swap_resize() {
        let mut t = three();
        t.toggle_split(3);
        assert_eq!(rect(&t, 3), Rect { x: 1200, y: 0, w: 400, h: 900 });
        t.swap(1, 3);
        assert_eq!(rect(&t, 3).w, 800);
        t.resize(3, 100, true, None, A);
        assert_eq!(rect(&t, 3).w, 900);
    }
    #[test] fn neighbors() {
        let l = three().layout(A);
        assert_eq!(neighbor(l[0].1, Dir::R, &l), Some(2));
        assert_eq!(neighbor(l[1].1, Dir::D, &l), Some(3));
        assert_eq!(neighbor(l[2].1, Dir::L, &l), Some(1));
        assert_eq!(neighbor(l[0].1, Dir::L, &l), None);
    }
    #[test] fn grid_layout() {
        let mut t = three();
        t.grid = true;
        assert_eq!(rect(&t, 2), Rect { x: 800, y: 0, w: 800, h: 450 });
        assert_eq!(rect(&t, 3), Rect { x: 0, y: 450, w: 1600, h: 450 });
        t.resize(1, 200, true, None, A);
        t.toggle_split(1);
        t.insert(4, Some(3), A, None);
        assert_eq!(rect(&t, 4), Rect { x: 800, y: 450, w: 800, h: 450 });
        t.remove(2);
        t.insert(5, Some(1), A, Some((10, 10)));
        assert_eq!((rect(&t, 5).x, rect(&t, 1).x), (0, 800));
        t.grid = false;
        assert_eq!(rect(&t, 5), Rect { x: 0, y: 0, w: 800, h: 450 });
        for n in 1..=12 { for a in [A, Rect { w: 900, h: 1600, ..A }] {
            assert_eq!(grid(n, a).iter().map(|r| r.w * r.h).sum::<i32>(), a.w * a.h, "{n}");
        } }
    }
    #[test] fn groups() {
        let mut t = three();
        t.leaf_mut(1).unwrap().group = true;
        t.insert(4, Some(1), A, None);
        assert_eq!(rect(&t, 4), rect(&t, 1));
        assert_eq!(t.remove(4), Some(1));
        assert_eq!(rect(&t, 1).w, 800);
    }
}
