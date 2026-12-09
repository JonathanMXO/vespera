# Créditos y Licencia — Vespera

**Vespera** es una compilación derivada de código abierto bajo licencia **[GNU General Public License v3.0 o posterior (GPL-3.0-or-later)](LICENSE)**, enfocada en optimización de recursos (GPUs de 6–8 GB VRAM y 16 GB RAM), estabilidad, máxima calidad gráfica estable y jugabilidad completa con teclado y ratón para **GAME TITLE**.

Este repositorio **no contiene archivos, código, binarios ni recursos de GAME TITLE**. Requiere una copia propia suministrada por el usuario.

## Proyectos base y atribución

Vespera se construye sobre el trabajo previo de la comunidad de código abierto:

1. **[VIctory](https://github.com/Marvisak/VIctory)** (Marvisak y colaboradores, `GPL-3.0-or-later`): base fundacional de la capa de compatibilidad, HLE y traducción gráfica D3D12.
2. **`larp` original** (CNF, `1c2a608`, `GPL-3.0-or-later`): gestión de memoria UMA, `heapfeed`, recursos tiled (`sparse.rs`), `texheap` y compilación de pipelines respaldada en disco.
3. **[LarpCity (`larpcity/larp`, hasta `v1.2.4`)](https://github.com/larpcity/larp)** y sus colaboradores (`GPL-3.0-or-later`): base directa actual de Vespera, incluyendo 42 traducciones wave32 exactas, 86 shaders de reemplazo `.hlsl`, `LARP_KEPT_MIPS_MB`, `drawn-pipelines.txt`, cap de swapchain 1080p (`#1071` / `output_mode`), `ClipCursor` 1×1 centrado, conducción KBM para autos/botes/motos/aviones, audio XMA/Opus, panel `F9` multilingüe con contador minimalista y menú `F10` con pestañas y editor de controles.
4. **`larp-dilih` (`1.2.3`, commit `7c3d00a2f`)** y **DropItLikeItsHot (DILIH)** (`GPL-3.0-or-later`): base del launcher nativo ligero en C# (`launcher/`), BCPack AVX2, parches comunitarios wave32 adicionales (`0xf0c9`, `0xeb9a`), `LARP_FILLED_LEVELS` y `LARP_PLACED_PADDING`. Ver [CREDITS_LARP_DILIH.md](CREDITS_LARP_DILIH.md) para atribución individual completa.
5. **[Darner](https://github.com/tyr0nsur/Darner)** (`TrustNo1` y colaboradores, `GPL-3.0-or-later`): soporte de cámara directa 1:1 con ratón, mapas/menús con ratón, DualSense HID, audio Opus/XMA2, HDR10 y `nv-profile`.
6. **[OceanDrive](https://oceanport.site/)** / **VIctory-xmem** (`GPL-3.0-or-later`) y **GIMZZY** (`v3.0.0`, `GPL-3.0-or-later`): referencias técnicas de gestión de presión de VRAM y compactación de bloques.
7. **[XCL](https://github.com/ivall/xcl)** (`ivall` y colaboradores, `GPL-2.0-only`): referencia de comportamiento del runtime.

## Arte del launcher

El fondo costero Vice Noir de `launcher/backdrop.jpg` es una ilustración original del launcher de Vespera. Se integra como recurso al compilar `vespera-launcher.exe`. No contiene archivos, capturas ni arte propietario de GAME TITLE.

El logotipo de Vespera (`assets/vespera.ico` y `assets/vespera-logo.png`, una «V» con estrella sobre un anillo neón) es una ilustración original creada para este proyecto. Es el icono de `vespera-launcher.exe` y de la ventana del juego, y tampoco contiene arte de GAME TITLE.

## Componentes integrados

Los avisos de D3D12 Memory Allocator (AMD, MIT) y NVIDIA Image Scaling (NVIDIA, MIT) acompañan al paquete en `notices/`. También se reconoce AMD FidelityFX CAS (MIT). Los avisos de copyright y licencias de cada componente se conservan con sus fuentes.

## Bibliotecas de ejecución

Estas bibliotecas se descargan por separado desde la distribución oficial del proveedor y se usan bajo sus respectivas licencias. El ZIP portable no incluye sus DLL.

| Componente | Uso y ubicación en el paquete |
|---|---|
| SDL3 | Mandos compatibles mediante SDL. Coloca `SDL3.dll` junto a `bin/vespera.exe` o indica su carpeta con `LARP_SDL_PATH`. [SDL](https://github.com/libsdl-org/SDL/releases) |
| Microsoft Direct3D 12 Agility SDK | Runtime D3D12 opcional en `bin/D3D12/`. Si está ausente se usa el runtime de Windows. [Microsoft DirectX](https://devblogs.microsoft.com/directx/directx12agility/) |
| NVIDIA DLSS y Streamline | Escalado, reconstrucción o generación de cuadros según el hardware y el modo elegido. Las carpetas del paquete son `bin/dlss/` y `bin/streamline/`. [DLSS](https://github.com/NVIDIA/DLSS) · [Streamline](https://github.com/NVIDIA/Streamline) |
| AMD FidelityFX SDK / FSR | Escalado y generación de cuadros mediante el backend FSR en `bin/fsr/`. [AMD GPUOpen](https://gpuopen.com/fidelityfx-sdk/) |
