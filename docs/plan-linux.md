# Plan de trabajo: Linux nativo, memoria y rendimiento

Última verificación: 22 de diciembre de 2026, versión 0.24.1, sobre un solo
equipo (X11, GLIBC 2.39). Las fases van en orden; cada una se cierra cuando se
cumple su criterio, no antes.

## Principios

- **Una interfaz, un fichero por sistema.** El resto del código llama a
  `plat::…` y no pregunta dónde corre. Lo propio de cada sistema va en
  `crates/plat/src/linux.rs`, `win.rs` y `mac.rs`.
- **Todo control hace lo que promete.** Si un sistema no puede, el control se
  oculta o explica por qué. Nada de funciones vacías.
- **Las mejoras se miden**, antes y después.

## Hecho en la primera entrega

- Compila y arranca en Linux con X11; el soporte de Wayland está incluido en la
  compilación, pero sin probar.
- La ventana se arrastra y hay una franja superior sin botones para agarrarla.
  Probado con Metacity, Xfwm y Muffin.
- Los títulos en chino, japonés, coreano, etc. usan las fuentes que indica
  fontconfig, en lugar de verse como cuadros.
- La X ya no esconde la aplicación en una bandeja que en Linux no responde.
- Suspender, reiniciar y apagar usan logind. Falta probarlos en un equipo real.
- Primeras piezas en `plat`: ventana, bandeja, fuentes y energía.

## Fase 1: que todo lo visible funcione

Controles con problemas en Linux, encontrados leyendo el código:

| Control | Hoy en Linux | Trabajo |
| --- | --- | --- |
| Icono y menú de la bandeja | Desactivados: `tray-icon` no informa de clics | StatusNotifierItem por D-Bus; sin él, minimizar |
| Abrir enlaces `steam://` | Da error al activarlo | Fichero `.desktop` y `xdg-mime` |
| Acceso directo en el escritorio | Crea un `.url` de Windows, que no sirve | Crear un `.desktop` y borrarlo al quitar el juego |
| Mostrar captura en su carpeta | Abre la carpeta sin seleccionar el fichero | D-Bus `FileManager1.ShowItems` |
| Tráileres | Sin decodificador | Fase 5; hasta entonces, abrir en el navegador |
| Chat de voz y pulsar para hablar | Sin audio; la tecla nunca se detecta | Fase 5; hasta entonces, desactivar con explicación |
| Ratón con mando, clic derecho y Alt+Tab en Big Picture | Funciones vacías | `uinput` o portal; si no hay permiso, ocultar |
| Overlay sobre el juego | No sabe qué ventana está delante | EWMH en X11; en Wayland, según el compositor |
| Buscar actualizaciones | Espera un instalador de Windows | Fase 6 |
| Progreso en la barra de tareas | Sin implementación | API LauncherEntry por D-Bus |

Además:

1. Recorrer en la aplicación todas las pantallas y anotar cada control: funciona,
   falla o no aplica. La tabla anterior es solo lo que se ve leyendo el código.
2. Mover a `plat` los `cfg` de `apps/desktop` y `crates/client`, empezando por
   `launch.rs`, `updater.rs`, `links.rs` y `overlay.rs`.
3. CI de Linux: compilar y probar en cada cambio.
4. Que `rust-toolchain.toml` deje de fijar la herramienta de Windows, y corregir
   `rust-version`, que declara 1.85 pero las dependencias piden 1.92.

**Listo cuando:** ningún control visible falla en silencio y la CI de Linux pasa.

## Fase 2: memoria

Punto de partida, demo en la biblioteca, compilación release, una medición:
186 MB residentes, de los que 72 MB son propios (33 MB en el heap y 31 MB en
otras zonas anónimas).

1. **Asignador.** Con dos arenas y umbrales fijos, la memoria propia bajó de 72
   a 54 MB. Repetir la medición y fijarlo al arrancar con `mallopt`.
2. **Carga bajo demanda.** Crear ventanas, menús e imágenes al mostrarlos y
   liberarlos cuando dejan de verse. Dibujar solo las filas visibles en las
   listas largas: hoy lo hacen cuatro.
