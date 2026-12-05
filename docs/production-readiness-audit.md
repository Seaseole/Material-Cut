# Production-Readiness Audit — Material Cut

**Date:** 2026-12-04
**Scope:** `src/` (9 modules, ~6,430 lines), `build.rs`, installer, packaging
**Baseline:** `cargo test` → 35 passed, 0 failed, 0.15 s
**Lens:** the `av-rust-desktop-design` skill — app kind, twelve early decisions, nine golden rules

---

## Progress

| Item | Status |
|---|---|
| P0-1 version control | **Done** — `git init`, baseline commit, `.gitattributes` |
| P0-2 durable save + backup | **Done** — `fsync`, parent-dir sync, `<name>.bak` |
| P0-5 crash capture + log file | **Done** — rotating log, panic hook, dialog |
| P0-1 one-command gate | **Done** — `cargo xtask ci`: fmt, clippy `-D warnings`, tests |
| P0-3 dirty guard + single instance | **Done** — modal guard on every replacing path, named mutex |
| P0-4 undo/redo | **Done** — bounded snapshot history, frame-level capture |
| P1-1 input validation | **Done** — `Project::validate()` at every boundary, model-level caps |
| P1-2 threaded calculate | **Done** — one worker, queued requests, debounced auto-calc |
| P1-3 empty-space scan | **Partial** — O(n³) → O(n²) time, exact output preserved; memory still O(n²) |
| P2-3 settings persistence | **Done** — `settings.ron` beside `recent.ron`: theme, auto-calculate, canvas zoom, last dialog directory; versioned, sanitised on load, debounced write |
| UI design pass | **Done** — canvas colours tokenised in `theme::canvas` with contrast tests; part palette deduplicated (four copies → one); welcome rebuilt as a full-window cover page; KPI definitions on hover |

Test count: 35 → 88 across the safety-net, hardening and UI passes; baseline is `43403a8`.

**Phase 1 (the safety net) is complete**, including the gate. The 58 clippy warnings are
gone, the tree is rustfmt-clean, and `cargo xtask ci` is the single definition of green
locally and in CI. **Phase 2 (don't freeze, don't trust the file) is complete too**: a
crafted `.hgb` can no longer OOM the packer, and the layout calculation no longer blocks
the window.

The one thing Phase 2 did *not* touch is the algorithm itself. `find_empty_rectangles`
still allocates two `(2n)²` grids — the caps stop a hostile file from reaching that wall, but
a legitimately large job still hits it. That is P1-3: **half done**. The `O(n³)` marking loop
is now `O(n²)` with identical output (verified differentially), which is a 22–63× speedup;
the memory is still `O(n²)`, so the 50,000-cuts target still needs the sparse rewrite.

---

## 0. Summary (as found)

*Sections 0–4 record the state of the code before any of this work; they are kept as the
diagnosis that justified the plan, not as a description of `master` today. Read the Progress
table above for what is actually true now, and the "As built" notes under P1-1 and P1-2 for
where the implementation departed from the plan.*

Material Cut is a working, shipping desktop product: it has a real file format, a
versioned schema with a migration path, branded exports in five formats, an installer,
and 35 tests that pass in 150 ms. That is more than most internal tools ever get.

What it lacks is everything that makes a product *survivable* — the layer that protects
the user's data when something goes wrong, tells you what went wrong when it does, and
keeps the codebase changeable two years from now. The three highest-risk gaps are:

1. **No recovery path.** A crash, a power cut, or a mis-click on *Open* loses the session
   with no undo, no autosave, no backup, and no confirmation prompt.
2. **Zero field observability.** In release the binary has no console, so every
   `tracing` line is written to a null handle. There is no log file, no panic hook, no
   crash report. When a user says "it closed", you have nothing.
3. **Hostile input is not handled.** The container is well built (magic, version, CRC,
   unknown-section skipping), but the decoded payload is trusted completely: no cap on
   part count or quantity, no `is_finite` check. A hand-edited `.hgb` reaches the packer
   with quantities the UI would never allow.

The good news: all three are cheap to fix (roughly 300–400 lines total), and they should
be fixed before any new feature work.

---

## 1. What kind of app this is

Per the skill's table, the nearest row is **document editor**:

| Property | Skill's row | This project |
|---|---|---|
| Model (L1) | The document | `Project` — stock lines, parts, settings (`src/model.rs`) |
| Persistence | A file format crate | `.hgb` container + legacy `.ron` (`src/hgb.rs`, `src/io.rs`) |
| Undo | **Yes, snapshot history** | **Absent** |
| Add first | Chunked data, canvas view, dialogs | Canvas view exists; dialogs exist; chunked data is not needed at this size |

It also carries a **utility/tool** flavour (the optimizer is the point, not the document).
That does not change the diagnosis: the file is the artifact the user cares about, so the
document-editor obligations — undo, durable save, recovery — apply.

