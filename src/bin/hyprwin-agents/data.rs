//! Lee las sesiones de Claude Code desde ~/.claude:
//! - `sessions/<pid>.json`: sesiones abiertas ahora mismo y su estado.
//! - `projects/<carpeta>/<sesión>.jsonl` (y `<sesión>/subagents/**.jsonl`): el historial,
//!   con el consumo de tokens de cada respuesta.
//!
//! Los jsonl solo crecen, así que se leen de forma incremental desde el último byte visto.

use crate::{clock, price};
use serde_json::Value;
use std::collections::HashMap;
use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct Usage { pub input: u64, pub output: u64, pub read: u64, pub write5m: u64, pub write1h: u64 }

impl Usage {
    /// Tokens que entraron como prompt (para elegir la tarifa de Haiku 5.5).
    pub fn prompt(&self) -> u64 { self.input + self.read + self.write5m + self.write1h }
    pub fn total(&self) -> u64 { self.prompt() + self.output }
    pub fn add(&mut self, o: &Usage) {
        self.input += o.input; self.output += o.output; self.read += o.read;
        self.write5m += o.write5m; self.write1h += o.write1h;
    }

    fn from(u: &Value) -> Usage {
        let n = |v: &Value, k: &str| v.get(k).and_then(Value::as_u64).unwrap_or(0);
        let (w5, w1) = match u.get("cache_creation") {
            Some(c) if c.is_object() => (n(c, "ephemeral_5m_input_tokens"), n(c, "ephemeral_1h_input_tokens")),
            _ => (n(u, "cache_creation_input_tokens"), 0),
        };
        Usage { input: n(u, "input_tokens"), output: n(u, "output_tokens"), read: n(u, "cache_read_input_tokens"), write5m: w5, write1h: w1 }
    }
}

/// Una respuesta del modelo.
#[derive(Clone, Debug)]
pub struct Call { pub ts: i64, pub model: String, pub usage: Usage, pub cost: Option<f64> }

/// Lo que se sabe de un archivo jsonl.
#[derive(Default)]
struct Log {
    pos: u64,
    calls: Vec<Call>,
    by_id: HashMap<String, usize>,
    title: Option<String>,
    ai_title: Option<String>,
    prompt: Option<String>,
    cwd: Option<String>,
    first: Option<i64>,
}

impl Log {
    fn line(&mut self, l: &str) {
        // Filtro barato antes de interpretar JSON: la mayoría de líneas no interesan.
        let kind = ["\"type\":\"assistant\"", "\"type\":\"custom-title\"", "\"type\":\"ai-title\"", "\"type\":\"last-prompt\""]
            .iter().position(|k| l.contains(k));
        if kind.is_none() && self.cwd.is_some() { return }
        let Ok(v) = serde_json::from_str::<Value>(l) else { return };
        let s = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_owned);
        if self.cwd.is_none() { self.cwd = s("cwd") }
        if let Some(t) = s("timestamp").and_then(|t| clock::parse(&t)) { self.first.get_or_insert(t); }
        match v.get("type").and_then(Value::as_str) {
            Some("custom-title") => self.title = s("customTitle").filter(|t| !t.is_empty()),
            Some("ai-title") => self.ai_title = s("aiTitle").filter(|t| !t.is_empty()),
            Some("last-prompt") => self.prompt = s("lastPrompt").filter(|t| !t.is_empty()),
            Some("assistant") => self.assistant(&v),
            _ => {}
        }
    }

    fn assistant(&mut self, v: &Value) {
        let m = &v["message"];
        let (Some(model), Some(u)) = (m["model"].as_str(), m.get("usage")) else { return };
        if model.starts_with('<') { return } // "<synthetic>": mensajes locales, sin coste
        let usage = Usage::from(u);
        let fast = u.get("speed").and_then(Value::as_str) == Some("fast");
        let call = Call {
            ts: v["timestamp"].as_str().and_then(clock::parse).unwrap_or(0),
            model: model.into(),
            usage,
            cost: price::cost(model, &usage, fast),
        };
        // Una misma respuesta se guarda en varias líneas (una por bloque) con el mismo id:
        // nos quedamos con la última, que lleva el consumo final.
        match m["id"].as_str() {
            Some(id) => match self.by_id.get(id) {
                Some(&i) => self.calls[i] = call,
                None => { self.by_id.insert(id.into(), self.calls.len()); self.calls.push(call) }
            },
            None => self.calls.push(call),
        }
    }

    /// Lee lo que se haya añadido al archivo desde la última vez.
    fn update(&mut self, path: &Path) {
        let Ok(mut f) = fs::File::open(path) else { return };
        let len = f.metadata().map(|m| m.len()).unwrap_or(0);
        if len < self.pos { *self = Log::default() } // el archivo se reescribió
        if len == self.pos || f.seek(SeekFrom::Start(self.pos)).is_err() { return }
        let mut buf = Vec::with_capacity((len - self.pos) as usize);
        if f.read_to_end(&mut buf).is_err() { return }
        // Solo líneas completas: la última puede estar a medio escribir.
        let Some(end) = buf.iter().rposition(|&b| b == b'\n') else { return };
        for l in String::from_utf8_lossy(&buf[..end]).lines() { self.line(l) }
        self.pos += end as u64 + 1;
    }
}