3. **Copiar solo al escribir.** `Arc` y `Cow` para el tema, la lista de amigos,
   los ajustes y los perfiles, que hoy se clonan en cada frame. Las fuentes del
   tema ya se comparten.
4. **Imágenes.** Decodificar directamente al tamaño dibujado, evitar la doble
   copia de `image_cache.rs` y no leer disco en los hilos de tokio. Ajustar el
   límite de 160 MB de texturas a la pantalla.
5. **Límites** para lo que crece sin fin en `State`: inventarios, historiales,
   comentarios y mensajes.
6. Medir con una cuenta real y una biblioteca grande: la demo solo tiene 10 juegos.

**Listo cuando:** la memoria propia en reposo baja de 50 MB en la demo y se
mantiene estable tras una hora de uso con una cuenta real.

## Fase 3: rendimiento

1. **Descompresión con `libzstd`.** En una prueba con un fichero de 50 MB:
   1418 MB/s, frente a 299 MB/s de `ruzstd`.
2. Medir los servidores de descarga en paralelo. Hoy es uno a uno, hasta 24 s.
3. Agrupar los `sync_data` de la instalación, que ocurren cada 2 s, sin perder
   la capacidad de reanudar.
4. Prioridad baja de CPU y disco durante la instalación, que en Linux no se aplica.
5. Big Picture sin mando despierta unas 62 veces por segundo: esperar eventos.

**Listo cuando:** cada punto tiene su medición antes y después en
`docs/benchmarks.md`.

## Fase 4: juegos

1. Juegos nativos: `libsteamclient.so` de 64 y 32 bits, detección real de la
   arquitectura (ELF), opciones con `%command%` y seguimiento del juego completo,
   no solo del primer proceso.
2. Probar el modo de reenvío al Steam oficial antes de usar la biblioteca propia
   donde los juegos esperan la suya.
3. Proton para juegos de Windows, sobre la base de Steam Play de macOS: runtime,
   prefijos, DXVK/VKD3D y partidas en la nube.
4. Los juegos con antitrampas siguen pasando siempre por el Steam oficial.

**Listo cuando:** una lista fija de juegos nativos y de Proton arranca, guarda y
se cierra bien.

## Fase 5: audio, vídeo y voz

Audio por PipeWire con PulseAudio de reserva, vídeo por GStreamer o FFmpeg con
VA-API, y pulsar para hablar mediante el portal de atajos globales.

**Listo cuando:** un tráiler se ve con sonido y una llamada funciona en X11 y Wayland.

## Fase 6: todas las distribuciones

1. Compilar sobre una base antigua: hoy exige GLIBC 2.39 y excluye
   distribuciones aún en uso.
2. Pasar a `rustls` para no depender de la versión de OpenSSL.
3. AppImage para uso general, Flatpak, y después `.deb`, `.rpm` y AUR.
4. Actualizaciones según el formato: propias en AppImage, del gestor en el resto.
5. Matriz de pruebas: Debian estable, Ubuntu LTS, Fedora, Arch y openSUSE, en
   GNOME, KDE y un compositor wlroots. Sistemas con musl, por Flatpak.

**Listo cuando:** el mismo AppImage arranca en toda la matriz.

## Dónde conviene C

Rust llama a C sin coste, así que solo compensa donde ya existe una biblioteca
del sistema o una claramente más rápida:

| Pieza | Decisión |
| --- | --- |
| Descompresión zstd | **Sí:** `libzstd` |
| Audio y vídeo | **Sí:** PipeWire, y GStreamer o FFmpeg, por su API de C |
| Asignador | **Sí:** `mallopt`, unas pocas llamadas |
| Biblioteca que cargan los juegos | Interfaz C, escrita en Rust, como ahora |
| Seguimiento de procesos | Llamadas a Linux (`pidfd`, subreaper) desde Rust |
| Bandeja, notificaciones, portales | No: es D-Bus, y Rust basta |
| Interfaz y dibujo | No: el coste está en copias, no en el lenguaje |

El C propio, si hace falta, va detrás de `plat`.