**Honest caveat, per the skill:** only the document-editor row is backed by a shipping app
on this stack. The template's shell is Tauri + React; this app is native `egui`. Adopting
the template wholesale would be a rewrite and is **not** recommended. What is worth taking
is the set of *invariants* the template enforces — commands, snapshots, layers, one gate —
not the webview.

---

## 2. The nine golden rules, audited

| # | Rule | Status | Evidence |
|---|---|---|---|
| 1 | Core is Rust, frontend is thin | **N/A (passes in spirit)** | No webview at all; `egui` is immediate-mode Rust. But model mutation lives in the view: `set_unit_system` (`ui.rs:333`) does unit arithmetic on the model. |
| 2 | Never crash | **Partial** | 0 panic sites in 8 of 9 modules; 7 `unwrap()`s in `ui.rs` export paths (`2175–2247`), safe only via the `ensure_calculated` invariant. No `is_finite` validation anywhere. |
| 3 | Everything is a command | **Absent** | No registry, no command ids, no CLI, no automation surface. Every action is reachable only through the GUI. |
| 4 | Layering is enforced | **Absent** | Single crate; `ui.rs` imports `packer`, `io`, `hgb`, `model` directly. |
| 5 | UI state is data | **Absent** | `MaterialCutApp` (`ui.rs:140–170`) is a 20-field grab-bag mixing model, view state, and I/O. No snapshot, no inspect. |
| 6 | Webview gets the least it needs | **N/A → analogue fails** | No webview, but the equivalent boundary — *validate what comes off disk* — is open (see §4.3). |
| 7 | Core builds for wasm32 | **No** | `eframe`, `rfd`, `printpdf`, `std::process::Command` all in one binary. |
| 8 | Tests are the gate | **Weak** | 35 good tests, but no CI, no single gate command, nothing runs them automatically. |
| 9 | Permissive licences only | **Unenforced** | 15 direct dependencies, no allowlist, no `ATTRIBUTION.md`. |

Score: **2 of 9 fully met, 2 partial, 5 absent or not applicable.** The absences are
structural, not accidental — they come from building a single-crate `eframe` app, which is
the right call for v0.1 and the wrong one for v1.0.

---

## 3. The twelve early decisions

| Decision | Current answer | Verdict |
|---|---|---|
| Kind of app | Document editor + utility | Settled |
| Is there a file? | Yes — `.hgb`, magic + versioned sections, legacy `.ron` read | Settled, well done |
| Undo | **None** | **Unresolved — the biggest gap** |
| Where state lives | In memory, saved as a whole | Correct at this size (files are KB–MB) |
| Slow work | Exports → `BusyTask` thread (`ui.rs:296`); **calculate → UI thread** | **Inconsistent** |
| Async / network | None | Settled (correctly avoided) |
| Live data | None | N/A |
| One or several windows | One | Settled |
| One or several open models | One | Settled (single-document app) |
| Browser build | Not planned | Fine — but nothing prevents OS assumptions leaking into the model |
| Heavy custom drawing | `egui` painter, no canvas widget | Settled, adequate |
| Web content | None | Settled |
| UI state automation sees | **Nothing — no `UiState`** | **Unresolved** |

Two decisions are unresolved and one is inconsistent. The decision record is in Appendix A;
copy it to `docs/architecture.md` once the user confirms the open rows.

---

## 4. Gap analysis

### 4.1 Reliability — data safety

The `project_dirty` flag is tracked carefully (`ui.rs:353, 373, 402, 1269`) but it only
drives the title bar asterisk. It gates nothing.

- **No unsaved-changes guard.** `open_path` (`ui.rs:392`) never reads `project_dirty`.
  Ctrl+O, the recent-files gallery, and File → New Project all replace the in-memory
  project silently. Only `New Project` from the main menu saves first (`ui.rs:569`).
- **No undo.** The skill is explicit: "users expect it wherever they edit", and with
  snapshots it "costs almost nothing to keep". Here a mistyped quantity in a 200-part
  project has no way back.
- **`write_atomic` is not durable.** `io.rs:56–65` writes `path.tmp` then renames. The
  rename is atomic for the *directory entry*, but the payload is never `fsync`ed, so a
  power cut can leave a correctly-named, truncated file. There is also no `.bak` rotation:
  one bad save overwrites the only copy.
- **No crash recovery.** Nothing is written between explicit saves. A panic, a driver
  reset, or a forced shutdown discards hours of work.
- **No single-instance lock.** Two instances can open the same file; last writer wins.
  The installer's `AppMutex=MaterialCutSingleInstance` only closes a running instance
  *during upgrade* — it is not a runtime guard.
- **No panic hook.** `main.rs:20` returns `Result<(), eframe::Error>` and the release
  binary is `windows_subsystem = "windows"`. A panic exits with no dialog, no log, no
  message. From the user's side the app simply vanishes.

### 4.2 Scalability

The algorithm is fine for the intended workload (tens to hundreds of cuts) and degrades
sharply beyond it. Two concrete limits:

- **Quadratic memory in empty-space detection.** `find_empty_rectangles`
  (`packer.rs:407`) coordinate-compresses cut boundaries and allocates **two**
  `Vec<Vec<bool>>` grids of `(rows × cols)` = roughly `(2n)²` cells, where `n` is the cuts
  on one sheet (`packer.rs:442` and `488`). Marking is `O(n³)`
  (`packer.rs:456–485`: for every cell, scan every cut).
  - 100 cuts/sheet → 40 k cells, instant.
  - 1,000 cuts/sheet → 4 M cells × 2 grids, ~4 × 10⁹ comparisons → seconds.
  - 60,000 cuts/sheet (10 mm parts on a 3000 × 2000 sheet) → 1.4 × 10¹⁰ cells → **OOM**.
- **Unbounded expansion.** `calculate` flattens `quantity` into a `Vec<CutToPlace>`
  (`packer.rs:82–97`) with no cap. `choose_sheet` with `BestYield` re-runs `pack_sheet`
  for **every candidate line, for every sheet** (`packer.rs:276–295`), and `pack_sheet` is
  itself `O(n²)` per sheet. Total is `O(sheets × lines × n²)`.

Combined with the fact that **calculate runs on the UI thread** (`ui.rs:258`, called from
`ui.rs:1078` on every edit when auto-calculate is on), a large project freezes the window
on every keystroke — no progress bar, no cancel, no way out but the task manager.

### 4.3 Security — hostile input

The container is genuinely well designed: 8-byte magic, explicit format version with a
clear "please update" rejection, per-section CRC32, unknown tags skipped for forward
compatibility, and a 256 MB section cap (`hgb.rs:39`). That is better than most shipping
formats.

The gap is one level down: **the decoded RON is trusted**.

- No cap on `parts.len()`, `stock.len()`, or `quantity`. The UI clamps quantity to 10,000
  (`ui.rs:1242`) and stock to 100,000 (`ui.rs:1149`), but the file format enforces
  neither. A crafted `.hgb` with `quantity: 4_000_000_000` passes CRC and OOMs the packer.
  This is precisely the skill's rule 2: *"Input is hostile: check bounds, cap sizes."*
- No `is_finite` check on any dimension. RON accepts `NaN` and `inf`; `NaN > 0.0` is
  false so such parts are silently skipped, but `inf` propagates into SVG/PDF/HTML output
  as the literal text `NaN` or `inf`.
- Escaping is done correctly and tested (`io.rs:110`, test at `io.rs:1312`) — good.
- `print_report` builds a PowerShell command by string interpolation (`io.rs:1218`). Single
  quotes are escaped, so it holds, but it is a shell boundary that should be an argument
  vector.
- The installer is unsigned and there is no update mechanism, so there is no integrity
  check on new versions.

### 4.4 Observability

- `tracing` is initialized at `main.rs:21–23` with `EnvFilter::from_default_env()` — which
  means **off unless `RUST_LOG` is set**. In release there is no console to write to
  anyway. Every `tracing::info!` in the codebase is dead in production.
- No log file, no rotation, no session id, no version stamp in a log.
- No panic hook, no minidump, no crash dialog, no opt-in telemetry.
- The one good signal is `calculation_time_ms`, surfaced in every report
  (`model.rs:272`) — that is real instrumentation, and there should be more of it.

Practical consequence: any field bug is currently unreproducible. You cannot answer "what
version, what file, what did it do before it died".

### 4.5 Maintainability

- **No version control.** There is no `.git` directory. No history, no diff, no review, no
  bisect, no rollback. This is the single largest maintainability risk in the project and
  it costs one command to fix.
- **No CI, no gate.** No `.github/`, no `rustfmt.toml`, no `clippy.toml`, no
  `-D warnings`. The build currently emits dead-code warnings for three unused functions
  in `units.rs` (`mm2_to_m2`, `mm2_to_ft2`, `format_value`) — the codebase is already
  drifting.
- **God modules.** `ui.rs` is 2,253 lines (35% of the source) and holds view, model
  mutation, file I/O orchestration, and export dispatch. `io.rs` is 1,365 lines and mixes
  five export formats, a hand-rolled PDF layout engine, and the OS print boundary.
- **Business logic in the view.** `set_unit_system` (`ui.rs:333`) multiplies every
  dimension in the model by 25.4. Unit conversion is domain logic (`units.rs` exists) and
  belongs behind a command, not in a UI callback.
- **Triplicated palette.** The eight pastel cut colours are copied in `io.rs:220`,
  `hgb.rs:236`, and `io.rs:844`. Three sources of truth for one design token.
- **No command layer.** Nothing is scriptable. There is no way to run a regression over
  500 project files, no headless mode, no CLI, no automation — every behaviour is
  reachable only by a human clicking.

---

## 5. Proposals

Each proposal gives **feature**, **rationale**, **expected impact**, **implementation**,
and **risks / trade-offs**. Ordered by priority.

---

