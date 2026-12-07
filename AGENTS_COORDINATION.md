# Coordinación Multi-Agente — Proyecto Optimización GAME TITLE

> **REGLA OBLIGATORIA DE NOMENCLATURA:** Nunca nombrar el juego por su título comercial en código nuevo, docs, commits, comentarios ni reportes. Referirse siempre a él como **`GAME TITLE`**.

## 1. Objetivo del Proyecto
Construir, optimizar y estabilizar nuestra propia compilación derivada (respetando **GPL-3.0-or-later** y acreditando claramente todos los repos base: `VIctory`, `larp` original, `larp` Community Enhanced Fork `v1.1.11`, `Darner` y `XCL`) para lograr la **máxima calidad gráfica estable y jugabilidad completa (incluyendo teclado + ratón)** en el hardware de prueba y en futuras PCs de destino.

## 2. Hardware de Prueba Actual (Perfil Objetivo Local)
- **CPU:** AMD Ryzen 5 7535HS (6 núcleos / 12 hilos, Zen 3+, AVX2) + iGPU Radeon integrada (portátil híbrido).
- **GPU dedicada:** NVIDIA GeForce RTX 4050 Laptop GPU — **6,141 MiB (~6 GB VRAM; presupuesto útil D3D12 ~5,152 MB)**, Driver `616.92`, PCIe Gen 4, DXR 1.1, Mesh Shaders, DLSS + Streamline FG + Reflex.
- **RAM:** 16 GB (15.24 GB utilizables) · Commit Limit configurado en ~28.7 GB.
- **Pantalla:** 1920×1080 nativos.
- **SSD (nota local):** `C:\` ~28.6 GB libres · `D:\` ~64.1 GB libres. En **esta PC**, toolchain, `CARGO_TARGET_DIR` y cachés se ubican en la raíz `GAME_TITLE_DEV` (`D:\GAME_TITLE_DEV`) para proteger `C:\`. *(Ver `RELEASE_TODO.md`: nunca hardcodear `D:\` en el código de la aplicación ni en releases.)*

## 3. Entorno de Compilación Local
Antes de ejecutar `cargo` en cualquier terminal (Antigravity, VS Code/Claude o Codex/ChatGPT), activar el entorno local:
```powershell
. ..\env-dev.ps1
cargo test --workspace
cargo build --release -p larp
```
- **No** descargar toolchains ni crear `target/` en `C:\`.
- **No** modificar archivos de datos de GAME TITLE.

## 4. División de Roles y Ramas (Git Worktrees / Branches)
Para evitar colisiones entre agentes, cada agente trabaja exclusivamente en su rama asignada y hace commits pequeños y atómicos:

| Agente | Entorno | Rama asignada | Módulos principales (Ownership) | Prioridades inmediatas |
|---|---|---|---|---|
| **Antigravity** | Coordinación / Integración / Testing | `main` (integración) | `apps/larp`, `scripts`, `BENCHMARKS.md`, `RELEASE_TODO.md`, builds y pruebas A/B | Integrar cambios, verificar compilación/tests, ejecutar pruebas A/B reales, gestionar renombre y créditos |
| **Claude (Opus 5.5 High)** | VS Code terminal | `feat/vram-6gb-perf` | `crates/larp-gpu` (`texheap`, `pager`, `mips`, `host`, `pipeline`, `output_mode`) | 1) Reducir `heaps' free space` (~810–950 MB en 6 GB VRAM) y mantener VRAM < `4.7 GB` sin bajar geometría.<br>2) Reducir `10.8–14.9 ms preparing` en CPU (5k–6.8k draws/frame).<br>3) Validar impacto real de `#1071` y `LARP_KEPT_MIPS_MB`. |
| **ChatGPT (Astra 6.2 High)** | Codex desktop | `feat/kbm-audio-stability` | `crates/larp-hle` (`mouse.rs`, `mousehook.rs`, `mapmouse.rs`, `gameinput`, audio/XMA/APU) | 1) Arreglar jugabilidad teclado + ratón en escenas scripteadas que leen Right Stick directo (ej. escena del cajero *"Usa R para apuntar"*).<br>2) Revisar perfiles `controls.ini` y prompts PC.<br>3) Diagnosticar y mitigar desfases de audio bajo carga alta/streaming inicial. |

## 5. Reglas de Higiene y Protocolo A/B
1. **Un problema por rama/commit.** Nunca mezclar cambios de VRAM con cambios de controles en un mismo commit.
2. **Prohibido romper `cargo test --workspace`.** Toda rama debe compilar sin warnings nuevos graves y pasar los tests de su crate antes de entregar a integración.
3. **Medición obligatoria:** Todo cambio de rendimiento o VRAM debe validarse comparando antes vs después en `BENCHMARKS.md` (FPS mediano, 1% low, `preparing ms`, VRAM total, `heaps' free space`, y estado visual).
4. **Licencia y créditos:** Todo archivo nuevo o modificado mantiene compatibilidad con `GPL-3.0-or-later` y respeta las notas de procedencia (`THIRD_PARTY` / créditos de `VIctory`, `larp`, `Darner`, `XCL`).
