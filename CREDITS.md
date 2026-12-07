# Créditos y Licencia — Kestrel

**Kestrel** es una compilación derivada de código abierto bajo licencia **[GNU General Public License v3.0 o posterior (GPL-3.0-or-later)](LICENSE)**, enfocada en optimización de recursos (GPUs de 6–8 GB VRAM y 16 GB RAM), estabilidad, calidad gráfica y jugabilidad completa con teclado y ratón para **GAME TITLE**.

Este repositorio **no contiene archivos, código, binarios ni recursos de GAME TITLE**. Requiere una copia propia suministrada por el usuario.

## Proyectos base y atribución

Kestrel se construye sobre el trabajo previo de la comunidad de código abierto:

1. **[VIctory](https://github.com/Marvisak/VIctory)** (Marvisak y colaboradores, `GPL-3.0-or-later`): base fundacional de la capa de compatibilidad, HLE y traducción gráfica D3D12.
2. **`larp` original** (CNF, commit `1c2a608`, `GPL-3.0-or-later`): mejoras de gestión de memoria UMA, `heapfeed`, recursos tiled (`sparse.rs`), `texheap` y compilación de pipelines respaldada en disco.
3. **[larp Community Enhanced Fork](https://github.com/gamingwithhomie/larp)** (hasta `v1.1.11` y sus colaboradores, `GPL-3.0-or-later`): base directa de este repositorio, incluyendo `drawn-pipelines.txt`, optimizaciones `v1.1.9`/`v1.1.8`, cap de swapchain UI 4K en Series S (`#1071`), `LARP_KEPT_MIPS_MB`, soporte DualSense/KBM avanzado, localización y `nv-profile`.
4. **[Darner](https://git.gtahub.st/TrustNo1/Darner)** (`TrustNo1` y colaboradores, `GPL-3.0-or-later`): soporte de cámara directa 1:1 con ratón, mapas/menús con ratón, DualSense HID, audio Opus/XMA2, HDR10 y `nv-profile`.
5. **[XCL](https://github.com/ivall/xcl)** (`ivall` y colaboradores, `GPL-2.0-only`): referencia de comportamiento del runtime.

## Componentes de terceros
- **SDL3**, **Direct3D 12 Agility SDK**, y librerías opcionales de escalado/generación de cuadros (**NVIDIA DLSS**, **NVIDIA Streamline**, **AMD FidelityFX SDK**) descargadas por el usuario desde sus repositorios oficiales.