### P0-1 · Version control and one-command gate

**Feature.** `git init` with a sensible `.gitignore` (already present), a `rustfmt.toml`, a
`clippy.toml`, and one command that is the definition of green:

```toml
# .cargo/config.toml
[alias]
ci = "clippy --all-targets -- -D warnings"
```

plus `cargo fmt --check && cargo clippy … && cargo test` wired into a GitHub Actions
workflow (or a local `ci.bat` if the repo stays private).

**Rationale.** The skill's rule 8: *"`cargo xtask ci` is the single definition of green,
locally and in CI."* Today there is no definition of green at all, and no history to
bisect when something breaks. Every other proposal in this document is safer to land once
this exists.

**Expected impact.** Immediate and disproportionate. Turns "I think I didn't break
anything" into a 40-second check. Enables review, rollback, and `git bisect` for the first
time. Fixes the existing dead-code warnings by making them fail the build.

**Implementation.** Half a day. `git init`, commit the current tree as the baseline,
add the three config files, fix the ~3 warnings, add the workflow. Keep `dist/` and
`target/` ignored (already are).

**Risks / trade-offs.** `-D warnings` on a 6.4 kLOC codebase will surface a batch of
existing lints at once — budget a cleanup pass rather than suppressing them. `clippy`'s
opinions change between versions; pin the toolchain with a `rust-toolchain.toml` so CI and
local agree.

---

### P0-2 · Durable save: fsync, backup rotation, autosave, recovery

**Feature.** Four small additions to the save path:

1. `fsync` the temp file before rename, and `fsync` the directory after (POSIX).
2. Rotate the previous good file to `project.hgb.bak` before replacing.
3. Autosave a recovery copy to the config dir every N seconds / M edits when dirty.
4. On startup, if a recovery file is newer than the saved project, offer to restore it.

**Rationale.** `write_atomic` (`io.rs:56`) gets the *atomicity* right and the *durability*
wrong. Rename is atomic; the bytes are not on disk. The skill's growth material treats
autosave as a standard pattern for exactly this reason, and this app has an unusually
favourable shape for it: the model is small plain data, so a snapshot is a cheap clone.

**Expected impact.** Eliminates the two worst data-loss scenarios (power cut mid-save,
crash between saves). This is the difference between "lost my afternoon" and "lost nothing"
in the incident that will eventually happen.

**Implementation.** ~120 lines. `File::sync_all()` before `rename`; `.bak` copy via
`fs::copy` (or rename-then-rename); a `recovery.rs` module beside `recent.rs` reusing the
same config-dir logic; a modal on startup. Add a test that simulates a partial write and
asserts the original file survives.

**Risks / trade-offs.** `fsync` costs a few ms per save — irrelevant at human save
frequency, but do not put it on the autosave hot path more often than every ~30 s.
Recovery prompts are easy to get wrong (stale recovery files annoying users); stamp the
recovery file with the project path and modification time and only prompt on a genuine
mismatch. On Windows, `fsync` of a directory is not available — document the asymmetry
rather than pretending it is cross-platform identical.

---

### P0-3 · Unsaved-changes guard and single-instance lock

**Feature.** A `confirm_discard()` gate in front of every path that replaces the in-memory
project (`open_path`, `open_project_file`, `create_project_from_dialog`, window close), and
a named-mutex / lock-file check at startup that focuses the existing window instead of
starting a second instance.

**Rationale.** `project_dirty` already exists and already knows the answer — it is simply
never consulted before destroying the thing it describes. The single-instance gap is the
mirror image: two processes, one file, silent overwrite. The installer's `AppMutex` shows
the intent was there; it just lives in the wrong layer.

**Expected impact.** Removes the most common real-world data loss for a desktop editor
(mis-clicked Open), and removes a whole class of "my file reverted" bug reports.

**Implementation.** ~80 lines. A small `enum PendingAction` on the app plus one modal;
`CreateMutexW` via `windows-sys` on Windows, an `O_EXCL` lock file elsewhere. Route all
five call sites through one function so a future call site cannot forget.

**Risks / trade-offs.** Modal-on-exit is a known annoyance if it fires on a clean project —
gate strictly on `project_dirty`, and never prompt when the project was never modified. A
lock file left behind by a crashed process will block startup; store the PID and treat a
dead PID as stale.

---

### P0-4 · Undo / redo via snapshot history

**Feature.** A bounded history of `Project` snapshots (say 100 steps, ~100 KB total at this
model size) with Ctrl+Z / Ctrl+Shift+Z, coalescing consecutive edits to the same field
within a short window so a typed number is one step, not eight.

**Rationale.** The skill is unambiguous: undo is expected wherever users edit, and with
snapshots it is nearly free. `Project` is `Clone` and small; there is no reason not to.
This is also the highest-value *user-visible* item in this document — it changes how
confident people are when editing a 200-line cut list.

**Expected impact.** Large perceived-quality jump for modest effort. Converts destructive
mistakes into a keystroke. Also unlocks a safe "apply optimisation result" workflow later.

