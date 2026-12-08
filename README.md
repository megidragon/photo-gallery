<p align="center">
  <img src="assets/icono.png" width="96" alt="Icono de Galería">
</p>

<h1 align="center">Galería</h1>

<p align="center">
  Galería de fotos para Windows, rápida y ligera, escrita en Rust.<br>
  Elige una carpeta y ve todas sus imágenes, incluidas las de sus subcarpetas.
</p>

<p align="center">
  <a href="https://github.com/megidragon/photo-gallery/releases/latest"><b>⬇ Descargar Galeria.exe</b></a>
  ·
  <a href="LICENSE">Licencia MIT</a>
</p>

---

## Funciones

- **Carga recursiva**: abre una carpeta (o arrástrala a la ventana) y se cargan todas las imágenes de sus subcarpetas. Recuerda la última carpeta al volver a abrir la aplicación.
- **Miniaturas rápidas**: se generan en segundo plano con varios hilos y se guardan en una caché en disco, así que la segunda vez la carga es casi instantánea.
- **Favoritas**: marca fotos con ♥ y míralas todas juntas.
- **Colecciones**: agrupa fotos en colecciones con nombre; una foto puede estar en varias. Se pueden crear, renombrar y eliminar.
- **Valoraciones** de 1 a 5 estrellas, con filtro por valoración mínima.
- **Ordenación** por nombre (orden natural: `foto2` antes que `foto10`), fecha, tamaño, tipo, carpeta o aleatorio, ascendente o descendente.
- **Búsqueda** por nombre de archivo o carpeta, y navegación por el árbol de subcarpetas.
- **Visor**: zoom con la rueda centrado en el cursor, arrastrar para moverse, 100 % con doble clic, giro, panel de información (dimensiones, tamaño, fecha, colecciones) y pantalla completa.
- **Presentación automática**: velocidad de 0,5 s a 1 min, orden aleatorio y bucle. Los controles se ocultan solos mientras se reproduce.
- **12 transiciones** entre fotos, con duración ajustable: Fundido, Fundido a negro, Deslizar, Deslizar vertical, Cubrir, Zoom, Cortinilla, Persianas, Abrir desde el centro, Mosaico, Remolino y Voltear, además de «Aleatoria».
- **Selección múltiple** para marcar, valorar, añadir a colecciones o borrar varias fotos a la vez.
- **Borrado seguro**: las fotos se envían a la papelera de reciclaje, nunca se eliminan definitivamente.
- Mostrar en el Explorador, abrir con la aplicación predeterminada, copiar ruta, tema claro y oscuro, y tamaño de miniaturas ajustable.

Formatos admitidos: **JPG, PNG, GIF, BMP, WebP, TIFF e ICO**. Se respeta la orientación EXIF de las fotos de cámara y móvil.

## Instalación