/// Estado de una sesión abierta (de `sessions/<pid>.json`).
#[derive(Clone, Debug)]
pub struct Live { pub pid: u32, pub status: String, pub waiting: Option<String>, pub name: Option<String>, pub cwd: Option<String> }

pub struct Session {
    pub id: String,
    pub title: String,
    pub prompt: Option<String>,
    pub cwd: String,
    pub first: i64,
    pub last: i64,
    pub calls: Vec<Call>,
    pub live: Option<Live>,
}

impl Session {
    pub fn usage(&self) -> Usage { let mut u = Usage::default(); for c in &self.calls { u.add(&c.usage) } u }
    pub fn cost(&self) -> f64 { self.calls.iter().filter_map(|c| c.cost).sum() }
    /// Modelo con más respuestas.
    pub fn model(&self) -> Option<&str> {
        let mut n: HashMap<&str, usize> = HashMap::new();
        for c in &self.calls { *n.entry(&c.model).or_default() += 1 }
        n.into_iter().max_by_key(|(_, k)| *k).map(|(m, _)| m)
    }
    pub fn project(&self) -> String {
        let p = Path::new(&self.cwd);
        let name = p.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        if self.cwd.contains("scratch-workspaces") { "(sin carpeta)".into() } else if name.is_empty() { "?".into() } else { name }
    }
}

pub struct Store {
    root: PathBuf,
    logs: HashMap<PathBuf, (i64, Log)>,
}

