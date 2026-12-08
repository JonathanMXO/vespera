# Coordinación Multi-Agente — Proyecto Kestrel (GAME TITLE)

> **REGLA OBLIGATORIA DE NOMENCLATURA:** Nunca nombrar el juego por su título comercial en código nuevo, docs, commits, comentarios ni reportes. Referirse siempre a él como **`GAME TITLE`**.

## 1. Objetivo y Base Actual
Construir, optimizar y estabilizar **Kestrel** (`GPL-3.0-or-later`), nuestra compilación derivada orientada a **GPUs de 6–8 GB VRAM y 16 GB RAM**, máxima calidad gráfica estable (manteniendo Ray Tracing Series S) y jugabilidad 100% completa con teclado y ratón para **GAME TITLE**.

- **Base definitiva (`main`):** Rebaseado a **`LarpCity v1.2.4`** (`larp-1.2.4`, `GPL-3.0-or-later`) + nuestro **Kestrel Launcher** nativo (`launcher/`), aportando:
  - **42 traducciones wave32 exactas** + 86 fuentes `.hlsl` en `shaders/replace/`.
  - **`LARP_KEPT_MIPS_MB`** nativo y **sin `LARP_COPY_SLABS` (518 MB VRAM)** de `1.2.3`.
  - **`ClipCursor` 1×1 centrado** (el ratón ya no se escapa a la barra de tareas).
  - **Panel `F9` en español/inglés + contador FPS minimalista** y **menú `F10` con pestañas + editor de controles**.
  - **Conducción KBM completa** (autos, botes, motos y aeronaves), `drawn-pipelines.txt`, audio XMA 16-byte carry, `#1071` 1080p real y guardia anti-NaN DLSS.
- **Respaldos y tags de referencia en Git:**
  - `archive/kestrel-dilih-1.2.3` (`84a5c8c`) y `archive/kestrel-v1.1.11` (`125eb13`)
  - `claude-v2-16mb-texheap` (`79c9690`): implementación de Claude (16 MiB heaps + `OldestEmptyBlock` + reserva `budget/48` + `mips.rs` sparse-first)
  - `dilih-1.2.3-base` (`1d1c517`): referencia directa para cherry-pick limpio de `bcpack/avx2.rs`, los 2 hashes wave32 extra (`0xf0c9`, `0xeb9a`), `LARP_FILLED_LEVELS` y `LARP_PLACED_PADDING`
  - `codex-v2-launcher` (`796227c`): Kestrel Launcher v1 con modo *Fire & Exit* (`Detached.cs`).

## 2. Hardware de Prueba Actual (Perfil Objetivo Local)
- **CPU:** AMD Ryzen 5 7535HS (6 núcleos / 12 hilos, Zen 3+, AVX2) + iGPU Radeon integrada.
- **GPU dedicada:** NVIDIA GeForce RTX 4050 Laptop GPU — **6,141 MiB (~6 GB VRAM; presupuesto útil D3D12 ~5,152 MB)**, Driver `616.92`, DXR 1.1, Mesh Shaders, DLSS + DLSS-G + Reflex.
- **RAM:** 16 GB (15.24 GB utilizables) · Commit Limit ~28.7 GB.
- **Pantalla:** 1920×1080 nativos (escala 125% Windows).
- **Portabilidad (`RELEASE_TODO.md`):** Nunca hardcodear `D:\` ni rutas locales en código, scripts o launcher.

## 3. Entorno de Compilación Local
Antes de ejecutar `cargo` en cualquier terminal:
```powershell
. ..\env-dev.ps1
cargo test -p <crate> --locked
cargo build --release -p larp --locked
```
- **No** descargar toolchains ni crear `target/` en `C:\`.
- **No** modificar archivos de datos de GAME TITLE.

## 4. División de Roles y Ramas (Git Worktrees)

| Agente | Worktree | Rama asignada | Ownership EXCLUSIVO | Prioridades Test #6 (sobre `LarpCity v1.2.4`) |
|---|---|---|---|---|
| **Antigravity** | `repo` | `main` | `apps/larp`, `BENCHMARKS.md`, `RELEASE_TODO.md`, `CREDITS.md`, integración & runtime | Integrar ramas, verificar compilación/tests, desplegar runtime y auditar Test #6 |
| **Claude (Opus 5.5 High)** | `wt-claude` | `feat/vram-6gb-perf` | `crates/larp-gpu`, `crates/larp-shader`, `crates/larp-formats` | 1) Re-portar `claude-v2-16mb-texheap` (`79c9690`) sobre `larp-1.2.4` preservando `LARP_KEPT_MIPS_MB`.<br>2) Cherry-pick quirúrgico desde `dilih-1.2.3-base`: los 2 hashes wave32 (`0xf0c9_1b4d_2578_f5bf`, `0xeb9a_057a_81d1_8c42`), `bcpack/avx2.rs` y auditar si `larp-1.2.4` ya mitiga `LARP_PLACED_PADDING` y `LARP_FILLED_LEVELS`.<br>3) Verificar política de `191ecaed66eea3b1` en Ada RTX 4050 (para no regresar a sombras en bloques). |
| **ChatGPT (Astra 6.2 High)** | `wt-codex` | `feat/kbm-audio-stability` | `crates/larp-hle`, `docs/kestrel/`, `launcher/`, `scripts/build-launcher.ps1`, `scripts/test-launcher.ps1` | 1) Alinear **Kestrel Launcher** (`launcher/`) con todas las variables/opciones de `larp-1.2.4` (preset 6 GB con `texture_detail = 1 level down`, `LARP_KEPT_MIPS_MB=160`, `LARP_AUDIO_LOCK=1`, `LARP_LANGUAGE=es`, `LARP_PROMPTS=keys`, `LARP_KEYBOARD_DRIVING=1`, `close_on_play=on`).<br>2) Auditar `ClipCursor` 1×1 en `crates/larp-hle/src/modules/gameinput/mouse.rs` para asegurar que el cursor nunca escape a la barra de tareas en 1080p sin bordes con DPI 125%, y alinear `docs/kestrel/controls.ini` (`I/J/K/L`, `Enter`, conducción autos/botes). |

## 5. Reglas de Higiene
1. **Respetar ownership de carpetas:** cero colisiones entre `wt-claude` y `wt-codex`.
2. **Prohibido romper tests:** pasar `cargo test -p <crate> --locked` y `.\scripts\test-launcher.ps1` antes de entregar.
3. **Licencia y créditos:** mantener `GPL-3.0-or-later` y todas las atribuciones intactas.
