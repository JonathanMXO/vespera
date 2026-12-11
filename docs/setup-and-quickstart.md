# Setup, Quick Start & Save Migration Guide

> **Important:** This repository (**Vespera**, `github.com/JonathanMXO/vespera`) contains **only** the open-source compatibility layer (`bin\vespera.exe`, built from larp, `GPL-3.0-or-later`) and its launcher. It contains **no** game files or assets. You need your own copy of the game.

---

## 1. Prerequisites & Folder Layout

To run the game, you need **two things**:
1. **Your unpacked game folder** containing `game_scarlett_master.exe`, the `.rpf` archives (`appdata0.rpf`, `common.rpf`, `levels.rpf`, etc.), and `data\ttdb\graphics\ttdb_graphics.ttpf` (`34,411,776` bytes).
2. **The Vespera package**, `Vespera-windows-x64.zip`, from [**Releases**](https://github.com/JonathanMXO/vespera/releases), extracted **whole** into a folder you can write to.

> [!WARNING]
> **Download `Vespera-windows-x64.zip`, not "Source code (zip)".** The source has no `bin\vespera.exe`, no `bin\shader-replace\` and no runtime libraries. Without `shader-replace\` the runtime stops at once with:
> `Error: no replacement shaders: none of these folders exists: ...\shader-replace`
> Each release lists the SHA-256 of its ZIP and of its two programs. Compare them with `Get-FileHash <file>` in PowerShell before running anything.

The package's layout:
```text
Vespera\
├── vespera-launcher.exe   <-- start here
├── controls.ini           (the keyboard and mouse profile; kept on updates if you edited it)
├── launcher.ini           (created by the launcher: your choices)
├── VERSION, README.md, README.es.md, CREDITS*.md, LICENSE, notices\
├── 1-Select-Game-Folder.bat, 3-Play-*.bat, 4-Play-*.bat, 5-Play-*.bat   (optional batch profiles)
├── cache\                 (shader translations and pipelines; safe to delete)
├── data\                  (your saves and the F10 settings: never delete without a backup)
├── logs\                  (play.log and the launcher's logs)
├── screenshots\           (F12 / Print Screen pictures)
└── bin\
    ├── vespera.exe        (the compatibility layer)
    ├── SDL3.dll           (Switch Pro, 8BitDo and generic pads)
    ├── D3D12\             (Microsoft's D3D12 runtime)
    ├── dlss\              (NVIDIA DLSS and DLSS Frame Generation)
    ├── streamline\        (NVIDIA Streamline, used by MFG Unlocker)
    ├── fsr\               (AMD FSR 3.1 / FSR 4)
    ├── mfg\               (MFG Unlocker, loaded only when you turn it on)
    └── shader-replace\    (the replacement shaders that keep RT shadows and reflections)
```

---

## 2. Step-by-Step First Launch

### Step 1 — Open the launcher
Double-click **`vespera-launcher.exe`**. On its first start a short setup window asks for:
- the language (English or Spanish);
- your game: `game_scarlett_master.exe` or the folder that holds it;
- the console profile and the controls (keyboard and mouse, Xbox or PlayStation pad).

It reads your PC (GPU, VRAM, RAM, threads) and applies the recommended settings once. What you change yourself is kept on later starts.

### Step 2 — NVIDIA shader heap (NVIDIA GPUs only)
By default, NVIDIA's D3D12 driver limits the shader heap to **512 MiB**, which causes **`exit -2005270523` (`0x887A0005` Device Removed)** right after the loading screen.

The setup window shows the heap the driver gives Vespera. When it is under 1024 MiB, **Reserve NVIDIA memory** sets 2048 MiB (Windows asks for administrator rights once). **Advanced → NVIDIA memory** does the same later. You do not need NVIDIA Profile Inspector. By hand, from PowerShell as Administrator:
```powershell
& "C:\path\to\Vespera\bin\vespera.exe" nv-profile --mb 2048
```
(`nv-profile` alone, without administrator rights, shows the current value.)

### Step 3 — Laptop / Dual-GPU Users: Dedicated GPU Selection
The runtime prefers a high-performance hardware D3D12 adapter that supports Enhanced Barriers and skips integrated GPUs that lack it. If your laptop still routes the game to the iGPU (e.g. `exit -1073740791` / `WaterTarget`), set it by hand:
1. Open **Windows Settings > System > Display > Graphics**.
2. Click **Add desktop app** and select `Vespera\bin\vespera.exe`.
3. Set GPU preference to **High Performance** (your dedicated RTX / Radeon GPU).

### Step 4 — Console profile by VRAM

The launcher recommends one for your card. As a guide:

| GPU VRAM | Console | Streaming budget (launcher → Advanced) | `F10` menu |
|---|---|---|---|
| **16–32 GB** (RTX 4080/4090/5070 Ti/5080/5090, RX 7900/9070 XT) | Series X | auto | DLSS/FSR Quality, Frame Gen 2x–4x, Reflex On |
| **12 GB** (RTX 3060 12GB, 4070, 5070, RX 6700 XT / 9060 XT) | Series S *(or Series X with a budget)* | 3000 (with Series X) | DLSS/FSR Quality or Balanced, Frame Gen 2x |
| **8–10 GB** (RTX 3070, 3070 Ti, 3080 10GB, 4060 Ti 8GB) | **Series S** | auto (≈2500 on 8 GB cards) | DLSS Quality or Balanced, Frame Gen 2x, Texture Detail Default/-1 |
| **6 GB** (RTX 2060, 3060 Laptop, 4050 Laptop — *tight!*) | **6 GB profile (1080p)** in the launcher | applied by the profile | DLSS Performance, close browsers/overlays |

> [!NOTE]
> **Always start from the launcher** (or the package's `.bat` profiles). It passes the cache and data folders, `bin\dlss` and `bin\fsr` to the runtime. `bin\vespera.exe` started by itself does not get them; see section 5 for starting it another way.

### Step 5 — Wait for Shader Precompilation at Startup!
On a GPU's first start (or after deleting `cache\`), **all keyboard, mouse, and controller input is held** until the pipeline counter at the top of the window reaches 100%. The launcher shows the start's progress meanwhile. Once `logs\play.log` prints:
```text
pipelines: every queued one is made, the title gets its input
```
your controller, keyboard, and mouse work at once.

Right after the counter reaches 100%, the title lands on its idle screen, which can look like a plain grey screen that waits for a **Start** press — that is expected, not a hang. Press **Enter** (keyboard) or **Start**/**A** (controller) to continue to the title menu.

---

## 3. Updating GPU Drivers, Moving the Cache, or Updating Vespera

- **Driver updates:** Native Windows pipeline caches are scoped by adapter, driver version, and PIX mode (`cache\pipelines\blobs-windows-v1-<adapter>-<driver>-plain`), so a driver update makes a fresh folder without colliding with old blobs. You can delete older driver folders to reclaim disk space.
- **Moving the cache or the data:** in the launcher, **Advanced** → the cache and data folders.
- **Updating Vespera:** the launcher checks the project's releases, and **Update to …** installs a new version only when you accept it and its signature is the project's. `launcher.ini`, `cache\`, `data\`, `logs\` and `screenshots\` are never touched.
- **Deleting `cache\` never touches your saves** — saves live in `data\`.

---

## 4. Migrating Game Saves (Darner / VIctory / FoxHound / Larp ↔ Vespera)

Saves are **100% compatible** across Darner, VIctory, FoxHound, Larp and Vespera because they all use the same Xbox save container format — **as long as you copy BOTH `saves` and `storage` into the exact folder level**:

1. **Close the game completely.**
2. Open your source save directory:
   - **Darner:** `%LOCALAPPDATA%\darner\data\7952987A\`
   - **VIctory / FoxHound:** `%LOCALAPPDATA%\victory\data\7952987A\`
3. Copy **both** the **`saves`** folder and the **`storage`** folder.
4. Paste both folders into the active data directory's `7952987A` folder:
   - **The Vespera launcher's default:** `Vespera\data\7952987A\saves\` and `Vespera\data\7952987A\storage\`.
   - **Another data folder** (launcher → Advanced, or `LARP_DATA_DIR`): `<data_dir>\7952987A\saves\` and `<data_dir>\7952987A\storage\`.



> [!IMPORTANT]
> If you only copy `saves` without `storage`, or accidentally create an extra nested folder (`Vespera\data\7952987A\7952987A\saves`), the game will treat the profile as empty, start from scratch, and overwrite it! Always keep a backup copy first.

---

## 5. The Vespera Launcher

Vespera ships its own launcher, `vespera-launcher.exe`, at the root of the package. No external launcher, Git, Rust or build tools are needed to play: the package already holds `bin\vespera.exe` and everything it reads.

What the launcher does for you:

1. **First start:** a short setup window picks the language, your copy of the game (`game_scarlett_master.exe` or the folder that holds it), the console profile and the controls. It reads your PC (GPU, VRAM, RAM, threads) and applies the recommended settings once; the settings you change yourself are kept on later starts.
2. **Play:** it starts `bin\vespera.exe run "<game>" --execute` with the console profile and stream budget you chose. It passes the cache and data folders (`LARP_CACHE_DIR`, `LARP_DATA_DIR`) and the `bin\dlss` and `bin\fsr` folders when they are there. `bin\shader-replace` beside `vespera.exe` is found on its own. The first start of a GPU prepares its shaders and can take several minutes. The game's intro plays only then, unless you choose otherwise.
3. **Profiles:** **6 GB profile (1080p)** applies the settings tested on 6 GB cards. **Advanced...** holds the rest: the folders, Streamline, a custom `controls.ini`, pipeline preloading and extra `LARP_*` variables.
4. **Reports:** **Prepare logs to report** makes a ZIP of the logs (`zip-logs`, without your Windows user name), shows it in its folder and copies your PC's details. Attach it on Telegram or Fluxer.
5. **Updates:** **Check for update** reads the project's GitHub releases. A new version installs only if you accept it and its digital signature is the project's.

Starting `bin\vespera.exe` yourself (a script, another launcher) works too. Then set `LARP_SHADER_REPLACE`, `LARP_DLSS_PATH` and `LARP_FSR_PATH` to the package's folders if you run it from elsewhere, and add ` -- -skipToIIS` to skip the intro (everything after `--` goes to the game).

---

## 6. MFG Unlocker and Streamline DLSS Frame Generation

Use this when you want DLSS Frame Generation / Multi-Frame Generation through [MFG Unlocker](https://github.com/dashdogy/MFG-Unlocker) (typically on RTX 30-series cards), or the built-in unlocker on RTX 40/50. An external unlocker hooks NVIDIA Streamline, not larp's default NGX path. The Streamline backend was merged in #133; from v1.1.7 it is picked automatically for the unlocker when the files are there (#492, #438, #473).

The package carries MFG Unlocker (`bin\mfg\MFGUnlocker.dll`) and Streamline (`bin\streamline\`). Turn it on in the launcher (**Advanced → MFG Unlocker**, offered on an RTX 20 or 30) or with **Start → MFG Unlocker** in the `F10` menu. Both set `LARP_MFG_UNLOCKER=1` for the next start.

You do not also have to set `LARP_FG_BACKEND=streamline`. If that variable is unset, and the Streamline DLLs plus an external unlocker DLL are found, larp picks the Streamline backend itself and logs `frame generation: Streamline backend picked for MFG Unlocker`. If a file is missing, the log names it and the folders searched, and the backend stays as it is (the default NGX path, which the unlocker does not hook). When Streamline is missing, the external unlocker DLL is also not loaded, so NGX does not fail with `0xBAD00001`. Setting `LARP_FG_BACKEND` yourself, including to `ngx`, always wins over that pick.

On RTX 40 Ada and RTX 50 Blackwell, `LARP_MFG_UNLOCKER=1` enables larp's built-in unlocker (`2x`–`6x`) when no external DLL is present; no `winmm.dll` is required then.

1. **Unlocker DLL (external).** With `LARP_MFG_UNLOCKER=1`, larp loads the first of these that exists, before the D3D12 device or Streamline starts. In each folder it looks for `winmm.dll`, then `MFGUnlocker.dll`:
   - `<exe dir>\mfg\` (the package's `bin\mfg\`)
   - `<exe dir>\..\mfg\`
   - `%LOCALAPPDATA%\larp\mfg\`
   - `%LOCALAPPDATA%\larp\mfg-unlocker\`
   - `%LOCALAPPDATA%\darner\mfg\`
   - `%LOCALAPPDATA%\darner\mfg-unlocker\`
   - then `<exe dir>\winmm.dll` (beside `vespera.exe`)

   Or set `LARP_MFG_UNLOCKER_DLL` to the full path of that DLL (this alone is enough; `LARP_MFG_UNLOCKER=1` is then not required). A `winmm.dll` beside `vespera.exe` is also the delay-loaded proxy; if that file is already loaded, it is reused as the unlocker.

2. **Streamline DLLs (NVIDIA-signed).** Put all of these in one folder:
   `sl.interposer.dll`, `sl.common.dll`, `sl.dlss_g.dll`, `sl.reflex.dll`, `sl.pcl.dll`, and `nvngx_dlssg.dll`.

   The folder is `LARP_STREAMLINE_DIR` if that is set; otherwise the first of `<exe dir>\streamline`, `<exe dir>\dlss`, and `LARP_DLSS_PATH` that holds `sl.interposer.dll`. larp checks the Authenticode signature of `sl.interposer.dll` before loading it (`LARP_STREAMLINE_VERIFY=0` skips the check). Anything missing: a warning, and larp's plain present stays (the unlocker then typically stays on "Waiting for an active DLSS-G wrapper").

   The DLSS Super Resolution model (`nvngx_dlss.dll`) can stay in the usual `bin\dlss` folder even if Streamline is in `bin\streamline`: Streamline is also given that model folder as a plugin search path (#1080, #1250).

3. **In game.** In the `F10` menu, set the frame generator to DLSS and turn frame generation on. Then choose the multiplier in the **MFG Unlocker menu** (Backspace by default), not only in `F10`.

On some setups an external unlocker stays at 2x even when a higher multiplier is asked for — for example an RTX 30-series card when the title is not on NVIDIA's list. That cap comes from the unlocker / DLSS-G, not from a larp switch. On RTX 20/30, an external unlocker's NGX detours can also make larp's DLSS Super Resolution fail with `0xBAD00004` while Streamline frame generation still works (#818, #1080); a warning is logged.

`LARP_FG_BACKEND` also accepts `sl` as a synonym of `streamline`.