impl Store {
    pub fn new() -> Store {
        let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).unwrap_or_default();
        Store { root: PathBuf::from(home).join(".claude"), logs: HashMap::new() }
    }

    fn live(&self) -> HashMap<String, Live> {
        let mut out = HashMap::new();
        let Ok(dir) = fs::read_dir(self.root.join("sessions")) else { return out };
        for e in dir.flatten() {
            let Ok(t) = fs::read_to_string(e.path()) else { continue };
            let Ok(v) = serde_json::from_str::<Value>(&t) else { continue };
            let s = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_owned);
            let (Some(id), Some(pid)) = (s("sessionId"), v["pid"].as_u64()) else { continue };
            if !alive(pid as u32) { continue } // archivo huérfano de una sesión que ya se cerró
            out.insert(id, Live { pid: pid as u32, status: s("status").unwrap_or_default(), waiting: s("waitingFor"), name: s("name"), cwd: s("cwd") });
        }
        out
    }

    /// Relee lo que haya cambiado y devuelve todas las sesiones, las abiertas primero.
    pub fn load(&mut self) -> Vec<Session> {
        // Archivos de cada sesión: el jsonl principal y los de sus subagentes.
        let mut files: HashMap<String, Vec<(PathBuf, i64)>> = HashMap::new();
        if let Ok(projects) = fs::read_dir(self.root.join("projects")) {
            for p in projects.flatten().map(|e| e.path()).filter(|p| p.is_dir()) {
                let Ok(entries) = fs::read_dir(&p) else { continue };
                for e in entries.flatten() {
                    let path = e.path();
                    if path.extension().is_some_and(|x| x == "jsonl") {
                        let id = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
                        let sub = p.join(&id).join("subagents");
                        let list = files.entry(id).or_default();
                        list.push((path.clone(), mtime(&path)));
                        walk(&sub, list);
                    }
                }
            }
        }
        let live = self.live();
        let mut out = Vec::new();
        for (id, list) in files {
            let mut s = Session { id: id.clone(), title: String::new(), prompt: None, cwd: String::new(), first: i64::MAX, last: 0, calls: vec![], live: live.get(&id).cloned() };
            for (path, mt) in list {
                let (seen, log) = self.logs.entry(path.clone()).or_default();
                if *seen != mt { log.update(&path); *seen = mt }
                s.calls.extend(log.calls.iter().cloned());
                s.last = s.last.max(mt);
                if let Some(f) = log.first { s.first = s.first.min(f) }
                // El archivo principal manda en título y carpeta.
                if s.cwd.is_empty() { if let Some(c) = &log.cwd { s.cwd = c.clone() } }
                if s.title.is_empty() { s.title = log.title.clone().or(log.ai_title.clone()).unwrap_or_default() }
                if s.prompt.is_none() { s.prompt = log.prompt.clone() }
            }
            if s.calls.is_empty() && s.live.is_none() { continue }
            if let Some(l) = &s.live {
                if let Some(n) = l.name.clone().filter(|n| !n.is_empty()) { s.title = n }
                if s.cwd.is_empty() { s.cwd = l.cwd.clone().unwrap_or_default() }
            }
            if s.title.is_empty() { s.title = s.prompt.clone().unwrap_or_else(|| id[..8.min(id.len())].into()) }
            if s.first == i64::MAX { s.first = s.last }
            s.calls.sort_by_key(|c| c.ts);
            out.push(s);
        }
        out.sort_by_key(|s| (s.live.is_none(), -s.last));
        out
    }
}

fn mtime(p: &Path) -> i64 { fs::metadata(p).and_then(|m| m.modified()).map(clock::unix).unwrap_or(0) }

fn walk(dir: &Path, out: &mut Vec<(PathBuf, i64)>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() { walk(&p, out) } else if p.extension().is_some_and(|x| x == "jsonl") { let m = mtime(&p); out.push((p, m)) }
    }
}

fn alive(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, STILL_ACTIVE};
    use windows_sys::Win32::System::Threading::{GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() { return false }
        let mut code = 0;
        let ok = GetExitCodeProcess(h, &mut code) != 0 && code == STILL_ACTIVE as u32;
        CloseHandle(h);
        ok
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn respuestas_repetidas_cuentan_una_vez() {
        let mut log = Log::default();
        let a = r#"{"type":"assistant","timestamp":"2026-12-19T10:00:00Z","message":{"id":"m1","model":"claude-opus-5-5","usage":{"input_tokens":10,"output_tokens":1,"cache_read_input_tokens":100,"cache_creation":{"ephemeral_5m_input_tokens":0,"ephemeral_1h_input_tokens":50}}}}"#;
        let b = a.replace("\"output_tokens\":1", "\"output_tokens\":40");
        log.line(a);
        log.line(&b);
        log.line(r#"{"type":"assistant","message":{"id":"m2","model":"<synthetic>","usage":{"input_tokens":5}}}"#);
        log.line(r#"{"type":"ai-title","aiTitle":"Hola"}"#);
        assert_eq!(log.calls.len(), 1);
        assert_eq!(log.calls[0].usage, Usage { input: 10, output: 40, read: 100, write5m: 0, write1h: 50 });
        assert_eq!(log.ai_title.as_deref(), Some("Hola"));
    }
}
