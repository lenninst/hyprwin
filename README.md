# hyprwin

Los atajos y el tiling de Hyprland/Omarchy en Windows 11, en un solo `.exe` escrito en Rust.

- Tres estilos de ventanas por workspace: tiling dwindle, rejilla y ventanas sueltas
- Gaps y borde de color en la ventana activa
- Panel de aplicaciones propio con buscador, en la tecla Windows
- Barra superior con workspaces, dock de apps abiertas, isla de audio, bandeja, red, volumen y batería
- 10 workspaces, scratchpad, ventanas flotantes, fijas y grupos
- Super + arrastrar mueve, Super + clic derecho redimensiona, el foco sigue al ratón
- Configuración con la sintaxis de `hyprland.conf`

## Uso

Ejecuta `hyprwin.exe`. Organiza las ventanas abiertas y deja en la bandeja un icono con el
número del workspace. Su menú permite ver los atajos, editar y recargar la configuración,
pausar, iniciar con Windows y salir. Al salir, cada ventana vuelve a su tamaño original.

`Super + Shift + Espacio` alterna entre la barra de hyprwin y la de Windows. Con `bar = 0`
se usa siempre la de Windows. La barra es de cristal: desenfoca el fondo de pantalla que tiene detrás; `bar_opacity` lo aclara u oscurece.
`bar_font` y `bar_font_weight` eligen la letra y su grosor.
`bar_font_size`, `bar_icon_size` y `bar_tray_size` cambian el tamaño del texto, del dock y de la bandeja.

| En la barra | Acción |
|---|---|
| Círculo | Panel de aplicaciones |
| Número | Ir al workspace |
| Dibujo tras los números | Cambiar el estilo de ventanas |
| Icono de app | Ir a la ventana (clic central la cierra). Raya: activa; punto: en este workspace |
| Espectro de audio | Ir a lo que suena; si hay varias fuentes, elegir en una lista |
| ⏸ / ▶ de la isla | Pausar todo lo que suena y reanudarlo. Sale si la app lo permite (navegador, Spotify; no un DAW o un juego) |
| Altavoz de la isla | Silenciar el equipo |
| Reloj | Notificaciones y calendario |
| Wifi, volumen, batería | Redes, salida de sonido, ajustes rápidos |
| Rueda sobre el volumen o el espectro | Subir o bajar el volumen (clic derecho: silenciar) |
| Iconos de la bandeja | Los mismos clics que en Windows; `<` muestra el resto |
| Clic derecho en lo demás | Menú de hyprwin |

`Super + Shift + J` cambia el estilo del workspace: tiling, rejilla o ventanas sueltas como en Windows.
En este último el foco no sigue al ratón, porque traería al frente cada ventana que cruzaras.

En tiling y rejilla las ventanas van sin barra de título, como en Hyprland; `Super + Shift + H` las muestra u
oculta y `Super + H` minimiza. Las apps que dibujan su propia barra (navegadores, Electron, Bitwig, Bloc de notas)
no cambian. Si alguna se ve mal sin ella: `windowrule = titlebar, exe:nombre.exe`.

`Super + K` muestra la lista completa de atajos.

## Panel de aplicaciones

Se abre y se cierra con la tecla **Windows** sola, con `Super + Espacio` o con el círculo de la barra.
Escribe para buscar (sin acentos, por iniciales o con letras sueltas), `Intro` abre y `Ctrl + Shift + Intro` abre
como administrador. Las flechas, `Tab` y `AvPág` mueven; `Esc` borra lo escrito y después cierra. Si nada coincide,
`Intro` lo busca en Internet (DuckDuckGo). Manuales y desinstaladores no salen en la cuadrícula, solo al buscarlos.
Las más usadas van arriba y se guardan en `frecuentes.txt`, junto a la configuración.
El menú Inicio de Windows sigue en `Ctrl + Esc`; con `launcher = 0` vuelve también a la tecla Windows.

La configuración está en `%USERPROFILE%\.config\hyprwin\hyprwin.conf`; los errores, en
`hyprwin.log`, en la misma carpeta. Como `hyprctl`, acepta órdenes:

    hyprwin dispatch workspace 3
    hyprwin dispatch reload

## Límites

- **Super + L** siempre bloquea Windows: el sistema no deja capturarlo. `Ctrl + Alt + Supr` tampoco.
- **Ventanas de administrador**: ni se organizan ni reciben atajos mientras tienen el foco, salvo que
  ejecutes hyprwin como administrador.
- **Panel con una ventana de administrador delante**: la tecla Windows abre el menú Inicio normal, por lo mismo.
- Sin equivalente: `pseudo`, `Super + Ctrl + F`, temas, escalado de monitor, dictado y recordatorios.
- No uses a la vez otro gestor de ventanas (GlazeWM, komorebi, FancyZones).

Si hyprwin muere de golpe, un proceso guardián vuelve a mostrar las ventanas de los demás workspaces.

## Compilar

    cargo +1.88.0-x86_64-pc-windows-gnu build --release

Si la ruta del proyecto es muy larga, define `CARGO_TARGET_DIR` con una corta.

Pruebas: `cargo test`, y con hyprwin cerrado `cargo build` + `cargo run --example e2e`, que abre
ventanas propias y pulsa los atajos de verdad.

## Licencia

[MIT](LICENSE)
