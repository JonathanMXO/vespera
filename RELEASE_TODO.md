# Pendientes para Release / Lanzamiento Público

## Portabilidad y Rutas (CRÍTICO)
- [x] Los scripts de lanzamiento y empaquetado resuelven las rutas a partir de su propia ubicación o de parámetros de entrada.
- [ ] En el release / scripts de lanzamiento y compilación:
  - Detectar automáticamente rutas relativas al ejecutable (`$PSScriptRoot`) o permitir elegir la carpeta de caché/datos al usuario (`configure.cmd` / variables de entorno).
  - Documentar requisitos de disco y ofrecer opción voluntaria para mover la caché a otra unidad si el usuario lo desea.

## Renombrado e Identidad Propia
- [ ] Aplicar el nombre definitivo elegido para nuestra compilación en:
  - Nombre de paquete/binario, título de ventana y menú `F10`.
  - Documentación (`README.md`, `CREDITS.md` / `LICENSE`).
  - Mantener compatibilidad opcional o migración limpia de `settings.ini`, `controls.ini`, `saves\` y `storage\`.
- [x] **Créditos y licencia (`GPL-3.0-or-later`):**
  - Mantener `LICENSE` (GPL-3.0-or-later) íntegro.
  - Acreditar explícitamente en `README.md` y `CREDITS.md` a:
    - **VIctory** (Marvisak y colaboradores) — base original del runtime.
    - **LarpCity (`larpcity/larp`, hasta `v1.2.4`)** y **`larp` original (`CNF`)** — base actual del runtime, 42 traducciones wave32, `output_mode`, `drawn-pipelines.txt`, `LARP_KEPT_MIPS_MB`, conducción KBM, `ClipCursor` 1×1 y UI multilingüe `F9`/`F10`.
    - **`larp-dilih 1.2.3`** / **DropItLikeItsHot (DILIH)** / **GIMZZY v3.0.0** / **OceanDrive** — base del launcher nativo C#, BCPack AVX2, hashes wave32 extra y referencias de VRAM.
    - **Darner** (`TrustNo1` y colaboradores) — soporte KBM, DualSense, HDR10, audio y `nv-profile`.
    - **XCL** (`ivall` y colaboradores) — referencia de comportamiento.
    - Todas las librerías de terceros (SDL3, Agility SDK, DLSS/Streamline/FSR descargadas por el usuario desde repositorios oficiales).

## Calidad y UX antes de Release
- [ ] Validar en perfil 6 GB VRAM / 16 GB RAM sin desbordar VRAM (`< 4.7 GB` sostenidos).
- [ ] Validar jugabilidad 100% completable con teclado y ratón (incluyendo escena del cajero, botes/carros y minijuegos de stick).
- [ ] Pulir prompts PC en pantallas de menú/IIS (que el botón `A` muestre `Enter` en lugar de `Shift`).
- [ ] Validar sincronización de audio estable sin desfases.
- [ ] **Launcher nativo ligero "Fire & Exit" (solo fase de release):** evaluar un pequeño lanzador nativo (sin Electron/WebView2, render por software) para elegir carpeta de GAME TITLE, unidad de caché portable, perfil Series S/X, chequeo automático de GPU dedicada + `nv-profile`, y **cerrarse al lanzar `kestrel.exe`** (0 MB RAM / 0 MB VRAM durante juego).
- [ ] Generar build `--release` limpia, checksums SHA-256 y paquete portable sin datos ni archivos de GAME TITLE.

## Empaquetado de Windows x64

Desde el árbol fuente, con Windows PowerShell 5.1:

```powershell
.\scripts\package-release.ps1 -DryRun
.\scripts\build-launcher.ps1
.\scripts\package-release.ps1
```

El empaquetador toma el ejecutable compilado de Cargo en `target/release/` (o en el directorio de `CARGO_TARGET_DIR`) y el launcher en `target/launcher/`. Con `-RuntimePath` y `-LauncherPath` puedes seleccionar los binarios de la revisión de release. El runtime se publica como `bin/kestrel.exe`. El modo `-DryRun` verifica el manifiesto incluso si todavía faltan los binarios y no genera archivos. La ejecución ordinaria escribe el ZIP y su `SHA256SUMS.txt` en `target/release-pkg/`.

- [ ] Antes de publicar, asociar los binarios con la revisión exacta y ofrecer su código fuente correspondiente, incluidas las instrucciones de compilación. Conservar los avisos de terceros.
- [ ] Probar el ZIP extraído en una instalación limpia de Windows, con la copia de GAME TITLE aportada por el usuario.