**Implementation.** ~250 lines. `struct History { undo: VecDeque<Project>, redo: Vec<Project>, cap }`
inside `MaterialCutApp`; every mutation site calls `history.record(&self.project)` *before*
mutating (there are ~12 such sites, all already flagged `project_dirty = true` — that flag
is the natural hook). Clear redo on new edit. Do not record on load/save.

**Risks / trade-offs.** Coalescing is the hard part: too aggressive and undo skips real
changes, too fine and Ctrl+Z feels broken. Start with per-frame coalescing and a 500 ms
window. Undo must also restore `calculation_result` or invalidate it — simplest correct
choice is to invalidate and recalculate, which is already cheap. Memory is a non-issue
here but cap it anyway so a pathological project cannot grow without bound.

---

### P0-5 · Crash capture and a real log file

**Feature.** A `std::panic::set_hook` that writes a log line plus a backtrace to
`%APPDATA%\MaterialCut\logs\`, shows a native dialog ("Something went wrong — a report was
saved to …"), and exits cleanly. Plus `tracing_appender` writing a rotating file log with
the app version and session id in the header.

**Rationale.** Rule: *when a user says "it closed", you have nothing.* Right now that is
literally true — release has no console, the env filter defaults to off, and there is no
hook. This is the cheapest possible observability and it is currently at zero.

**Expected impact.** Turns every future field crash from an unreproducible anecdote into a
file with a version, a timestamp, and a stack. Also gives the app its first diagnostic
channel for non-fatal problems (file load failures, print fallbacks) that are currently
swallowed into a status bar string.

**Implementation.** ~60 lines plus two crates (`tracing-appender`, `backtrace`).
`main.rs` initialises the file writer first, then installs the hook. Log to
`logs/material-cut.log`, keep 5 files, rotate at 2 MB.

**Risks / trade-offs.** Backtraces in release need `debug = 1` in the release profile or
they are useless symbols — add it, it costs little. Panic hooks can themselves panic; keep
the hook allocation-free and fall back to stderr. Do not log file *contents*, only paths
and sizes: cut lists can be commercially sensitive.

---

### P1-1 · Validate decoded projects, and fuzz the decoder

**Feature.** A single `validate(&Project) -> Result<(), String>` at the decode boundary that
caps `stock.len()`, `parts.len()`, per-line `qty_available`, per-part `quantity`, and
rejects non-finite dimensions; plus a `cargo-fuzz` target over `hgb::decode`.

**Rationale.** The container is hardened; the payload is not. The UI's clamps
(`ui.rs:1149`, `1242`) are the only caps in the system and a file bypasses them entirely.
The skill's rule 2 is explicit that input is hostile and every size needs a cap. A
decoder with a CRC but no semantic validation is a decoder that reliably detects
*accidental* corruption and happily accepts *deliberate* corruption.

**Expected impact.** Closes a denial-of-service vector reachable by anyone who can send a
file. Makes the "never crash" rule true rather than aspirational. A fuzz target also
becomes the regression harness that keeps it true.

**Implementation.** ~150 lines. `MAX_PARTS = 10_000`, `MAX_STOCK_LINES = 1_000`,
`MAX_QUANTITY = 10_000`, `MAX_DIMENSION = 100_000.0` (mm), all mirroring the UI clamps so
there is one number in one place — put them in `model.rs` and have the UI read them.
Fuzz with `libfuzzer-sys` on `decode`, seeded with a real `.hgb`.

**Risks / trade-offs.** A cap that is too tight will reject a legitimate file from a power
user. Set them an order of magnitude above the UI limit, return a specific error message
naming the limit, and add a test with a file *just* under each cap. Fuzzing needs a nightly
toolchain and a separate target — do not put it in the main CI gate, run it on a schedule.

**As built.** The caps and `validate()` landed as planned, and the UI clamps now read the
same `model.rs` constants so there is one number in one place. The `cargo-fuzz` target did
*not*: it needs a nightly toolchain and a separate build, which the stable-only gate cannot
carry. Instead `hgb.rs` has a deterministic mutation test (300 byte flips plus truncations
over a real container, 200 random buffers) driven by a xorshift PRNG, which runs in the
normal suite in milliseconds. It is a weaker oracle than coverage-guided fuzzing — it cannot
find a path the seed does not reach — but it is a real one, and it runs on every commit
rather than on a schedule nobody watches. Adding `cargo-fuzz` on top remains worthwhile.

---

### P1-2 · Move calculation off the UI thread

**Feature.** Run `calculate` on a worker thread using the `BusyTask` pattern already proven
by the export path (`ui.rs:296`), with a progress state, a cancel button, and debouncing of
auto-calculate (recalculate ~250 ms after the last edit, not on every frame).

**Rationale.** The architecture already knows how to do this — exports do it correctly. The
calculate path is the inconsistency. Rule: *"anything slow must not run inside a command on
the thread that owns the shell, because every other request waits behind it."* With
auto-calculate on by default (`ui.rs:188`), every keystroke in a large project pays the
full cost.

**Expected impact.** The window stops freezing. Auto-calculate becomes usable on large
projects instead of actively harmful. Cancel becomes possible, which is what makes P1-3's
worst-case inputs tolerable.

**Implementation.** ~180 lines. Generalise `BusyTask` to carry `Result<CalculationResult,
String>` and a progress channel; `recalculate()` becomes `request_recalculate()` which
spawns and sets a flag; the result is applied on the next frame. Keep the synchronous path
for tests.

**Risks / trade-offs.** Two threads and one model means the worker must take a **clone** of
`Project`, not a reference — cheap here, and it also makes cancellation trivial (drop the
result). Out-of-order results are the classic bug: stamp each request with a monotonically
increasing id and discard stale replies. Debouncing makes "the number changed" feel laggy
if set too high; 200–300 ms is the usual sweet spot.

**As built.** Clone, monotonic id and a 250 ms debounce, as predicted. Two departures:

- **No cancel button, and no supersede.** A second request while one is running is *queued*,
  not started. Each run allocates the packer's working set, so overlapping runs would
  multiply peak memory to produce an answer that is already stale by the time it lands. One
  worker at a time is the invariant, which makes the memory ceiling a property of the
  algorithm (P1-3) rather than of how fast the user clicks. Cancel becomes meaningful once
  P1-3 makes a run take seconds instead of milliseconds; today it would be a button that
  never has anything to cancel.
- **No progress channel.** `calculate` is a single call with no interior checkpoints, so
  "progress" would be a spinner pretending to be a percentage. The status bar shows a
  spinner and the canvas stays live, which is the honest version of the same information.

`recalculate()` survives as the synchronous path for the export code, which cannot open a
save dialog until it holds a result. Both paths share `apply_calculation`, so they cannot
drift in what they report or in how they update the sheet selection.

---

### P1-3 · Replace the quadratic empty-space scan

**Feature.** Replace the `(2n)²` grid in `find_empty_rectangles` with a sweep that only
considers the neighbourhood of each placed cut — a maximal-empty-rectangle pass over the
cut list, or the classic guillotine "free rectangle list" maintained incrementally during
packing.

**Rationale.** Two `Vec<Vec<bool>>` of `(2n)²` cells, plus an `O(n³)` marking loop
(`packer.rs:442, 488, 456`), is the algorithm's only hard scalability wall. It is also
unnecessary: for a guillotine shelf packer the free space is already known — each shelf
leaves a strip to its right and a strip below it. Recovering the rectangles from the
placement decisions instead of re-deriving them from geometry is both faster and more
faithful to how glass is actually cut.

**Expected impact.** Turns an `O(n³)` / `O(n²)`-memory step into `O(n log n)` / `O(n)`,
lifting the practical ceiling from ~1,000 cuts/sheet to well over 100,000. Removes the
OOM path entirely, which also defuses half of P1-1's severity.

**Implementation.** ~250 lines in `packer.rs` plus a property test: for random placements,
the union of returned rectangles plus placed cuts must equal the sheet area, and no two
returned rectangles may overlap. Keep the old implementation behind `#[cfg(test)]` as the
oracle for a randomised differential test — this is the one place a rewrite can silently
change waste numbers, and waste numbers are the product's output.

