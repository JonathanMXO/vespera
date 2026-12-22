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

Las vistas de la bahía (`launcher/art/`: amanecer, atardecer y noche, con las luces encendidas y apagadas, y las palmeras) se crearon para Vespera con ayuda de un generador de imágenes. Las usan el launcher y la pantalla de carga. No contienen archivos, capturas ni arte de GAME TITLE.

## Componentes integrados

Los avisos de D3D12 Memory Allocator (AMD, MIT) y NVIDIA Image Scaling (NVIDIA, MIT) acompañan al paquete en `notices/`, igual que la licencia de la letra **[Sora](https://github.com/sora-xor/sora-font)** (SIL Open Font License 1.1). El launcher, los paneles y la pantalla de carga usan un solo peso de Sora, renombrado «Vespera Sora» en `assets/fonts/` y `launcher/fonts/`. También se reconoce AMD FidelityFX CAS (MIT). Los avisos de copyright y licencias de cada componente se conservan con sus fuentes.

## Bibliotecas de ejecución

El ZIP portable incluye estas bibliotecas tal como las publica cada proveedor, sin modificar, para que no haga falta descargar nada más. Cada archivo se comprueba al empaquetar contra el SHA-256 del archivo oficial (`scripts/package-release.ps1`). Sus licencias van en `notices/`. No están en el repositorio.

| Componente | Uso y ubicación en el paquete | Licencia |
|---|---|---|
| SDL3 3.4.22 | Mandos DualShock 4 y DualSense mediante SDL: `bin/SDL3.dll`. [SDL](https://github.com/libsdl-org/SDL/releases) | `notices/SDL3-LICENSE.txt` (zlib) |
| Microsoft Direct3D 12 Agility SDK 1.620.2 | Runtime D3D12 que pide `vespera.exe`: `bin/D3D12/D3D12Core.dll`. [Microsoft DirectX](https://devblogs.microsoft.com/directx/directx12agility/) | `notices/Microsoft-D3D12-Agility-SDK-LICENSE.txt` |
| NVIDIA DLSS 310.9.16 | Escalado DLSS y modelo de generación de cuadros: `bin/dlss/`. [DLSS](https://github.com/NVIDIA/DLSS) | `notices/NVIDIA-DLSS-LICENSE.txt` |
| NVIDIA Streamline 2.14.16 y Reflex | Generación de cuadros DLSS en RTX 40 y 50: `bin/streamline/`. [Streamline](https://github.com/NVIDIA-RTX/Streamline) | `notices/NVIDIA-Streamline-LICENSE.txt`, `notices/NVIDIA-Reflex-LICENSE.txt` |
| AMD FidelityFX SDK 2.4.0 / FSR | Escalado y generación de cuadros FSR en cualquier tarjeta: `bin/fsr/`. [AMD GPUOpen](https://gpuopen.com/fidelityfx-sdk/) | `notices/AMD-FidelityFX-LICENSE.md` |
| MFG Unlocker 1.7.3 (dashdogy) | Generación de cuadros DLSS en RTX 20 y 30 (experimental, se activa en el launcher): `bin/mfg/MFGUnlocker.dll`. [MFG Unlocker](https://github.com/dashdogy/MFG-Unlocker) | `notices/MFG-Unlocker-LICENSE.txt` (MIT; los datos de XeSS que incluye siguen la licencia de Intel) |
| Microsoft Visual C++ 14.50 (runtime) | `bin/msvcp140.dll`, `bin/vcruntime140.dll` y `bin/vcruntime140_1.dll`, que `vespera.exe` necesita para iniciar: no hace falta instalar el redistribuible. | Código redistribuible de Visual Studio |
