#![windows_subsystem = "windows"]
//! hyprwin: atajos y tiling de Hyprland/Omarchy en Windows.
//!
//! Capas (ver ARCHITECTURE.md), de abajo arriba:
//! - `domain`: lógica pura y testeable (árbol de tiling, configuración).
//! - `platform`: envoltorios de Win32 (ventanas, teclado/ratón, bandeja).
//! - `services`: fuentes de datos en segundo plano (audio, apps instaladas).
//! - `ui`: ventanas que dibujamos nosotros (barra, lanzador, efecto cristal).
//! - `wm`: el gestor; orquesta todo lo anterior.
//! - `app`: arranque, bus de eventos y bucle principal.
mod app;
mod domain;
mod platform;
mod services;
mod ui;
mod wm;

use windows_sys::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2); }
    let running = app::running();
    match args.first().map(String::as_str) {
        Some("--guard") => return app::guard(args.get(1).and_then(|p| p.parse().ok()).unwrap_or(0)),
        Some("dispatch") if args.len() > 1 => std::process::exit(if app::dispatch(running, &args[1..].join(" ")) { 0 } else { 1 }),
        Some(_) => std::process::exit(2),
        None => {}
    }
    if !running.is_null() { return } // ya está en marcha
    app::run();
}
