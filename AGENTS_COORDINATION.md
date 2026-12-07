# Coordinación Multi-Agente — Proyecto Kestrel (GAME TITLE)

> **REGLA OBLIGATORIA DE NOMENCLATURA:** Nunca nombrar el juego por su título comercial en código nuevo, docs, commits, comentarios ni reportes. Referirse siempre a él como **`GAME TITLE`**.

## 1. Objetivo y Base Actual
Construir, optimizar y estabilizar **Kestrel** (`GPL-3.0-or-later`), nuestra compilación derivada orientada a **GPUs de 6–8 GB VRAM y 16 GB RAM**, máxima calidad gráfica estable (manteniendo Ray Tracing Series S) y jugabilidad 100% completa con teclado y ratón para **GAME TITLE**.

- **Base actual (`main`):** Rebaseado a **`larp-dilih 1.2.3`** (commit `7c3d00a2f`, `GPL-3.0-or-later`), que ya aporta:
  - Traducciones wave32 exactas (arregla bloques 8×4 / 16×16 en sombras/iluminación y cabello brilloso/decolorado).
  - `LARP_FILLED_LEVELS`, `LARP_CULL_FIRST`, `LARP_PLACED_PADDING` (sin fuga de RAM a los 30–40 min), guardia anti-NaN/Inf antes de DLSS.
  - BCPack AVX2, `LARP_COPY_SLABS` + `LARP_ONE_MAKER`, `LARP_BUFFER_AHEAD`, `LARP_RECORD_SIDE` + `LARP_PRIORITY_BOOST=keep` + `LARP_DENORMALS=flush`, `LARP_WC_KEEP`, `LARP_MEMORY_SAVER`.
  - Fixes de audio XMA/Opus, swapchain real 1080p (`output_mode`), Skodar FG, NGX DLSS-G, Ray Reconstruction y base del launcher nativo ligero (`launcher/`).
- **Respaldo de nuestra iteración anterior (`v1.1.11`):** Rama `archive/kestrel-v1.1.11` (contiene commit de Claude `9d9e3dc` y commit de Codex `b5d67b5` para referencia exacta con `git show`).

## 2. Hardware de Prueba Actual (Perfil Objetivo Local)
- **CPU:** AMD Ryzen 5 7535HS (6 núcleos / 12 hilos, Zen 3+, AVX2) + iGPU Radeon integrada.
- **GPU dedicada:** NVIDIA GeForce RTX 4050 Laptop GPU — **6,141 MiB (~6 GB VRAM; presupuesto útil D3D12 ~5,152 MB)**, Driver `616.92`, DXR 1.1, Mesh Shaders, DLSS + DLSS-G + Reflex.
- **RAM:** 16 GB (15.24 GB utilizables) · Commit Limit ~28.7 GB.
- **Pantalla:** 1920×1080 nativos.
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

| Agente | Entorno / Worktree | Rama asignada | Módulos (Ownership) | Prioridades Fase 2 (sobre base `larp-dilih 1.2.3`) |
|---|---|---|---|---|
| **Antigravity** | Coordinación / Integración (`repo`) | `main` | `apps/larp`, `scripts`, `BENCHMARKS.md`, `RELEASE_TODO.md`, `CREDITS.md`, runtime & pruebas A/B | Integrar ramas, verificar tests/builds, ejecutar benchmarks A/B y empaquetar release portable |
| **Claude (Opus 5.5 High)** | VS Code (`wt-claude`) | `feat/vram-6gb-perf` | `crates/larp-gpu` (`texheap.rs`, `d3d12ma/shim.cpp`, `cardmem.rs`, `mips.rs`, `descriptor/host.rs`) | 1) Re-portar y mejorar `9d9e3dc` sobre `1.2.3`: bloques de **16 MiB** por defecto en GPUs ≤ 6.5 GiB (respetando `SPARES_TIGHT = 1–2` bloques pequeños de 16 MiB para evitar `DEVICE_REMOVED` por lectura tardía), reducir `RESERVE_LEAST` en ≤ 6.5 GiB (de 256 MiB a ~96–128 MiB), y dar prioridad a vaciar heaps fragmentados.<br>2) Auditar `descriptor/host.rs` (`end=606782`, `SINGLES+STAGED`). |
| **ChatGPT (Astra 6.2 High)** | Codex desktop (`wt-codex`) | `feat/kbm-audio-stability` | `crates/larp-hle` (`vehicle.rs`, `modules/gameinput/mouse.rs`, `binds.rs`), `docs/kestrel/controls.ini`, **`launcher/`** y `scripts/build-launcher.ps1` | 1) Re-portar conducción KBM completa para autos y botes desde `b5d67b5` (`LARP_KEYBOARD_DRIVING`, `player_seat`, `W/S` gas/freno, `I/J/K/L` stick derecho, `Enter` confirmar) preservando `mouselook` 1:1 y `vehicle_auto_center` de `1.2.3`.<br>2) Adaptar `launcher/` como **Kestrel Launcher** (`kestrel-launcher.exe`, 100% portable, opción **Cerrar al iniciar / Fire & Exit**, perfiles 6 GB VRAM/Kestrel, cero rutas `D:\`). |

## 5. Reglas de Higiene y Protocolo A/B
1. **Respetar ownership de carpetas:** Claude toca solo `crates/larp-gpu`; Codex toca solo `crates/larp-hle`, `docs/kestrel/`, `launcher/` y `scripts/build-launcher.ps1`.
2. **Prohibido romper tests:** Pasar `cargo test -p <crate> --locked` (y compilar `launcher` con `scripts\build-launcher.ps1`) antes de terminar.
3. **Medición obligatoria:** Registrar cada avance medido en `BENCHMARKS.md`.
4. **Licencia y créditos:** Mantener `GPL-3.0-or-later` y todas las atribuciones intactas.