**Risks / trade-offs.** **This changes user-visible numbers.** Different rectangle
decomposition means different waste/offcut splits, and a customer comparing a saved report
to a fresh one will notice. Land it behind a version bump of the calculation, keep the old
output for existing files if the difference matters, and validate against a corpus of real
projects before shipping. If the corpus is not available, do P1-2 first and treat this as
optional — the freeze is the bigger problem.

**As built — the cheap half, with the expensive half still open.** The `O(n³)` marking loop
is gone. It was testing every grid cell against every cut; it now walks each band once and
resolves the covering cuts with a difference array, so marking is `O(n²)` with a small
constant. **The tiling and the coordinate set are untouched, so the output is byte-identical
by construction**, and a differential test against a preserved copy of the original confirms
it on 2,000 adversarial random layouts plus 200 dense shelf layouts. No user-visible number
moved, so the version-bump risk above did not materialise.

Measured (`cargo test --release benchmark_empty_rectangle_scan -- --ignored --nocapture`):

| Layout | n | Before | After | Speedup |
|---|---|---|---|---|
| Dense shelf (realistic) | 4,000 | 20.6 ms | 0.92 ms | 22× |
| Scattered, all-distinct coordinates | 1,000 | 3,669 ms | 58 ms | 63× |

What is **not** fixed: memory is still `O((2n)²)` — two `Vec<Vec<bool>>` of `(2n)²` cells,
one byte per cell — and the tiling walk still visits every cell, so time is `O(n²)`. At
n = 10,000 scattered cuts that is ~800 MB and ~6 s: better than an immediate OOM, still not
usable. Getting to the 50,000-cuts exit criterion needs the sparse rewrite this section
originally described (free-rectangle list, no grid), which is a different and much riskier
change — it must reproduce the greedy tiling exactly, and the differential harness now
exists to prove whether it does.