1. Descarga `Galeria.exe` desde la [última versión](https://github.com/megidragon/photo-gallery/releases/latest).
2. Ábrelo. Es un único archivo y no necesita instalación.

Requiere Windows 10 u 11 de 64 bits.

> **Aviso de SmartScreen:** como el ejecutable no está firmado, Windows puede mostrar una advertencia la primera vez. Pulsa **Más información → Ejecutar de todas formas**.

También se puede abrir una carpeta directamente desde la línea de comandos:

```powershell
Galeria.exe "C:\Users\Yo\Pictures"
```

## Uso

| Acción | Cómo |
| --- | --- |
| Abrir una carpeta | Botón **📂 Abrir carpeta** o arrastrar la carpeta a la ventana |
| Ver una foto | Doble clic o **Intro** |
| Acciones sobre una foto | Clic derecho |
| Marcar como favorita | Clic en el ♥ de la miniatura o tecla **F** |
| Crear una colección | Clic derecho → **Añadir a colección → Nueva colección** |
| Iniciar la presentación | Botón **▶ Presentación** |
| Elegir la transición | Desplegable **Transición** en la barra inferior del visor |

### Atajos de teclado

Pulsa **F1** dentro de la aplicación para ver esta lista.

| Cuadrícula | |
| --- | --- |
| `Ctrl` + clic, `Mayús` + clic | Selección múltiple |
| `Ctrl + A` | Seleccionar todo |
| `Ctrl + F` | Buscar |
| `F5` | Volver a escanear la carpeta |
| `Esc` | Quitar la selección |

| Visor | |
| --- | --- |
| `←` `→` | Foto anterior / siguiente |
| `Inicio` `Fin` | Primera / última foto |
| `Espacio` | Reproducir / pausar la presentación |
| Rueda, `+` `−` | Zoom |
| Doble clic | Zoom al 100 % / ajustar a la ventana |
| `R`, `Mayús + R` | Girar a la derecha / izquierda |
| `T` | Cambiar el efecto de transición |
| `I` | Panel de información |
| `F11` | Pantalla completa |
| `Esc` | Salir de pantalla completa / volver a la cuadrícula |

| En ambos | |
| --- | --- |
| `F` | Marcar / desmarcar como favorita |
| `1` – `5`, `0` | Valorar / quitar valoración |
| `Supr` | Mover a la papelera |

## Dónde se guardan los datos

Galería nunca modifica tus fotos (el giro solo afecta a la vista). Guarda lo siguiente:

| Qué | Dónde |
| --- | --- |
| Favoritas, colecciones, valoraciones y ajustes | `%APPDATA%\GaleriaRust\datos.json` |
| Caché de miniaturas | `%LOCALAPPDATA%\GaleriaRust\miniaturas` |

Las fotos se identifican por su ruta completa: si mueves o renombras una foto fuera de la aplicación, pierde su marca de favorita, sus colecciones y su valoración. La caché de miniaturas se puede borrar sin problema; se regenera sola.

## Compilar desde el código

Necesitas:

- [Rust](https://rustup.rs/) estable, en una versión reciente (`rustup update`).
- Un compilador de recursos de Windows para incrustar el icono en el `.exe`:
  - con la toolchain **GNU** (`x86_64-pc-windows-gnu`): `windres` en el `PATH`, que viene con [MinGW-w64](https://www.mingw-w64.org/) o [WinLibs](https://winlibs.com/);
  - con la toolchain **MSVC** (`x86_64-pc-windows-msvc`): el Windows SDK, que se instala junto con Visual Studio Build Tools.

```powershell
git clone https://github.com/megidragon/photo-gallery.git
cd photo-gallery
cargo build --release
```

El ejecutable queda en `target\release\galeria.exe`.

> En Windows, si la carpeta del proyecto tiene una ruta muy larga, la compilación puede fallar con «El sistema no puede encontrar el archivo especificado». Clona el proyecto en una ruta más corta o usa `CARGO_TARGET_DIR` para mover la salida a otra.

### Regenerar el icono

El icono se dibuja con un script de Python que usa [Pillow](https://python-pillow.org/):

```powershell
python assets/generar_icono.py
```

Genera `assets/icono.ico` (para el ejecutable) y `assets/icono.png` (para la ventana).

## Estructura del proyecto

| Archivo | Contenido |
| --- | --- |
| `src/main.rs` | Punto de entrada y configuración de la ventana |
| `src/app.rs` | Interfaz: cuadrícula, panel lateral, visor, diálogos y acciones |
| `src/loader.rs` | Hilos de carga de miniaturas (con caché en disco) e imágenes completas |
| `src/transition.rs` | Efectos de transición del visor |
| `src/store.rs` | Datos persistentes: favoritas, colecciones, valoraciones y ajustes |
| `src/util.rs` | Orden natural, formato de tamaños y fechas, hashes |
| `build.rs` | Incrusta el icono y los metadatos en el ejecutable |

Construido con [eframe/egui](https://github.com/emilk/egui) para la interfaz e [image](https://github.com/image-rs/image) para decodificar las imágenes.

## Licencia

Distribuido bajo la [licencia MIT](LICENSE).
