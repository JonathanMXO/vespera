# Vespera para Windows x64

[English](README.md) · **Español**

Vespera es una compilación portable de la capa de compatibilidad LarpCity v1.2.4 para ejecutar **GAME TITLE** con una copia aportada por el usuario. Se distribuye bajo GPL-3.0-or-later. La base procede de LarpCity, del `larp` original de CNF y de VIctory (Marvisak y colaboradores), con aportaciones de larp-dilih 1.2.3 / DropItLikeItsHot, GIMZZY v3.0.0, OceanDrive y Darner (TrustNo1 y colaboradores). XCL (ivall y colaboradores) sirvió de referencia de comportamiento. [Créditos](CREDITS.md) · [Licencia](LICENSE)

## Primer inicio

1. Extrae **todo** el ZIP en una carpeta con permiso de escritura. Abre **`vespera-launcher.exe`**. En su primer inicio aparece una ventana breve de configuración, en inglés salvo que elijas **Español**: selecciona tu ejecutable de GAME TITLE y revisa lo esencial que ajusta para tu equipo. Activa DLSS en una NVIDIA RTX (FSR en las demás tarjetas) y la generación de fotogramas donde la tarjeta la admite: DLSS en una RTX 40 (2x) o RTX 50 (hasta 4x), FSR 2x en otras tarjetas de 4 GB o más. El límite de FPS es el que tu equipo sostiene: 60 con 30 GB de RAM o más y 12 hilos, 30 en los demás; la generación de fotogramas muestra unas dos veces esa cifra. La ventana también muestra tu RAM más paginación frente a los 36 GB que necesita una partida y el espacio libre en C:. **Omitir** lo deja para después; cada opción sigue en el launcher. El runtime está en `bin/vespera.exe`.
2. El ZIP incluye `bin/shader-replace/`: los shaders de reemplazo que conservan sombras y reflejos RT, compilados desde las fuentes propias de esta revisión en `shaders/replace/`. Deja la carpeta junto a `vespera.exe`; sin ella, el runtime detiene el arranque. Si compilas desde el código fuente, `cargo build` los genera en `target/shader-replace/`. Para una prueba explícita con los shaders traducidos, establece `LARP_SHADER_REPLACE=0` en **Further switches** del launcher; este modo pierde efectos RT.
3. Elige el perfil de consola y los controles. Para una GPU de 6 GB está disponible **6 GB VRAM (Series S 1080p)**. Pulsa **Play**. El launcher puede cerrarse al iniciar. **El primer arranque prepara los shaders de tu tarjeta en dos tandas, y solo pasa una vez: no cierres el juego.** La primera (unos 60.600 pipelines) ocurre en la pantalla de perfil, que no responde hasta terminar. La segunda (unos 22.900) ocurre en la pantalla de carga, después de la introducción. Las dos lo dicen en pantalla con el tiempo restante. Cuando termina la primera, Vespera avanza por la pantalla inicial automáticamente y el juego empieza desde la introducción. Para hacerlo manualmente con **Enter**, establece `LARP_AUTO_START=0`.
4. El paquete guarda caché, datos, registros y capturas en `cache/`, `data/`, `logs/` y `screenshots/`. Puedes elegir otra carpeta para caché y datos en el launcher. Para usar un perfil por lotes, ejecuta primero `1-Select-Game-Folder.bat` y después el archivo `Play` correspondiente a Series S/X y a tu dispositivo. El ZIP ya incluye DLSS, Streamline, FSR, SDL3, el runtime D3D12 y el de Visual C++: no descargues DLL de otros sitios. [Componentes y licencias](CREDITS.md#bibliotecas-de-ejecución)

## Controles rápidos

| Acción | Control del perfil Vespera |
|---|---|
| Abrir o cerrar el mapa | Pulsa **M** una vez. **Esc** o **P** abren la pausa y **V** cambia la cámara. |
| Conducir | **W/S** aceleran y frenan con una rampa de 400 ms. **A/D** giran con una rampa de 140 ms. **Espacio** aplica el freno de mano. |
| Circular despacio o colgar el teléfono | **W + Ctrl** limita el acelerador al 48 %. Suelta **W** y pulsa **Ctrl** para enviar **B** (volver o colgar). |
| Cambiar de emisora | Mantén **Q** al volante. **Tab** o rueda arriba seleccionan la anterior. **E** o rueda abajo seleccionan la siguiente con el sentido de rueda predeterminado. |
| Confirmar y manipular los sticks | **Enter** confirma. **I/J/K/L** mueven el stick derecho. En cámara directa, **Alt + ratón** también lo mueve. Los botones laterales **Mouse4/Mouse5** permiten arrastrar los sticks izquierdo y derecho. |
| Guardar una foto | **F12** o **Impr Pant**. Tras escribir el PNG aparece la confirmación. **Abrir capturas** en el launcher abre `screenshots/`, con una subcarpeta `YYYY-MM-DD_HH-MM-SS/` por sesión con capturas. |
| Ver el rendimiento | **F9** muestra los FPS y los tiempos en un panel translúcido. |
| Cambiar ajustes durante la partida | **F10** abre un panel a la derecha y deja el juego a la vista. En **Pantalla → Menú** eliges su tema. Un ajuste que reinicia los gráficos te avisa y espera a que lo confirmes. |
| Salir | Guarda tu progreso y pulsa **Alt+F4** o elige **Salir del juego** en **F10**. Puedes seguir jugando, reiniciar el juego, volver al launcher o cerrar todo. |

**Puenteo o robo de un auto.** Si aparece `[WASD] + (R)`, **(R)** representa el stick derecho. Mantén **Alt** y mueve el ratón en cámara directa, mantén **Mouse5** y arrastra, o usa **I/J/K/L** (arriba, izquierda, abajo y derecha). Mientras accionas ese stick al volante, **WASD** pasa automáticamente a controlar el stick izquierdo en 360°: combina dos teclas para marcar una diagonal. Al soltar el stick derecho se recupera la conducción habitual. Si una escena requiere el esquema a pie, **F5** lo activa manualmente y otra pulsación restaura la conducción. **F7** alterna la cámara en primera persona.

El perfil editable es `controls.ini` en la raíz del ZIP. En el árbol fuente está en `docs/vespera/controls.ini`.

## Actualizaciones

**La v1.3.2 es la última actualización prevista.** Es lo mejor que hemos logrado con 6 GB de VRAM. El código sigue aquí, con licencia GPL-3.0-or-later, para quien quiera continuarlo. Lo que sigue vale para pasar a ella desde una versión anterior.

Al abrirse, el launcher busca en los releases de GitHub del proyecto una versión nueva de Vespera (**Avanzado → Buscar actualizaciones** lo desactiva). **Buscar actualización**, en la ventana principal junto a **Abrir capturas**, busca en cualquier momento; si hay una versión nueva, pasa a ser **Actualizar a …**. No se instala nada hasta que lo aceptas. El launcher solo instala un release si su descripción lleva la firma digital del proyecto. El ZIP también tiene que coincidir con el tamaño y el SHA-256 que indica la descripción. Se descomprime en `.update/` (ningún archivo puede salir de esa carpeta) y el launcher se cierra y se abre de nuevo con la versión nueva. Nunca se tocan `launcher.ini`, `cache/`, `data/`, `logs/` ni `screenshots/`; si editaste `controls.ini`, se conserva el tuyo y el nuevo se guarda al lado como `controls.ini.new`. Cierra antes el juego: el launcher no actualiza mientras se ejecuta. Lo que se reemplazó queda en `logs/update.log`.

## Verifica tu descarga

Descarga Vespera solo desde los [Releases](https://github.com/JonathanMXO/vespera/releases) de este repositorio. Cada release indica el SHA-256 de su ZIP y de los dos programas que trae (`bin\vespera.exe`, `vespera-launcher.exe`), en sus notas y en `SHA256SUMS.txt`. Antes de ejecutarlo, compáralos en PowerShell con `Get-FileHash <archivo>`; si alguno es distinto, no lo ejecutes y dinos de dónde lo descargaste.

Vespera es código abierto: todo lo que hace está en este repositorio. Los programas aún no llevan firma digital, por eso algunos antivirus y VirusTotal pueden mostrar alertas heurísticas. Lo que esos motores ven, y por qué:
- **Código escrito en memoria ejecutable:** para ejecutar el juego de consola, como cualquier emulador (no es ofuscación).
- **Estado del teclado:** para F9, F10, F12 y los controles de teclado.
- **Lectura de su propia memoria:** para copias seguras (`ReadProcessMemory` sobre su propio proceso).
- **Comprobación de depurador:** solo justo antes de cerrarse por un error, para que un desarrollador pueda detenerse ahí.
- **Tablas del firmware:** el asesor lee la velocidad de la RAM para avisarte si XMP/EXPO está desactivado.
- **Una copia del launcher en la carpeta temporal:** la ejecuta la actualización para reemplazar los archivos cuando el launcher se cierra.
- **Red:** el launcher lee dos archivos pequeños de los releases de este repositorio para buscar actualizaciones (Avanzado → Buscar actualizaciones lo desactiva); las conexiones del propio juego se quedan en tu PC.

No hay código de contraseñas, navegadores, cookies ni carteras.

## Requisitos y memoria

**Espacio en un SSD.** Juego ~224 GB, Vespera 0,2 GB, la caché de pipelines de `cache/` unos 6 GB y la caché de shaders del controlador de la tarjeta hasta ~25 GB en la unidad del sistema. Con un archivo de paginación de 20 GB, deja unos **50 GB libres en C:** además del espacio del juego. Medido en un Ryzen 5 7535HS con 16 GB de RAM y una RTX 4050 Laptop de 6 GB: la memoria comprometida del sistema llegó a 28,8 GB, así que la RAM más la paginación deben sumar al menos 36 GB.

## Problemas conocidos

- **Texturas que tardan en aparecer en los montajes de cortes rápidos con tarjetas de 6 GB** (por ejemplo, la cinemática anterior a la lancha del capítulo 1). Cada corte salta a un lugar distinto y el juego tiene que cargar texturas y modelos nuevos de golpe. Con 6 GB, la memoria para cargarlos ya está llena con la toma anterior, así que durante unos segundos se ven personas sin textura o con el modelo de menor detalle. En el juego normal, la cámara se mueve de forma continua y suele dar tiempo a liberar y cargar, aunque también puede pasar en la ciudad y dejar alguna escena incompleta. Las tarjetas con 8 GB o más tienen margen para evitarlo.
- **Tatuajes que no se ven al elegirlos.** Los de brazo, espalda y pecho pueden no mostrarse en la tienda. La compra cuenta, y el del brazo apareció bastante después.
- **Tirones largos y bajadas de FPS por la iluminación.** Quedan tirones de más de 0,2 s y, en algunas partidas, una bajada pequeña de FPS que puede durar el resto de la partida.
- **«No se pudo guardar automáticamente».** Salió en dos partidas de prueba y no conocemos la causa. Guarda desde el menú de pausa antes de cerrar el juego.


Windows 10/11 x64, una GPU con **trazado de rayos DXR 1.1** (NVIDIA RTX 20 o más nueva, AMD RX 6000 o más nueva, Intel Arc) y 6 GB de VRAM o más, y **16 GB de RAM**. Sin DXR 1.1 (GeForce GTX, RX 5000 y anteriores) el juego arranca, pero los interiores se ven oscuros y faltan efectos: esas tarjetas no están soportadas. En NVIDIA, reserva una vez la memoria de shaders del controlador (primer inicio → *Reservar memoria NVIDIA*, o Avanzado → *Memoria NVIDIA*): con sus 512 MiB por defecto el juego puede cerrarse con el error `0x887A0005`. El perfil Series S le da al juego los 7.6 GB de memoria de título de la consola, y el juego los va llenando a medida que carga el mundo: que el proceso llegue a **7–8 GB de RAM** tras un rato de juego es lo esperado, no una fuga. En un PC de 16 GB cierra navegadores y otras apps pesadas, y deja que Windows administre el archivo de paginación (o dale al menos 16–20 GB).

## Comunidad y reporte de errores

- **Errores:** [GitHub Issues](https://github.com/JonathanMXO/vespera/issues). En el launcher, **Preparar registros para reportar** crea el ZIP, lo muestra en su carpeta y copia los datos de tu equipo para pegarlos junto a él (o ejecuta `bin\vespera.exe zip-logs`); adjunta el `logs\larp-logs-*.zip` que genera (se quita tu nombre de usuario de Windows), junto con tu GPU, driver, CPU, RAM y perfil (`series-s` / `series-x`).
- **Novedades y ayuda:** [Fluxer](https://fluxer.gg/i4K1jnZd) · [Telegram](https://t.me/+Lcnu3ad0yzgwODMx) (también los botones **Fluxer** y **Telegram** sobre **Jugar** en el launcher)
- Los enlaces de LarpCity de la sección histórica de abajo son del proyecto de origen; por favor, no envíes allí reportes de Vespera.

<details>
<summary>Documentación histórica de LarpCity v1.2.4 (paquetes y enlaces del proyecto de origen)</summary>

## LarpCity (`larp`)

[![CI](https://github.com/larpcity/larp/actions/workflows/ci.yml/badge.svg)](https://github.com/larpcity/larp/actions/workflows/ci.yml)
[![Latest Release](https://img.shields.io/github/v/release/larpcity/larp?label=latest%20stable)](https://github.com/larpcity/larp/releases/latest)
[![License: GPL-3.0-or-later](https://img.shields.io/badge/license-GPL--3.0--or--later-blue.svg)](LICENSE)

**LarpCity** is a modified version of [VIctory](https://github.com/Marvisak/VIctory), a
compatibility layer that runs an Xbox Series title natively on Windows from
files the user supplies. LarpCity is its own project: it is not CNF's original `larp` ("CNF-Larp", the base it started from, see [Credits](#credits-contributors--license)) and not one of the other forks (`larp-amd`, `VIda-LARP`, `larp-amd-linux`, Darner, ...). A current LarpCity build shows `LarpCity vX.Y.Z` after the game's title in the window's title bar (LarpCity releases before v1.2.4 showed `larp NN fps` with no version; a build you compile yourself shows `LarpCity dev`) and writes a `LarpCity ... larp build vX.Y.Z` line to its log at start. The program and its files keep their names: `larp.exe`, the `Larp\` folder, `settings.ini` and every `LARP_*` variable.

**This repository contains no game files, code or assets.** You need your own
copy of the game. It is not affiliated with or endorsed by the game's
developer or publisher.

> **Questions, Saves & Setup Help:** Use **[GitHub Discussions (Q&A)](https://github.com/larpcity/larp/discussions)** or join **[Fluxer](https://fluxer.gg/AIsq2bg7)** (keep **GitHub Issues** for bug reports with `zip-logs`).
>
> **Want to Help Review or Contribute?** Read **[CONTRIBUTING.md](CONTRIBUTING.md)** and check the **[Maintainer & Triage Call (#909)](https://github.com/larpcity/larp/discussions/909)**.
>
> **Radicle P2P Mirror (backup if GitHub is unavailable):** **`rad:z2nvNqdyYH5xcH1zYiBKDdUS7C2cn`** — browse on **[app.radicle.xyz](https://app.radicle.xyz/nodes/iris.radicle.xyz/rad:z2nvNqdyYH5xcH1zYiBKDdUS7C2cn)** or clone directly via `rad clone rad:z2nvNqdyYH5xcH1zYiBKDdUS7C2cn` / `git clone https://iris.radicle.xyz/z2nvNqdyYH5xcH1zYiBKDdUS7C2cn.git`.

---

## Documentation Hub

| Guide | What It Covers |
|---|---|
| **[Releases — Which One Do I Download?](docs/releases.md)** | Stable vs AMD channels, FULL vs UPDATE zips, updating without recompiling shaders, verifying SHA-256 |
| **[Setup, Quick Start & Save Migration](docs/setup-and-quickstart.md)** | Required `Larp\` folder structure, `nv-profile`, VRAM presets (`series-s` vs `series-x`), laptop iGPU fix, save transfers, Vespera Launcher, [MFG Unlocker + Streamline](docs/setup-and-quickstart.md#6-mfg-unlocker-and-streamline-dlss-frame-generation) |
| **[Troubleshooting, Exit Codes & Crash Offsets](docs/troubleshooting-and-crashes.md)** | Instant fixes for `-2005270523`, `-1073741819` (AMD), `-1073740791` (`WaterTarget`), `-2147483645` (`+0x3e42541`, `+0x247af2d`, etc.) |
| **[Controls, Mouse & Keyboard, DualSense & Mods](docs/controls-and-input.md)** | Raw Input mouse capture, default PC action-game keys, custom [`controls.example.ini`](docs/controls.example.ini), native DualSense USB/BT, `mods\` loader |
| **[Community FAQ (Q&A)](docs/faq.md)** | Why RAM/FPS is better (UMA), Ray Tracing & resolution defaults, 5–10 min 8 GB crash fix, Profile Inspector `victory.exe` mistake, building from source |
| **[CLI & Environment Variables Reference](docs/environment-variables.md)** | Every `larp.exe` command and `LARP_*` environment switch |

---

## <a name="original-stock-source-vs-enhanced-fork"></a>Original Stock Source (CNF) vs. LarpCity

Both the **untouched original `larp` release (`1c2a608`)** and **LarpCity** (our enhanced build, the one this README describes) are preserved in this repository:

| Version | Branch / Release | Direct Source ZIP |
|---|---|---|
| **LarpCity (Recommended)** | [`main`](https://github.com/larpcity/larp/tree/main) / [**Latest Release**](https://github.com/larpcity/larp/releases/latest) | [Download LarpCity Source (.zip)](https://github.com/larpcity/larp/archive/refs/heads/main.zip) |
| **Original Stock `larp` by CNF (`1c2a608`)** | [`stock-original`](https://github.com/larpcity/larp/tree/stock-original) branch / `v1c2a608-stock-original` git tag (archive — not on the Releases page) | [Download Stock Source (.zip)](https://github.com/larpcity/larp/archive/refs/tags/v1c2a608-stock-original.zip) |

---

## 5-Step Quick Start

> **Easiest:** Download the **FULL** zip from [**Releases**](https://github.com/larpcity/larp/releases/latest) (e.g. `larp-v1.1.11-windows-nvidia-FULL.zip`, or `-linux-proton-FULL.zip`; AMD Radeon users use the latest **`-amd`** pre-release such as `v1.1.11-amd`) — it is the complete ready-to-run `Larp\` folder (`configure.cmd`, `series-s.cmd`, `series-x.cmd`, `bin\larp.exe`, `bin\dlss\`, `bin\fsr\`, `bin\D3D12\`, `bin\shader-replace\`). This is LarpCity's complete package: no CNF base package or files from another fork are needed. Extract it, run `configure.cmd` once (point it at your own game folder), then `series-x.cmd` / `series-s.cmd`. The smaller **UPDATE** zip (`~15.7 MB`) is only for people who already have a working `Larp\` folder (it replaces `bin\larp.exe` and keeps saves, settings, and shader cache intact).

1. **Extract the FULL release zip** (or, if updating, extract the UPDATE zip over your existing `Larp\` folder).
2. **Run `configure.cmd`** and select your unpacked game folder (containing `game_scarlett_master.exe` and `.rpf` files).
3. **NVIDIA GPUs — Set Shader Heap once.** In File Explorer, Shift-right-click the extracted folder containing `configure.cmd` and select **Copy as path**. Open **Windows PowerShell as Administrator**, type `cd -LiteralPath ` (including the space), paste the quoted folder path, and press Enter. From that folder run:
   ```powershell
   .\bin\larp.exe nv-profile --mb 2048
   ```
   Use `--mb 1024` for 8–10 GB VRAM cards. Run `.\bin\larp.exe nv-profile` from the same folder to check the setting.
4. **Laptops / CPUs with Integrated Graphics:** Go to **Windows Settings > System > Display > Graphics**, add `Larp\bin\larp.exe`, and set it to **High Performance** (your dedicated GPU).
5. **Launch via `series-s.cmd`** (recommended for 8–12 GB VRAM) or **`series-x.cmd`** (16 GB+ VRAM). **Wait for the shader compilation counter at the top of the window to reach 100%** — keyboard, mouse, and controller input are intentionally held until compilation finishes!

---

## Fast Self-Diagnosis (Most Common Issues)

*(Full details and register/offset tables in **[docs/troubleshooting-and-crashes.md](docs/troubleshooting-and-crashes.md)**.)*

| Symptom / Error | Cause & Fix |
|---|---|
| **`exit -2005270523`** (`0x887A0005` after loading screen) | **GPU Device Removed.** On NVIDIA, run `& "C:\path\to\Larp\bin\larp.exe" nv-profile --mb 2048` (or `1024`) from **Admin PowerShell**. On 8–12 GB cards, use `series-s.cmd` and set `stream_budget = 2500` in `options.ini`. |
| **`exit -1073741819`** (`0xC0000005` on **AMD RX 9060 XT / 9070 / 9070 XT**) | If the fault is in **`amdxc64.dll`** during shader compilation, update to the newest **Windows AMD** package from the **AMD Radeon [Test]** pre-release and clear `Larp\cache` before relaunching. See [release channels](docs/releases.md#channels). |
| **`exit -1073740791`** (`WaterTarget: no host copy`) | **Wrong GPU or out of VRAM.** Force `Larp\bin\larp.exe` to **High Performance** in Windows Graphics Settings (fixes laptops/iGPUs), launch `series-s.cmd`, and set `stream_budget = 2000` in `options.ini`. |
| **`exit -2147483645`** (`+0x3e42541` in `crashes.log` after title screen) | **Missing texture DB file.** Verify `<game_dir>\data\ttdb\graphics\ttdb_graphics.ttpf` (`34,411,776` bytes) exists — incomplete game dumps sometimes omit the `graphics\` subfolder. |
| **`exit -2147483645`** (`+0x247af2d` at `System Init`, Frame 0) | **Custom output resolution assert.** **Fixed in [v4+](https://github.com/larpcity/larp/releases/latest)** (`2560x1440`, `1920x1080`, `1664x936`, `1280x720` now launch cleanly via legacy UI layout + 2 MiB-aligned UI pool sizing). On older builds, delete `resolution = ...` from `settings.ini`. |
| **`Error: no replacement shaders: none of these folders exists`** | You ran `larp.exe` outside the full Larp package. Place `larp.exe` inside **`Larp\bin\`** next to `shader-replace\`, `dlss\`, and `fsr\`, and launch via `series-s.cmd` / `series-x.cmd`. |
| **Keyboard / Mouse / Controller doesn't respond at startup** | Wait for the pipeline compilation bar at the top of the screen to finish! For DualSense/controllers, also **close Steam and DS4Windows** so they don't hijack the controller. |
| **Where is `controls.ini`? / How to transfer Darner saves?** | `controls.ini` is optional — copy [`docs/controls.example.ini`](docs/controls.example.ini) to `Larp\controls.ini` to customize keys. For saves, copy **both** `saves\` and `storage\` into `Larp\data\7952987A\` ([guide](docs/setup-and-quickstart.md#4-migrating-game-saves-darner--victory--foxhound--larp)). |
| **Missing voice audio on phone calls** | **Fixed in [`v2026.12.05-enhanced-v5`](https://github.com/larpcity/larp/releases/latest) and later releases** — ported `DECODE_CONVERT_OPUS` + `CONVERT_PCM` sample-rate conversion (`xapu.dll`) and XMA2 overlap carry/resume (`acphal.dll`). Update `Larp\bin\larp.exe` to the latest release. |

---

## Reporting Bugs (`larp zip-logs`)

If you hit an issue not covered above, generate a sanitized log archive (your **Windows username is automatically stripped**):

```powershell
& "C:\path\to\Larp\bin\larp.exe" zip-logs
```

Attach the generated `Larp\logs\larp-logs-*.zip` along with your GPU, driver version, CPU, RAM, and launcher (`series-s` / `series-x`) in **[GitHub Issues](https://github.com/larpcity/larp/issues)** or our **[Fluxer Community Channel](https://fluxer.gg/AIsq2bg7)**.

---

## What's Added in LarpCity (Up to v1.1.11 / v1.1.11-amd)

### Recent Release Highlights
- **v1.1.11 (Current Stable — Windows NVIDIA + Linux/Proton, Cache: NONE from `v1.1.7`–`v1.1.10`):**
  - **Hot Drawn-Pipeline Residency (`drawn-pipelines.txt`):** Records only the graphics pipelines actual draws use (zero hot-path lock contention, saved every 20 s and on exit) and keeps that hot subset resident from your 2nd launch onward — eliminating first-use driving hitches on 16–32 GB PCs without needing 64 GB RAM. Includes a built-in 4 GiB Windows commit-headroom OOM guard, `LARP_PRELOAD=1` skip, and `LARP_KEEP_DRAWN_PIPELINES=0` opt-out.
- **v1.1.11-amd (AMD Radeon [Pre-release Test]):**
  - Includes everything from `v1.1.9` + `v1.1.10` + `v1.1.11` (`#819` float null UAV, `drawn-pipelines.txt`, +12% FPS speedups, direct mouse camera, Series S 4K UI cap, auto TAA bypass with FSR, since reverted) **plus**:
  - **Pixel-shader `WaveReadLaneFirst` heap-index scalarization (#906, `LARP_HEAP_FIRST_LANE=1` on Windows AMD):** targets remaining `0x887A0006` low-VA view-heap page faults on RDNA 2/3/4 (`#151`, `#636`, `#430`) without touching compute shaders.
  - **AMD `amdxc64.dll` compiler-crash survival (#669, `LARP_COMPILER_GUARD=1`):** catches parallel compiler access violations (`#208`) on worker threads, records bad keys to `warm-bad.txt`, replaces the worker, and caps default AMD workers at 8.
  - **Opt-in AMD Radeon Anti-Lag 2 (#671, `F10 -> antilag2` or `LARP_ANTILAG2=1`)** and **Windows-only `LARP_NO_LIVE_QUADS` gate (#1039)** fixing `#1087` rainbow glass/glow on RDNA 4 under Linux/Proton.
- **v1.1.10 (Cache: NONE):**
  - **Direct 1:1 mouse camera ON by default** for KBM (`LARP_MOUSE_CAMERA=stick` or `0`/`off` to restore right-stick emulation).
  - **Series S 4K UI overlay swapchain cap (#1071)**, **Series X shorthand sub-4K presets & virtual-HUD UI pool fix (#1024)**, **automatic game TAA bypass with DLSS/FSR/DittoSR (#518, `LARP_KEEP_GAME_TAA=1` opt-out)** (since reverted: under DLSS/FSR/DittoSR the title runs its FidelityFX path instead of TAA2, so there is no second temporal pass to bypass; `taa` at `default` now keeps the title's own value and `LARP_KEEP_GAME_TAA` is gone), **Series S mode 7→6 TAA2 fallback & auto-detected `dlss\`/`fsr\` folders (#444)**, **built-in RTX 40/50 MFG Unlocker `2x`–`6x` (#640)**, **F10 Streamline/larp FG pacing switch (#503)**, **opt-in warmed graphics pipeline residency (#915, `LARP_KEEP_GRAPHICS_PIPELINES=1`, 64 GB+ RAM)**, **bounded parallel DXC builds (#531)**, and 14 maintainer-merged CPU/memory/stability fixes (`#768`, `#778`, `#805`, `#809`, `#911`, `#914`, `#934`, `#939`, `#940`, `#1095`, `#1096`, `#1106`, `#1111`, `#1127`).
- **v1.1.9 (Cache: NONE):**
  - **Measured RTX 3070 Ti A/B speedup:** **+12% median FPS** (`20.9 → 23.4`), **-20% p95** (`60.3 → 48.0 ms`), **-21% p99** (`66.6 → 52.7 ms`), **-41% longest spike** (`714.5 → 420.6 ms`) via once-per-submission buffer uploads, AVX2 shadow diffing, lock-free `RangeSet`, and DirectStorage scratch reuse (`#926`, `#899`, `#820`, `#811`, `#827`, `#868`, `#866`).
  - **RTX 5090 / Blackwell world-entry crash fix (#819)** (typed null UAVs match float channel formats), **8–12 GB VRAM pressure relief (#887, #641 `LARP_KEPT_MIPS_MB=512`)**, stale DLSS history reset (`#590`), and opt-in `LARP_REFLEX_SLEEP=0` (`#871`, `#770`).
- **v1.1.8 (Cache: NONE):**
  - Progressive host RAM leak fixed (`#795`, `#826`), 5-second periodic stutters removed (`#464`, `#497`), audio stutter/crackle fixed (`#515`, `#860` `LARP_AUDIO_LOCK=1`), hybrid-GPU laptop auto-selection (`#852`), DualSense R2 stuck-trigger fix (`#875`), 240Hz+ DSC borderless fix (`#804`), native `5120×1440` (`#508`), reversible F10 performance preset (`#824`), Linux/SteamOS/Proton `#755`/`#738`/`#720`/`#498`, and `v1.1.8-amd` live-quads breakthrough (`#353`/`#430`).
- **v1.1.7:** driver/adapter/PIX-scoped Windows PSO blobs (`#376`), NVIDIA 616.x 40–139 GB `ptxas` OOM leak fix (`#249`/`#452`), RAM-aware 9/12 pipeline workers (~8% faster cold compile) + blob-writer exit flush, configurable `LARP_PIPELINE_CACHE_DIR` / `pipeline_cache_dir` (`#512`), MFG Unlocker auto-Streamline backend (`#492`/`#438`/`#473`), per-minute `memory:` diagnostics (`#468`), Agility SDK loader (`#139`), crash stack-dump/watchdog switches (`#140`), full mouse button mapping, and optional Defender cache exclusion `.bat`.
- **v1.1.3 – v1.1.6:** `#335` BRDF/LUT drop fix, `#240` d16 integer view fix, `#227` dual-heap (1M + 2M) replacement shaders across all channels, `#153` vehicle auto-center & handbrake, `#296` live ultrawide HUD placement/scale, `#247` AMD loop register reduction, `#320`/`#301`/`#306` cross-page shader/readback/hot-path perf, `#309` `LARP_SKIP_INTRO`/`LARP_SKIP_BINK`, `#211` frame-82 audio lock fix, BC7 texture decode fix, native `3440×1440`, tabbed `F10` menu + live Controls editor, black ground tiles & save safety fixes.
- **v1.0.6 – v1.1.2:** FULL ready-to-run zips, FG UI/HUD exclusion, MVFG any-GPU frame gen, Streamline FG, DittoSR, direct 1:1 mouse camera & world-map mouse, first-person view (`F7`), wave64 stall-guard retry, Wine/Proton fixes, phone-call Opus/XMA2 audio fix, custom resolutions (`1440p`/`1080p`/`936p`/`720p`), water mosaic fix, aspect-ratio pillarbox, and 9-language UI localisation.

### Core Built-in Features
- **11-Language UI Localisation (`--lang` / `LARP_LANGUAGE` / `F10` Language Menu):** English, Deutsch, Français, Español, Italiano, Polski, Português (Brasil), Русский, Türkçe, 简体中文, and 繁體中文.
- **Full Mouse & Keyboard + Live `F10 → Controls` Editor (`LARP_CONTROLS=auto|mnk|pad`):** Raw Input mouse look, direct 1:1 camera, world-map mouse, full mouse-button bindings, keyboard driving toggle, and custom `controls.ini`.
- **Native DualSense / DualSense Edge / DualShock 4 HID** (USB & Bluetooth) with rumble, lightbar (`LARP_DS_LIGHTBAR`), adaptive triggers (`LARP_DS_TRIGGERS=1`), and PlayStation / PC keycap prompts (`LARP_PROMPTS=auto|playstation|keys|xbox`).
- **Upscalers & Frame Gen:** DLSS, FSR, DittoSR, MVFG, NVIDIA Streamline FG (`LARP_FG_BACKEND=streamline`, or picked automatically when `LARP_MFG_UNLOCKER=1` and the Streamline files are present), Reflex, HDR10 (`LARP_HDR=1`), live Exposure slider, and `LARP_MFG_UNLOCKER=1`. The multiplier is chosen in the MFG Unlocker menu (Backspace by default), not only in `F10`. Setup: [docs/setup-and-quickstart.md](docs/setup-and-quickstart.md#6-mfg-unlocker-and-streamline-dlss-frame-generation).
- **Built-in Tools:** `larp nv-profile` (auto NVIDIA shader heap without Profile Inspector), `larp zip-logs` (sanitized log packager), startup hardware/driver advisor, `mods\` DLL/ASI loader, and `LARP_TRAINER=1`.

---

## Building from Source

Requirements: Windows 10/11 x64, Rust (`stable`), Visual Studio 2022 C++ Build Tools, and Windows 10/11 SDK (`dxc.exe`).

```powershell
$env:RUSTUP_TOOLCHAIN = 'stable'
cargo test --workspace
cargo build --release -p larp
# Then copy target\release\larp.exe into your Larp\bin\ folder!
```

See **[CONTRIBUTING.md](CONTRIBUTING.md)** for PR rules, CI checks, and how to join our triage/reviewer team.

---

## Credits, Contributors & License

### Upstream Foundations
- **CNF (`larp` commit `1c2a608`, `GPL-3.0-or-later`)** — original `larp` base preserved untouched on the [`stock-original`](https://github.com/larpcity/larp/tree/stock-original) branch.
- **[VIctory](https://github.com/Marvisak/VIctory)** by Marvisak and contributors (`GPL-3.0-or-later`).
- **[Darner](https://github.com/tyr0nsur/Darner)** and contributors (`GPL-3.0-or-later`) for DualSense HID, button prompts, `nv-profile`, HDR10, exposure, AMD `amdxc64` fixes, phone audio, direct mouse camera, and Z-ROX controller hold.
- **[XCL](https://github.com/ivall/xcl)** by ivall and contributors (`GPL-2.0-only`) as behavioral reference.

### Community Contributors & Maintainers
Huge thanks to everyone whose PRs, debugging, DRED/RGD captures, and hardware testing made LarpCity possible:
- **Core Reviewers, GPU, Shaders, Memory & Stability:** `@vanya890`, `@ZerefDragnee1l`, `@Kal0s-design`, `@weidana678-star`, `@snakeed`, `@erdtreefaithful`, `@yyc160`, `@kadiratesdev`, `@ambrosia-works`, `@Lakanya`, `@smacket-dev`, `@prikhi`, `@SteamEngineAmur`, `@ExzoTikStyle`, `@unluckiestly`, `@mikakod`, `@az1111mb`, `@HolyRoses`, `@DriifterSelf`, `@Logan1h`, `@iws322112`, `@rtho782`, `@kirksw`, `@talfour`, `@Sans0001010`, `@owsware`, `@Bud-Open`, **Mitto** (`drawn-pipelines.txt` hot-PSO residency design).
- **AMD RDNA Debugging, Live-Quads Breakthrough & Community Forks:** `@Dyll-Dot`, `@Skilletz-ttv`, `@Spo7ty`, `@iceboerg00` (`larp-amd`), `@Bov3rs` (`larp-amd`), `@Zelbrad` (`VIda-LARP`), `@StormicK` (`larp-amd-linux`), `@MrStuffnStuff` ([`MrStuffnStuff/larp-amd-linux`](https://github.com/MrStuffnStuff/larp-amd-linux)).
- **Linux / SteamOS / Proton:** `@cadae`, `@r32601366`.
- **Controls, Input, Ultrawide, UI & Localisation:** `@greedtv92`, `@IndianStalker`, `@Kassadd`, `@860776819`, `@Logard0`, `@Lynat1k`, `@Wraithstalker90`, `@H-Bole`, `@Magn-coder`, `@SheppardX`, `@Omnicrash`, `@compl3xity1337`.
- **Fluxer Community Moderators:** **Xinsys** (`Xinsys#6772`) and **NotPecunia** (`9soqko#7988`).

Licensed under **GPL-3.0-or-later**. See [LICENSE](LICENSE).

</details>
