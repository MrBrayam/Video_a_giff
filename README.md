# Video a GIF (Rust)

Aplicación en Rust para convertir archivos de video (`MP4`, `MOV`, `MKV`, `WebM`, `AVI`, etc.) a **GIF animado de alta calidad** (sin audio), utilizando generación de paleta optimizada (`palettegen` + `paletteuse`).

Funciona en **dos modos** desde el mismo ejecutable:
- **Interfaz gráfica nativa (GUI):** con arrastrar y soltar, selector de archivos, vista de metadatos, barra de progreso y botones para abrir el GIF resultante.
- **Línea de comandos (CLI):** rápida y automatizable desde la terminal.

> **FFmpeg automático:** si no tienes `ffmpeg` instalado en tu sistema, la aplicación lo descarga automáticamente la primera vez que realiza una conversión.

---

## Compilar y ejecutar

### Modo interfaz gráfica (recomendado)
```powershell
cargo run --release
```
O ejecuta directamente el binario generado:
```powershell
.\target\release\video_a_gif.exe
```
También puedes abrir la ventana con un video precargado:
```powershell
.\target\release\video_a_gif.exe --gui "ruta\al\video.mp4"
```

### Modo línea de comandos (CLI)

Conversión rápida con ajustes recomendados (`15 fps`, ancho `480px`, calidad `media`):
```powershell
.\target\release\video_a_gif.exe video.mp4
```

Conversión personalizada (recortando desde el segundo 5 durante 4 segundos, a 20 FPS, ancho 640 px y calidad alta):
```powershell
.\target\release\video_a_gif.exe video.mp4 -o clip.gif --fps 20 --width 640 --start 00:05 --duration 4 --quality alta
```

Mantener la resolución original (`--width 0`) y acelerar a `1.5x`:
```powershell
.\target\release\video_a_gif.exe video.mp4 --width 0 --speed 1.5
```

### Todas las opciones CLI
| Opción | Descripción | Valor por defecto |
|---|---|---|
| `<INPUT>` | Video de entrada (si se omite, abre la GUI) | — |
| `-o, --output <RUTA>` | Archivo `.gif` de salida | `<nombre_video>.gif` |
| `--fps <1..60>` | Cuadros por segundo | `15` |
| `-w, --width <PX>` | Ancho en píxeles (`0` = original; alto proporcional) | `480` |
| `-s, --start <TIEMPO>` | Inicio del recorte (`5`, `12.5`, `01:30`, `00:01:23`) | Inicio del video |
| `-t, --duration <TIEMPO>` | Duración del recorte | Hasta el final |
| `--speed <FACTOR>` | Velocidad (`0.25` a `8.0`, ej. `2.0` = doble rápido) | `1.0` |
| `-q, --quality <NIVEL>` | `alta`, `media` o `ligera` | `media` |
| `--loop <N>` | `0` = infinito, `-1` = una sola vez, `N` = N repeticiones | `0` |
| `--no-overwrite` | Evita sobrescribir si el GIF ya existe | Sobrescribe |
| `--gui` | Abre la interfaz gráfica aunque se pase un archivo | `false` |

---

## Estructura del proyecto

- `src/main.rs`: Punto de entrada (selecciona GUI o CLI según los argumentos).
- `src/converter.rs`: Motor de conversión a GIF con FFmpeg, paleta optimizada, recorte, progreso y pruebas unitarias.
- `src/cli.rs`: Interfaz de terminal construida con `clap`.
- `src/gui.rs`: Interfaz gráfica nativa construida con `eframe`/`egui` y `rfd`.
- `rust-toolchain.toml`: Configura automáticamente el toolchain `stable-x86_64-pc-windows-gnu`.

## Pruebas

```powershell
cargo test
```
