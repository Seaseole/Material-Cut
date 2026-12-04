# Material Cut — Glass & Sheet Cutting Optimizer

A cross-platform **Rust desktop application** that optimizes rectangular sheet cutting layouts using a guillotine-constrained 2D shelf-packing algorithm. Minimizes waste and maximizes reusable offcuts — ideal for glass, mirrors, acrylic, plywood, and sheet goods.

Inspired by the CutWize web calculator's *sheet* mode.

---

## Features

- **Stock sheet setup** — width, height, kerf, minimum reusable offcut size
- **Parts list** — unlimited parts with label, width, height, quantity
- **Unit toggle** — Metric (mm) ↔ Imperial (in), preserving physical sizes
- **Guillotine shelf packing** — fast, safe score-and-snap layouts
- **Empty-space classification** — offcuts (reusable) vs. waste, by threshold
- **Live layout canvas** — colored part boxes with inside W×H measurements, outside stock-sheet dimensions, dashed waste strips and offcut regions with measurements
- **Waste breakdown** — absolute waste area (m²/ft²) plus a per-sheet list of every waste and offcut rectangle's dimensions
- **Results summary** — sheets needed, waste %, waste area, reusable offcut area, used area
- **Project save/load** — `.ron` project files
- **Exports** — CSV cut list, SVG layout, HTML report

---

## Tech Stack

| Layer | Crate |
|-------|-------|
| GUI | `eframe` / `egui` |
| Serialization | `serde` + `ron` |
| IDs / time | `uuid`, `chrono` |
| Export | `csv` |
| Dialogs | `rfd` |
| Logging | `tracing` |

---

## Prerequisites

- **Rust** (stable, 1.75+) via [rustup](https://rustup.rs)
- **Windows**: MinGW-w64 (for the GNU toolchain) **or** MSVC Build Tools
- **macOS / Linux**: standard build tools (`cc`)

---

## Build & Run

```bash
# Debug run
cargo run

# Release build
cargo build --release
# Binary at: target/release/material-cut(.exe)
```

### Before committing

```bash
cargo xtask ci
```

This is the single definition of green — formatting, `clippy` with warnings denied, and
the test suite. CI runs the same command, so a local pass means a remote pass. Nothing
else counts as "it builds".

### Windows (GNU toolchain + MinGW)

If `link.exe` / `dlltool.exe` is missing, install MinGW-w64 (e.g. via `winget install BrechtSanders.WinLibs.POSIX.UCRT`) and ensure its `bin` folder is on `PATH`, then use the GNU toolchain:

```bash
rustup default stable-x86_64-pc-windows-gnu
cargo build --release
```

---

## Usage

1. Enter **stock sheet** width & height.
2. Add **required cuts** (label, width, height, qty).
3. The layout recalculates automatically (toggle in *Project → Auto-calculate*).
4. Review **sheets needed**, **waste %**, and **offcut area**.
5. Switch **Sheet #** tabs to view each layout.
6. Export via **Export** menu (CSV / SVG / HTML) or save the project.

---

## Algorithm

**Shelf packing** (guillotine-safe):

1. Flatten parts by quantity.
2. Sort by height descending.
3. Fill horizontal shelves left-to-right; new shelf when width is exhausted; new sheet when height is exhausted.
4. For each sheet, run coordinate-compression empty-rectangle detection to split leftover space into **offcuts** (≥ min size on both sides) and **waste**.

> Note: shelf packing is greedy — fast and predictable, but not globally optimal. Optimal 2D nesting is NP-hard.

---

## Project Structure

```
Material Cut/
├── Cargo.toml
├── build.rs           # embeds icon + version resources into the exe
├── assets/
│   ├── app.ico        # multi-size icon (generated)
│   └── icon_64.rgba   # raw RGBA used for the window icon (generated)
├── installer/
│   ├── material-cut.iss       # Inno Setup 6 script
│   └── tools/make_icon.py     # dependency-free icon generator
├── build-installer.bat        # one-click: build + installer + portable ZIP
└── src/
    ├── main.rs        # Entry point, window setup
    ├── model.rs       # Data model (Project, Part, Rect, results)
    ├── units.rs       # Unit conversion + fractional-inch parsing
    ├── packer.rs      # Shelf packing + empty-rectangle detection
    ├── io.rs          # Save/load + CSV/SVG/HTML export
    └── ui.rs          # egui interface + layout canvas
```

---

## Packaging (Windows installer)

`build-installer.bat` produces both distribution formats:

```bat
build-installer.bat
```

| Step | What happens |
|------|--------------|
| 1 | `cargo build --release` — GUI subsystem, stripped, icon + version info embedded via `build.rs` |
| 2 | `ISCC.exe` compiles `installer\material-cut.iss` → `dist\MaterialCut-<version>-Setup.exe` |
| 3 | Portable ZIP → `dist\MaterialCut-<version>-Portable.zip` |

**Prerequisites:** Rust toolchain (GNU target) with MinGW-w64 `windres` on `PATH`, and Inno Setup 6:

```bat
winget install JRSoftware.InnoSetup
```

### Installer behaviour

- **Per-user by default** — installs to `%LOCALAPPDATA%\Programs\Material Cut`, no UAC prompt. Users can pick an all-users install on the wizard's *Select Setup Install Mode* page.
- Start Menu shortcut; optional desktop shortcut (unchecked by default).
- Registers in *Apps & Features* with icon, version, and a working uninstaller.
- `AppMutex=MaterialCutSingleInstance` lets setup close a running instance before upgrading.
- x64 only (`x64compatible`), LZMA2/max compression.

### Customising

| Change | Where |
|--------|-------|
| Version | `Cargo.toml` only — the build script passes it to Inno Setup |
| Publisher / copyright | `build.rs` (`APP_PUBLISHER`, `APP_COPYRIGHT`) and `[Setup]` in the `.iss` |
| Product name, shortcut text | `#define`s at the top of `installer/material-cut.iss` |
| Force all-users (UAC) install | `PrivilegesRequired=admin`, `DefaultDirName={autopf}` |
| App identity for upgrades | `AppId` in the `.iss` — **never change it after the first release** |
| Icon artwork | `installer/tools/make_icon.py`, then re-run it and rebuild |

The app needs no external runtime: it links only against Windows system DLLs (UCRT is built into Windows 10/11), so no Visual C++ redistributable is required.

### Code signing

Unsigned installers trigger SmartScreen ("Windows protected your PC"). To sign, add to the `[Setup]` section:

```ini
SignTool=signtool sign /fd sha256 /tr http://timestamp.digicert.com /td sha256 $f
```

and run `ISCC /Ssigntool="..." installer\material-cut.iss`.

---

## License

Internal project. Not affiliated with CutWize.