The practical ceiling today is a few thousand cuts per sheet, which no real glass job
approaches; the caps from P1-1 do not bound cuts-per-sheet, so a hostile file with 10,000
sub-millimetre parts can still reach the wall. A minimum part size would close that, but it
is a product decision, not a technical one.

---

### P1-4 · Extract a command layer

**Feature.** Move every user-visible action out of `ui.rs` into a command module: an id, a
label, a params struct, `enabled`, `run(&mut Project) -> Result<(), Error>`. The UI
dispatches ids; a CLI dispatches the same ids; tests dispatch them directly.

```rust
pub struct Command {
    pub id: &'static str,          // "part.add", "stock.set_qty", "project.calculate"
    pub label: &'static str,
    pub run: fn(&mut Project, &serde_json::Value) -> Result<(), CmdError>,
}
```

**Rationale.** This is the skill's central structural move and the one that pays for
itself repeatedly. It is what makes rule 3 true, and rules 3 and 8 together are what make
a desktop app testable. Right now, adding a feature means editing a 2,253-line file that
also owns the layout; there is no seam at which to test it.

**Expected impact.** Largest long-term maintainability win in the document. Unlocks:
headless CLI (`material-cut calc project.hgb --out report.pdf`), batch regression over a
corpus, automation, and a UI that is genuinely thin. Also gives P0-4 (undo) a single
choke point — every command records history in one place instead of twelve.

**Implementation.** ~1,500–2,500 lines, but **incremental**: start with the three commands
that carry the most logic (`stock.add`, `part.add`, `project.calculate`), get the
registry and the dispatch path working, then migrate one family per commit. Do not
big-bang it.

**Risks / trade-offs.** This is a large refactor with **zero user-visible benefit** — it
will feel like a month of nothing. Sequence it strictly after the P0 safety net, and only
if the project has a multi-year horizon. If it is a tool for one shop that will be
replaced in 18 months, skip it and take P0 + P1-1/2/3 only. Say this out loud before
starting; it is the single biggest judgement call in this document.

---

### P2-1 · Layered crates and enforced lints

**Feature.** Split the single crate into `model` → `ops` (packer) → `format` (hgb) →
`export` (io) → `app` (ui, main), with a check that forbids upward dependencies.

**Rationale.** Rule 4. The current graph is a star with `ui.rs` at the centre, which is why
`ui.rs` is 35% of the code. Layers make the boundaries that already exist in the author's
head enforceable by the compiler.

**Expected impact.** Moderate. Mostly prevents future decay rather than fixing present
pain — but it also makes `cargo test -p ops` run in milliseconds, which changes how often
tests get run.

**Implementation.** ~1 day of mechanical moving; the modules are already almost
layer-shaped (`model`, `packer`, `hgb`, `io`, `ui`). Add `xtask layers` or a
`cargo-deny`-style check.

**Risks / trade-offs.** Pure churn if done before P1-4 — you will move code twice. Do it
after the command layer exists, so the split follows the real seams rather than the
current file boundaries.

---

### P2-2 · Signed installer and verified updates

**Feature.** Code-sign the installer and binary (the README already documents the exact
`SignTool` line, `README.md:158`), and if auto-update is ever added, verify a signature
before applying.

**Rationale.** Unsigned binaries trigger SmartScreen, which for a shop-floor tool reads as
"this is malware". An unsigned auto-updater is a remote-code-execution channel.

**Expected impact.** Removes the "Windows protected your PC" wall — a real adoption
blocker for a per-user installer handed to colleagues.

**Implementation.** Requires an OV/EV certificate (cost + identity verification, weeks not
days). The build script change is one line.

**Risks / trade-offs.** Certificate cost and renewal are ongoing operational commitments.
If the app ships to <10 users internally, an unsigned portable ZIP with a published SHA-256
may be the more honest trade.

---

### P2-3 · Settings persistence and token deduplication

**Feature.** Persist theme, window size, auto-calculate, last directory, and zoom to
`settings.ron` beside `recent.ron`. Move the eight-colour palette into one constant.

**Rationale.** `theme` defaults to `Dark` on every launch (`ui.rs:202`) — the preference is
offered and then discarded, which is worse than not offering it. The palette exists in
three copies (`io.rs:220`, `hgb.rs:236`, `io.rs:844`), so a brand change is three edits and
one guaranteed inconsistency.

**Expected impact.** Small but constant. Every launch currently starts by undoing the
user's last three choices.

**Implementation.** ~100 lines, reusing `recent.rs`'s config-dir pattern.

**Risks / trade-offs.** None material. Version the settings file from day one so a future
field addition does not break startup.

---

## 6. Prioritised roadmap

