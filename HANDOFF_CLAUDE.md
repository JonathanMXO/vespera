# HANDOFF PARA CLAUDE — Orquestador y Release Lead de Kestrel

> **Fecha de relevo:** 2026-12-09 · **HEAD base en `main`:** `45396c3` (este archivo se añade en el commit siguiente)
> **Autor / Firma pública del proyecto:** **JonathanMXO**
> **Idioma con el usuario:** Español (términos técnicos en inglés cuando correspondan al código).

Este documento entrega a **Claude** todo el contexto técnico, operativo, histórico y de comunicación para asumir el rol de **orquestador principal** mientras la cuota semanal de Antigravity se renueva: dirigir el **Test #13+**, cerrar los últimos ajustes, empaquetar el **release portable de Kestrel** y gestionar la comunicación técnica y comunitaria (**X, Fluxer y Telegram**).

---

## 1. Reglas Inviolables del Proyecto

1. **Regla estricta de nombres:** **NUNCA** escribas el nombre comercial del juego en código, comentarios, commits, documentación, logs ni borradores internos — usa **siempre `GAME TITLE`** (y `[GAME TITLE]` como marcador si redactas un borrador para que JonathanMXO decida qué poner al publicar).
2. **Licencia y créditos (`GPL-3.0-or-later`):**
   - Mantén `LICENSE` (`GPL-3.0-or-later`) y `CREDITS.md` íntegros.
   - Acredita siempre a **LarpCity (`larpcity/larp`, hasta `v1.2.4`)**, **`larp` original (`CNF`)**, **VIctory**, **Darner**, **DILIH (`larp-dilih 1.2.3`)**, **XCL** y librerías de terceros descargadas por el usuario (SDL3, Agility SDK, DLSS / Streamline / FSR).
3. **Cero piratería / cero archivos propietarios en releases o comunidad:**
   - El paquete `.zip` portable generado por `scripts/package-release.ps1` **JAMÁS** debe incluir archivos de `GAME TITLE`, `saves/`, `storage/`, logs locales ni DLLs propietarias redistribuidas de DLSS/Streamline.
   - Todo arte propio del proyecto (`launcher/backdrop.jpg`, `kestrel-avatar.jpg`) es 100% original.
