# Créditos y Licencia — Kestrel

**Kestrel** es una compilación derivada de código abierto bajo licencia **[GNU General Public License v3.0 o posterior (GPL-3.0-or-later)](LICENSE)**, enfocada en optimización de recursos (GPUs de 6–8 GB VRAM y 16 GB RAM), estabilidad, máxima calidad gráfica estable y jugabilidad completa con teclado y ratón para **GAME TITLE**.

Este repositorio **no contiene archivos, código, binarios ni recursos de GAME TITLE**. Requiere una copia propia suministrada por el usuario.

## Proyectos base y atribución

Kestrel se construye sobre el trabajo previo de la comunidad de código abierto:

1. **[VIctory](https://github.com/Marvisak/VIctory)** (Marvisak y colaboradores, `GPL-3.0-or-later`): base fundacional de la capa de compatibilidad, HLE y traducción gráfica D3D12.
2. **`larp` original (`larpcity/larp`)** (CNF y colaboradores, `GPL-3.0-or-later`): gestión de memoria UMA, `heapfeed`, recursos tiled (`sparse.rs`), `texheap`, compilación de pipelines respaldada en disco y traducciones wave32 exactas.
3. **`larp-dilih` (`1.2.3`, commit `7c3d00a2f`)** y **DropItLikeItsHot (DILIH)** (`GPL-3.0-or-later`): base directa actual de Kestrel, incluyendo traducciones wave32 exactas de sombras/iluminación, `LARP_FILLED_LEVELS`, `LARP_CULL_FIRST`, `LARP_PLACED_PADDING`, BCPack AVX2, fixes de audio XMA/Opus, Skodar Streamline FG, Ray Reconstruction NGX, base del launcher nativo ligero en C# (`launcher/`) e integración de mejoras de rendimiento de `GIMZZY` (`v3.0.0`) y `cnf-extras`.
4. **[larp Community Enhanced Fork](https://github.com/gamingwithhomie/larp)** (`v1.1.11`–`v1.2.x` y colaboradores, `GPL-3.0-or-later`): cap de swapchain UI 4K (`#1071` / `output_mode`), `drawn-pipelines.txt`, conducción con teclado en vehículos, prompts PC y localización.
5. **[Darner](https://git.gtahub.st/TrustNo1/Darner)** (`TrustNo1` y colaboradores, `GPL-3.0-or-later`): soporte de cámara directa 1:1 con ratón, mapas/menús con ratón, DualSense HID, audio Opus/XMA2, HDR10 y `nv-profile`.
6. **[XCL](https://github.com/ivall/xcl)** (`ivall` y colaboradores, `GPL-2.0-only`): referencia de comportamiento del runtime.

Para la lista detallada de cada commit, autor individual y parche comunitario integrado en la base `larp-dilih 1.2.3`, consultar **[CREDITS_LARP_DILIH.md](CREDITS_LARP_DILIH.md)**.

## Componentes de terceros
- **D3D12 Memory Allocator (AMD, MIT)**, **NVIDIA Image Scaling (MIT)**, **AMD FidelityFX CAS (MIT)**, **SDL3**, **Direct3D 12 Agility SDK**, y librerías opcionales de escalado/generación de cuadros (**NVIDIA DLSS**, **NVIDIA Streamline**, **AMD FidelityFX SDK**) obtenidas desde sus distribuciones oficiales.
