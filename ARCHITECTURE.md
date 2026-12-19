# Arquitectura

hyprwin es un binario organizado en capas. Cada capa solo debería usar las que están por debajo.
Aparte va `hyprwin-agents`, el panel de terminal de sesiones de Claude Code (`src/bin/hyprwin-agents/`):
no comparte código con hyprwin y solo le habla con `dispatch` (`focuswindow pid:N`).

```
src/
├── main.rs            Entrada: argumentos (`dispatch`, `--guard`) y arranque.
├── app/               Arranque, bus de eventos y bucle principal.
│   ├── mod.rs         Ventana oculta, hooks de Windows, bucle de mensajes.
│   ├── events.rs      `Ev`, `push()`: la cola que lleva todo al hilo principal.
│   └── guard.rs       Proceso guardián que restaura ventanas si hyprwin muere.
├── wm/                El gestor (`Wm`): orquesta todas las capas inferiores.
│   ├── mod.rs         Estado (`Wm`, `Workspace`, `Info`), consultas y `handle(Ev)`.
│   ├── actions.rs     Acciones de los atajos (`workspace`, `togglefloating`...).
│   ├── events.rs      Eventos de ventanas, arrastres y barrido periódico.
│   ├── windows.rs     Qué ventanas se gestionan; entrar/salir de un workspace.
│   ├── focus.rs       Foco y reintentos cuando Windows no lo concede.
│   ├── layout.rs      `apply()`: lleva el estado a las ventanas reales.
│   ├── workspaces.rs  Cambiar de workspace, mover entre monitores.
│   └── taskbar.rs     Barra propia, ocultar la de Windows y sus menús.
├── ui/                Ventanas que pintamos: `bar`, `launcher`, `glass`, `cover` (tapa de ventanas nuevas).
├── services/          Hilos con estado propio: `audio`, `apps` (apps instaladas).
├── platform/          Win32: `win` (ventanas), `input` (hooks), `tray`, `systray`.
├── domain/            Lógica pura y testeable: `tree` (tiling), `config` (parser).
└── bin/hyprwin-agents/  Panel TUI: `data` (lee ~/.claude), `price`, `clock`, `term` (consola), `host`.
```

## Reglas

- **`domain` no llama a Win32.** Aquí va todo lo que se pueda probar con `cargo test` sin abrir ventanas.
- **Los hilos y callbacks no tocan el estado del gestor**: encolan un `Ev` con `app::push` y `Wm::handle` lo procesa en el hilo principal.
- **Una acción nueva** de atajo va en `wm/actions.rs`; si necesita mucha lógica, en un submódulo nuevo de `wm/`.
- **Una ventana nueva que pintamos** va en `ui/`; una fuente de datos con hilo propio, en `services/`.
- Los submódulos de `wm/` añaden métodos a `Wm` con `impl Wm { pub(super) fn ... }`.

## Dependencias que aún cruzan capas

Quedan algunas dependencias hacia arriba heredadas de antes de la reorganización. Conviene ir quitándolas (con un `Ev` o un callback):

- `services::audio` y `platform::systray` avisan a `ui::bar` para que se repinte.
- `services::apps` avisa a `ui::launcher` cuando termina de cargar iconos.
- `platform::{win, input, tray, systray}` usan `app::push` / `app::main_hwnd`.

## Compilar

```
cargo build --release
cargo test
cargo run --example e2e   # prueba real con ventanas propias
```