4. **Portabilidad:**
   - `D:\GAME_TITLE_DEV` es **solo el entorno local de trabajo** de esta PC (por espacio en SSD). Nunca hardcodear `D:\` en código, launcher ni scripts de usuario final.
   - `kestrel-launcher.exe` debe seguir siendo un **único ejecutable portable autocontenido** (con `backdrop.jpg` embebido como recurso, y soporte opcional de `backdrop.jpg`/`backdrop.png` junto al `.exe`).
5. **Calidad visual:** Mantener **RTGI y reflejos RT** de Series S activos por defecto (no recortar RT globalmente salvo petición explícita del usuario).

---

## 2. Entorno de Trabajo, Hardware y Mapa de Carpetas

### Hardware de pruebas (PC de JonathanMXO)
- **CPU:** AMD Ryzen 5 7535HS (6C / 12T)
- **GPU:** NVIDIA RTX 4050 Laptop **6 GB VRAM** (5,920 MiB totales · **DXGI budget 5,152 MB** · `GPUUploadHeapSupported = true` / Resizable BAR activo)
- **RAM:** 16 GB DDR5 (4800 MT/s; asesor avisa 5600 MT/s nominal)
- **Pantalla:** 1920×1080 @ **125% DPI** · Windows 11 · PowerShell 5.1

### Rutas y Worktrees
- **Repo principal (`main`):** `D:\GAME_TITLE_DEV\repo`
- **Worktree Claude (`feat/vram-6gb-perf`):** `D:\GAME_TITLE_DEV\wt-claude`
- **Worktree ChatGPT/Codex (`feat/release-packaging`):** `D:\GAME_TITLE_DEV\wt-codex` *(ChatGPT alcanzó límite de 5 h el 2026-12-09 03:14; su trabajo en `wt-codex` ya fue rescatado, commiteado como `75534d5` y mergeado a `main` en `45396c3` — cuando recupere cuota, sincroniza su rama con `main` si necesitas delegarle docs/scripts/launcher).*
- **Runtime desplegado (lo que ejecuta el usuario):** `D:\GAME_TITLE_DEV\runtime\kestrel\`
  - Emulador: `D:\GAME_TITLE_DEV\runtime\kestrel\bin\kestrel.exe`
  - Launcher nativo portable: `D:\GAME_TITLE_DEV\runtime\kestrel\kestrel-launcher.exe`
  - Script rápido Series S: `D:\GAME_TITLE_DEV\runtime\kestrel\kestrel-series-s.cmd` (`bin\kestrel-launch.ps1`)
  - Log de la última corrida: `D:\GAME_TITLE_DEV\runtime\kestrel\logs\play.log`
  - Capturas organizadas por sesión: `D:\GAME_TITLE_DEV\runtime\kestrel\screenshots\YYYY-MM-DD_HH-MM-SS\`
  - Configuración en juego (`F10`): `D:\GAME_TITLE_DEV\runtime\kestrel\data\7952987A\settings.ini`
  - Controles KBM activos: `D:\GAME_TITLE_DEV\runtime\kestrel\controls.ini`
  - Avatar listo para redes: `D:\GAME_TITLE_DEV\runtime\kestrel\kestrel-avatar.jpg`
- **Entorno Rust / DXC:** `. D:\GAME_TITLE_DEV\env-dev.ps1` (Rust `1.98.1`, DXC `1.10`, `CARGO_TARGET_DIR = D:\GAME_TITLE_DEV\target`).

### Configuración activa de referencia en pruebas (6 GB VRAM)
- `settings.ini`: `language=es`, `upscaler=dlss`, `upscaler_mode=balanced` (`1120×624`), `upscaler_sharpening=0.4` (NIS), `frame_generation=2x`, `frame_generator=dlss`, `reflex=on`, `texture_detail=1 level down`, `bvh_quality=low`, `rt_local_shadows=low` (todo editable en vivo en `F10`).
- `bin\kestrel-launch.ps1`: `LARP_KEPT_MIPS_MB='96'`, `LARP_TEXHEAP_BLOCK_MB='16'`, `LARP_AUDIO_LOCK='1'`, `LARP_PROMPTS='keys'`, `LARP_KEYBOARD_DRIVING='1'`.

---

## 3. Comandos Exactos de Build, Pruebas y Despliegue (y Trampas Conocidas)

> **Trampas importantes en Windows PowerShell 5.1:**
> - **NO** combines `$ErrorActionPreference = 'Stop'` con `cargo ... 2>&1` (PowerShell 5.1 aborta con los mensajes de progreso de Cargo por `stderr`). Revisa `$LASTEXITCODE` directamente.
> - **NO** uses `&&` ni `||` (usa `; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }`).
> - `larp-gpu` tiene **2 tests preexistentes** que fallan (`fence::tests::null_event_*`); corre módulos dirigidos.
> - `larp-hle` tiene un test que flaquea en paralelo (`dstorage::queue_tests::close_lane_releases_unsubmitted_mip_destinations`); corre `larp-hle` siempre con `-- --test-threads=1`.
> - `scripts\build-launcher.ps1` **siempre** escribe en `D:\GAME_TITLE_DEV\repo\target\launcher\kestrel-launcher.exe`; recuerda copiarlo explícitamente a `D:\GAME_TITLE_DEV\runtime\kestrel\kestrel-launcher.exe`.
> - `locales/*.json`: los **11 archivos** deben tener exactamente el mismo conjunto ordenado de claves (`648` claves actuales) y los mismos placeholders `{0}`, `{1}` que `en.json` — validado por `cargo test -p larp-core --locked`.
> - `docs/kestrel/controls.ini`: se valida en compilación/test mediante `include_str!` en `kestrel_controls_match_the_default_pad_layout`. No agregues claves INI desconocidas sin actualizar `mouse.rs`.

### Compilar y desplegar `kestrel.exe` (`--release`)
```powershell
. D:\GAME_TITLE_DEV\env-dev.ps1
Set-Location 'D:\GAME_TITLE_DEV\repo'
cargo build --release --locked -p larp
if ($LASTEXITCODE -eq 0) {
    Copy-Item 'D:\GAME_TITLE_DEV\target\release\larp.exe' 'D:\GAME_TITLE_DEV\runtime\kestrel\bin\kestrel.exe' -Force
}
```

### Compilar, probar y desplegar `kestrel-launcher.exe`
```powershell
Set-Location 'D:\GAME_TITLE_DEV\repo'
.\scripts\build-launcher.ps1
if ($LASTEXITCODE -eq 0) { .\scripts\test-launcher.ps1 }
if ($LASTEXITCODE -eq 0) {
    Copy-Item 'D:\GAME_TITLE_DEV\repo\target\launcher\kestrel-launcher.exe' 'D:\GAME_TITLE_DEV\runtime\kestrel\kestrel-launcher.exe' -Force
}
```

### Suite de pruebas recomendada antes de cada deploy / release
```powershell
. D:\GAME_TITLE_DEV\env-dev.ps1
Set-Location 'D:\GAME_TITLE_DEV\repo'
cargo test -p larp-core --locked
cargo test -p larp-gpu --locked -- heapfeed::
cargo test -p larp-gpu --locked -- mips::
cargo test -p larp-gpu --locked -- cardmem::
cargo test -p larp-gpu --locked -- shadow::
cargo test -p larp-gpu --locked -- overlay::
cargo test -p larp-gpu --locked -- screenshot_tests
cargo test -p larp-gpu --locked -- host::prep_parts_tests
cargo test -p larp-hle --locked -- --test-threads=1 gameinput::mouse::tests
cargo test -p larp-hle --locked -- --test-threads=1 auto_start_tests
cargo test -p larp-hle --locked -- --test-threads=1 settings::look::
cargo test -p larp-hle --locked -- --test-threads=1 settings::share::
.\scripts\test-launcher.ps1
.\scripts\test-package-release.ps1
```

### Empaquetar el release portable (`.zip` + `SHA256SUMS.txt`)
- Dry-run de validación: `.\scripts\package-release.ps1 -DryRun`
- Empaquetado real: revisar parámetros en `scripts/package-release.ps1` (manifiesto explícito, salida en `target/release-pkg/`, verifica cero archivos de `GAME TITLE`, genera `SHA256SUMS.txt`).

---

## 4. Bitácora Completa de Desarrollo, Descubrimientos y Logros (Tests #1–#12)

> Consulta también `D:\GAME_TITLE_DEV\repo\BENCHMARKS.md` (tabla detallada de todos los tests) y `RELEASE_TODO.md`.

### A. Evolución de Rendimiento (GPU / CPU / VRAM / RAM)
| Hito / Test | Cambio principal | Resultado medido (RTX 4050 6 GB · 1080p) |
|---|---|---|
| **Test #7 → #8** | Evacuación en vivo acotada a 1 pasada/frame + 500 µs (`18bad69`) | `preparing` cayó de **27–41 ms → 5.7–11.5 ms**; 0 glitches, 0 crashes. |
| **Test #9** (36 min, 74 capturas) | DLSS Balanced + NIS `0.4` + DLSS-FG `2×` + `LARP_KEPT_MIPS_MB=96` + diagnósticos `uploads`/`shadow` (`47c2a36`, `5ace19d`, `960dd73`, `66bf31a`) | **44–58 fps** interiores, **32–40 fps** conduciendo, 0 crashes/glitches. Descubierto: `heaps' free` hacía picos de **468–769 MB** y `4.2–6.9 ms` de `uploads` estaban en envíos de copy queue. |
| **Test #10** (47 min, 42 capturas) | Modo acelerado adaptativo de evacuación (`02dbaaa`: `heaps' free ≥ 300 MB` hasta `< 240 MB`, 12 tex/f, 3× ritmo, hasta 50% lleno) + desglose por clase de `uploads` (`def610b`) | `heaps' free` bajó activamente en autopista a **221–253 MB** (recuperando **220–500 MB** en vivo; `mip handles` `0.7 ms`). **Hallazgo clave:** **7,678–16,310 `CopyBufferRegion`/frame** eran solo del `fed heap` (**5.5–11.2 ms** = 85% de `uploads`). |
| **Test #11** (18 min, 27 capturas) | `fed heap` escrito **in-place en `GPU_UPLOAD`** (`8492439`, `LARP_FED_IN_PLACE=1`, sin copias ni staging) | **`fed heap copies`: 7,678 → 0** (`total copy calls`: 7,584 → 179, **-97.6%**). **`uploads`: 6.5 → 1.5 ms**, **`preparing`: 9.9 → 5.2 ms (-47%)**. Mediana **~44.6 fps** con FG (**68.1%** del tiempo ≥40 fps, interiores **48–61 fps**). VRAM bajó **-160 MB** (`5.51 GB` med), RAM privada **4.68 GB**. |
| **Test #12** (22 min, 28 capturas) | Escritura in-place **sin lock** (`d8bbeac`, `LARP_FED_UNLOCKED=1`) + desglose de `textures` (`ff01a3e`) | Lock de `heapfeed` cayó de **3.3–3.7 ms → 0.00–0.01 ms** (`0.0` colisiones). Piso mínimo de FPS casi se duplicó (**7.0 → 13.3 nativos**, el usuario notó fluidez inmediata), VRAM bajó a **5.37 GB med**. **Hallazgo clave:** dentro de `textures` (`2.9 ms` med / `5.7` p90 / `10.0` máx), **4.4–6.0 ms** eran 308–569 `CopyTextureRegion`/frame de `mip handles` y **1.8–2.5 ms** eran 416–595 slots del drain. |
| **Listo para Test #13** (`02f7c9f`, ya desplegado en `kestrel.exe`) | `b96f48c` (`LARP_MIP_EARLY_TEXTURES=1`: crea texturas en worker DirectStorage), `da0868f` (`LARP_MOVE_COPIES_CAP=1`: tope 64/144 copias/pasada), `3a7461d` (`LARP_DRAIN_ONCE=1`: deduplica slots del drain), `130585a` (telemetría fina) | **Pendiente medir en Test #13.** Objetivo: bajar `textures` p90 de `5.7–10.0 ms` a `< 2–3 ms`. |

### B. Identidad Visual "Vice Noir", Launcher y Menús
- **Paleta oficial Kestrel Vice Noir:** obsidiana `#09080C`, rosa neón Vice `#FF2E93`, morado eléctrico `#9D4EDD`, texto `#F5F1FA`.
- **Launcher nativo portable (`launcher/Launcher.cs`, `launcher/Ui.cs`, `launcher/backdrop.jpg`):**
  - C# WinForms puro, compilado en 1 archivo (`kestrel-launcher.exe`, ~185 KB), **0 MB RAM/VRAM en juego** (`close_on_play=on`).
  - Arte costero Vice Noir original embebido como recurso (`kestrel.backdrop.jpg`) + tarjetas de cristal oscuro traslúcido (`GlassFill` + `GlassScroll` sin arrastre de píxeles) + emblema **K** geométrico.
  - `AdvancedForm` rediseñado en 2 columnas apto para **1080p @ 125% DPI** sin recortes ni scroll de ventana completa.
  - **100% traducido al español** (etiquetas, ayudas, botones y diálogos; commit `75534d5`).
- **Ventana del juego (`host.rs`, `theme.rs`):**
  - Título limpio `| Kestrel · <fps> fps · <ms> ms · <draws> draws` (sin `LarpCity dev`; atribución en log).
  - En Windows 11: barra obsidiana (`DWMWA_CAPTION_COLOR`), borde morado neón (`DWMWA_BORDER_COLOR`), texto blanco y **icono K Vice Noir** sintetizado vía `CreateIconIndirect` + `WM_SETICON` (`32×32` y `16×16`).
- **Menús y Overlays in-game (`overlay.rs`, `look.rs`, `extra.rs`, `locales/*.json`):**
  - **`F10` (`KESTREL · AJUSTES`):** tema `Kestrel (Vice Noir)` por defecto + selector en vivo (`Kestrel`, `Obsidian`, `Plum`), pestaña `Controles` 100% en español con los 50 controles rebindeables en vivo sin reiniciar (`keyboard_driving` incluido), y **`Salir del juego` (`Salir ahora`)** con doble confirmación y cierre ordenado vía `lifecycle::end_title` (suspende en ~58 ms y guarda caché de pipelines).
  - **`F9`:** barra minimalista con **`VRAM`** dinámico; panel detallado compacto con **`RAM` física** (`WorkingSetSize`), `VRAM`, gráfica rosa y desglose de pools.
  - **`F12` / `Impr Pant`:** aviso reducido a **`1.2 s`**, capturas organizadas automáticamente en subcarpetas por sesión **`screenshots\YYYY-MM-DD_HH-MM-SS\`** (no crea carpetas vacías si no tomas fotos).

### C. Controles KBM y UX de Arranque
- **Auto-avance de pantalla inicial vacía (IIS) (`gameinput.rs`, `overlay.rs`, `make.rs`, `apu.rs`, `xstore.rs`, `xuser.rs`):**
  - Al terminar pipelines muestra banner Vice Noir **`KESTREL LISTO · Entrando al menú...`** y tras 350 ms envía un pulso limpio de 160 ms (`A` + `Enter`). Se desarma permanentemente al recibir `XUserAddAsync`, primer paquete de audio (`apu.rs`), `xstore`, `> 40 draws/frame` o pulsación manual (`LARP_AUTO_START=0` para desactivar). **Verificado en Test #11 y #12: entra al menú en ~0.57 s al 1.er intento.**
- **Arreglos KBM recientes (`7c121f6`, `69477e6`):**
  - **Teléfono dentro del auto (`Ctrl`):** `drive_cruise = CTRL` ya solo suprime `B` mientras aceleras (`W + Ctrl`); suelto de `W`, `Ctrl` vuelve en Contactos y cuelga llamadas (`VOLVER [Ctrl]`).
  - **Mapa directo con `M`:** máquina de estados `MapShortcut` (`380 ms` settle tras `is_pause_menu_open()` + hasta 3 reintentos de `A`, cierra directo si ya estás en el mapa; `Esc`/`P` abren pausa normal). **Pendiente validar en Test #13.**
  - **Rueda de radio (`Q`):** mientras mantienes `Q` en el auto, **`Tab` / `E`** y **rueda del ratón arriba/abajo** (pulso 90 ms a `LB`/`RB`) cambian de emisora en ambas direcciones.
  - **Puenteo / minijuego de doble stick en auto (`[WASD] + (R)`):** `(R)` es el **stick derecho** (`Alt + ratón`, `Mouse5 + ratón` o `I/J/K/L`); mientras se acciona al volante, **`WASD` automáticamente gira el stick izquierdo en 360°** (además de `F5` para alternar modo a pie manualmente y `F7` para primera persona). **Pendiente validar en Test #13.**

---

## 5. Plan Inmediato para Claude como Orquestador

### Fase 1 — Test #13 (ya compilado y desplegado en `runtime\kestrel\`)
1. Cuando JonathanMXO corra el **Test #13**, analiza `D:\GAME_TITLE_DEV\runtime\kestrel\logs\play.log` y la nueva subcarpeta de capturas en `screenshots\`:
   - Verifica el impacto de tus 3 optimizaciones de `textures` (`LARP_MIP_EARLY_TEXTURES`, `LARP_MOVE_COPIES_CAP`, `LARP_DRAIN_ONCE`): cuánto bajaron `their copies recorded and sent` (antes `4.4–6.0 ms`), `making N host textures` y `drain's slots` (antes `1.8–2.5 ms`).
   - Confirma con el usuario que **`M` abre el mapa directo**, el **puenteo de auto (`WASD` + `Alt+ratón`/`I-J-K-L`)** funciona bien, el **launcher 100% en español** se ve sin textos cortados y no hay regresiones visuales.
   - Registra el **Test #13** en `BENCHMARKS.md`.
2. Si el Test #13 confirma los 3 defaults de `textures` sin regresiones:
   - Retira los flags temporales de A/B que planeaste (`LARP_MIP_EARLY_TEXTURES`, `LARP_MOVE_COPIES_CAP`, `LARP_DRAIN_ONCE`) si ya no hacen falta, dejando el código limpio para el release.
   - Evalúa si queda algún último ajuste seguro de rendimiento/VRAM o si ya congelamos `v1.0.0-beta` / `v1.0.0`!

### Fase 2 — Congelar y Empaquetar el Release Portable
1. Verifica `RELEASE_TODO.md` punto por punto.
2. Compila con `LARP_BUILD` (ej. `$env:LARP_BUILD = 'v1.0.0'` antes de `cargo build --release --locked -p larp`) para que la barra de título y los logs muestren **`Kestrel v1.0.0`** en lugar de `dev`.
3. Recompila `kestrel-launcher.exe` y corre **toda** la suite de pruebas (Sección 3).
4. Ejecuta `.\scripts\package-release.ps1` para generar el `.zip` portable y `SHA256SUMS.txt` en `target/release-pkg/`, e inspecciona el contenido del `.zip` para garantizar **cero archivos propietarios de `GAME TITLE`**, cero rutas `D:\` y `CREDITS.md` + `LICENSE` + `README.md` + `controls.ini` presentes.

### Fase 3 — Comunicación y Lanzamiento (JonathanMXO)
- **Canales oficiales ya creados y configurados:**
  - **Fluxer (permanente, sin caducidad):** `https://fluxer.gg/i4K1jnZd`
  - **Telegram (canal oficial):** `https://t.me/+Lcnu3ad0yzgwODMx`
  - **Firma en todas las publicaciones:** **JonathanMXO**
- **Activos visuales listos:**
  - Avatar Vice Noir: `D:\GAME_TITLE_DEV\runtime\kestrel\kestrel-avatar.jpg`
  - Fondo del launcher (banner 16:9): `D:\GAME_TITLE_DEV\repo\launcher\backdrop.jpg`
  - Mejores capturas ya seleccionadas para X / comunidad:
    - Día bahía (`45 fps`, `VRAM 5.0 GB`): `D:\GAME_TITLE_DEV\runtime\kestrel\screenshots\2026-12-09_00-27-33\kestrel-20261209-002744-f9735-03.png`
    - Atardecer reflejos RT (`FG 39`): `D:\GAME_TITLE_DEV\runtime\kestrel\screenshots\kestrel-20261208-224325-f15138-04.png`
    - Puente + tráfico + ciudad: `D:\GAME_TITLE_DEV\runtime\kestrel\screenshots\kestrel-20261208-230804-f47232-31.png`
    - Interior RT `61 fps`: `D:\GAME_TITLE_DEV\runtime\kestrel\screenshots\2026-12-09_00-27-33\kestrel-20261209-003223-f17024-12.png`
    - Menú `F10` Vice Noir + `Salir del juego`: `D:\GAME_TITLE_DEV\runtime\kestrel\screenshots\2026-12-09_00-27-33\kestrel-20261209-004052-f31209-27.png`
- **Hilo de X (bilingüe ES + EN):** ya fue redactado en 7 partes (≤ 280 chars c/u) con métricas reales de Test #11/#12 y ambos enlaces en el post 7/7; actualízalo con las cifras del Test #13 y el enlace del release cuando publiquen.
- **Si ChatGPT (`wt-codex`) vuelve a estar disponible:** puedes delegarle tareas sin solapamiento (notas de versión bilingües, changelog, docs, revisión de `.bat`/launcher) mientras tú llevas la integración en `D:\GAME_TITLE_DEV\repo` (`main`), el compilado `--release` y la publicación.

---

*Relevo preparado con el árbol limpio en `D:\GAME_TITLE_DEV\repo` y ambos binarios (`kestrel.exe` y `kestrel-launcher.exe`) desplegados y verificados.*