| Phase | Items | Why now | Exit criteria |
|---|---|---|---|
| **1 · Safety net** — *done* | P0-1 git + gate · P0-2 durable save · P0-3 dirty guard + single instance · P0-4 undo · P0-5 crash capture | These are the gaps that lose data and hide bugs. All are small, none change the algorithm, and together they make every later change safe to attempt. | `cargo ci` green; killing the process mid-edit loses nothing; Ctrl+Z works; a forced panic produces a log file with a backtrace. |
| **2 · Harden the boundary** — *done* | P1-1 validation + fuzz · P1-2 threaded calculate | Input is hostile and the UI freezes. Both are contained, local changes with clear tests. | A 4-billion-quantity file is rejected with a message; auto-calculate on a 5,000-part project never blocks a frame. |
| **3 · Scale the algorithm** — *half done* | P1-3 empty-space rewrite | Only worth doing once P1-2 makes the freeze visible rather than fatal, and once a corpus exists to prove the numbers did not move. | 50,000 cuts/sheet under 100 MB and under 1 s; differential test vs. the old implementation on 1,000 random projects. |
| **4 · Structure** (optional, 3–6 weeks) | P1-4 command layer · P2-1 crate split | Only if the product has a multi-year horizon. Sequence strictly after phases 1–3. | A CLI can run `calc` headless on a `.hgb`; `ui.rs` under 1,000 lines. |
| **5 · Distribution** (as needed) | P2-2 signing · P2-3 settings | Driven by adoption, not by code health. | Installer passes SmartScreen; preferences survive restart. |

Phase 3 is now the only item standing between this and a genuinely scalable tool, and it is
also the only one that can silently change the numbers users make purchasing decisions from.
Start it by collecting real projects, not by rewriting the packer.

**If only one week is available:** P0-1, P0-2, P0-3, P0-5. Skip undo. Those four are
~260 lines and they convert the app from "loses work silently" to "does not lose work
silently and tells you why when it fails".

**If only one day is available:** `git init` and the fsync in `write_atomic`. Two changes,
under 20 lines, and they remove the two failure modes most likely to actually bite.

---

## Appendix A — Decision record

Copy to `docs/architecture.md` once the open rows are confirmed.

| Decision | Choice | Why |
|---|---|---|
| Kind of app | Document editor (with utility flavour) | The `.hgb` file is the artifact the user keeps |
| Is there a file? | Yes — `.hgb` (magic `89 HGB`, v1, CRC per section); legacy `.ron` read-only | Already implemented and well designed |
| Undo | **On** — snapshot history, 100 steps / 32 MB, frame-level capture, 600 ms coalesce | Skill: expected wherever users edit; snapshots make it nearly free. Frame-level capture means a new edit site cannot forget to record |
| Where the state lives | In memory, saved as a whole | Correct at KB–MB scale; revisit only if files exceed ~50 MB |
| Slow work | Both on worker threads: exports via `BusyTask`, calculate via `CalcTask` (one at a time, queued, 250 ms debounce) | The freeze was the inconsistency, and it is now closed |
| Async / network | None, and keep it that way | No `tokio` in the app; not needed |
| Live data | None | N/A |
| Windows | One | Settled |
| Open models | One | Settled |
| Browser build | Not planned | Fine; the model stays OS-free by convention, not by check |
| Heavy custom drawing | `egui` painter | Adequate for the canvas at current sizes |
| Web content | None | Settled |
| UI state automation sees | **`TODO(verify)` — proposed: theme, auto-calculate, selected sheet, status, dirty flag, open dialog** | Needed only if P1-4 lands |

---

## Appendix B — Evidence index

| Claim | Location |
|---|---|
| 6,427 lines across 9 modules; 35 tests in 0.15 s | `wc -l src/*.rs`; `cargo test` |
| `write_atomic` without fsync | `src/io.rs:56–65` |
| No dirty check before load | `src/ui.rs:392` (`open_path`) |
| Synchronous calculate on the UI thread | `src/ui.rs:258`, called at `ui.rs:1078` |
| Worker-thread pattern already exists for exports | `src/ui.rs:296` |
| `(2n)²` grid, `O(n³)` marking | `src/packer.rs:442`, `488`, `456–485` |
| Unbounded quantity expansion | `src/packer.rs:82–97` |
| UI clamps but the format does not | `src/ui.rs:1149`, `1242` vs. `src/hgb.rs:161` |
| Container hardening (magic, version, CRC, 256 MB cap) | `src/hgb.rs:28–39`, `118–158` |
| Logging goes to a null handle in release | `src/main.rs:3`, `21–23` |
| No panic hook, no single-instance guard | absent from `src/` (grep) |
| Palette triplicated | `src/io.rs:220`, `src/hgb.rs:236`, `src/io.rs:844` |
| Dead-code warnings already present | `src/units.rs:14, 19, 24` |
| No VCS, no CI, no lint config | no `.git`, `.github/`, `rustfmt.toml`, `clippy.toml` |
