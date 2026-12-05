use crate::io::{
    export_cut_list_csv, export_layout_svg, export_report_html, export_report_pdf,
    export_stock_summary_csv, export_workbook_xlsx, load_preview, load_project, print_report,
    save_project,
};
use crate::model::{
    CalculationResult, Part, Project, Rect, SheetPolicy, StockSheet, UnitSystem, MAX_DIMENSION,
    MAX_PART_QUANTITY, MAX_STOCK_QUANTITY,
};
use crate::packer::calculate;
use eframe::egui;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

// ---------------------------------------------------------------- design tokens

use crate::theme::{self, ThemeMode};

/// KPI card content width. Fixed, so the four-card pitch is exact and a longer
/// figure ("1,234.5 m²") cannot widen one card and shift the row.
const KPI_WIDTH: f32 = 150.0;

/// Recent-project thumbnail width, and the frame padding around it.
const RECENT_CARD_W: f32 = 176.0;
const RECENT_CARD_PAD: f32 = 8.0;

/// Width of the welcome page's content column. The welcome owns the whole
/// window, so without a cap a 1500 px-wide window stretches one line of prose
/// and the gallery row edge to edge, which reads as an accident of window
/// size rather than as a designed page.
const WELCOME_COLUMN_W: f32 = 760.0;

/// Widths of the two welcome-page actions. Fixed, so the pair can be centred
/// by hand: a horizontal child reports the column width rather than its
/// content width to the centre-aligning layout, which leaves a plain row
/// parked against the left edge. The step cards and the gallery row below
/// carry the same indent for the same reason.
const WELCOME_BTN_PRIMARY_W: f32 = 170.0;
const WELCOME_BTN_SECOND_W: f32 = 140.0;

/// Status-bar greeting while the project is empty. A zeroed "Calculated:
/// 0 sheets" line is true but useless on the cover page.
const WELCOME_STATUS: &str =
    "Welcome - create a new project or open an existing one to get started";

// Plot colours for the canvas live in `theme::canvas`: they are fixed across
// themes because the same sheet is drawn by the canvas, the legend and every
// exporter, and they must not disagree.

// ---------------------------------------------------------------- new project draft

#[derive(Debug, Clone)]
struct DraftPart {
    label: String,
    width: f64,
    height: f64,
    quantity: u32,
}

#[derive(Debug, Clone)]
struct NewProjectDraft {
    open: bool,
    unit: UnitSystem,
    sheet_no: String,
    sheet_width: f64,
    sheet_height: f64,
    sheet_qty: u32,
    sheet_orderable: bool,
    kerf: f64,
    min_offcut: f64,
    allow_extra_sheets: bool,
    parts: Vec<DraftPart>,
}

impl Default for NewProjectDraft {
    fn default() -> Self {
        Self {
            open: false,
            unit: UnitSystem::Metric,
            sheet_no: String::new(),
            sheet_width: 0.0,
            sheet_height: 0.0,
            sheet_qty: 0,
            sheet_orderable: true,
            kerf: 0.0,
            min_offcut: 0.0,
            allow_extra_sheets: true,
            parts: Vec::new(),
        }
    }
}

impl NewProjectDraft {
    fn validation_error(&self) -> Option<String> {
        if self.sheet_width <= 0.0 || self.sheet_height <= 0.0 {
            return Some("Sheet width and length must be greater than zero.".to_string());
        }
        for (i, p) in self.parts.iter().enumerate() {
            if p.quantity > 0 && (p.width <= 0.0 || p.height <= 0.0) {
                return Some(format!(
                    "Cut {}: width and length must be greater than zero (or set quantity to 0 to drop the row).",
                    i + 1
                ));
            }
        }
        None
    }

    fn build_project(&self) -> Project {
        let mut project = Project::new();
        project.unit_system = self.unit;
        project.kerf = self.kerf.max(0.0);
        project.min_offcut_size = self.min_offcut.max(0.0);
        project.allow_extra_sheets = self.allow_extra_sheets;
        let no = if self.sheet_no.trim().is_empty() {
            "S-001".to_string()
        } else {
            self.sheet_no.trim().to_string()
        };
        let mut sheet = StockSheet::new(no, self.sheet_width, self.sheet_height, self.sheet_qty);
        sheet.orderable = self.sheet_orderable;
        project.stock.push(sheet);
        for p in &self.parts {
            if p.quantity > 0 && p.width > 0.0 && p.height > 0.0 {
                project.parts.push(Part::new(
                    p.label.trim().to_string(),
                    p.width,
                    p.height,
                    p.quantity,
                ));
            }
        }
        project
    }
}

// ---------------------------------------------------------------- app state

pub struct MaterialCutApp {
    project: Project,
    calculation_result: Option<CalculationResult>,
    auto_calculate: bool,
    needs_recalculate: bool,
    selected_sheet: Option<usize>,
    canvas_offset: egui::Vec2,
    canvas_zoom: f32,
    dragging_canvas: bool,
    drag_start: Option<egui::Pos2>,
    offset_start: Option<egui::Vec2>,
    show_settings: bool,
    status_message: String,
    status_is_error: bool,
    project_path: Option<std::path::PathBuf>,
    project_dirty: bool,
    window_title: String,
    theme: ThemeMode,
    new_project: NewProjectDraft,
    busy_task: Option<BusyTask>,
    /// The layout calculation currently running off the UI thread, if any. Kept
    /// apart from `busy_task` so an export in progress does not block a
    /// recalculation and a long calculation does not disable the export buttons.
    calc_task: Option<CalcTask>,
    /// Bumped once per calculation request. A result whose id is no longer current
    /// was superseded by a newer request and is dropped instead of applied.
    calc_seq: u64,
    /// The user explicitly asked for a calculation that has not started yet, because
    /// one was already running. Separate from `needs_recalculate`, which means "the
    /// inputs changed" - an explicit request must be honoured even with
    /// auto-calculate off.
    calc_wanted: bool,
    /// When the inputs last changed, used to debounce auto-calculate so a drag
    /// produces one calculation rather than one per frame.
    inputs_changed_at: Option<std::time::Instant>,
    /// Most recently opened or saved `.hgb` files, newest first
    recent: Vec<PathBuf>,
    /// Lazily loaded gallery cards (thumbnail + summary); `None` = unreadable file
    recent_cards: HashMap<PathBuf, Option<RecentCard>>,
    /// File passed on the command line (double-click in Explorer), opened on the first frame
    pending_open: Option<PathBuf>,
    /// An action that would replace the project, held back until the user decides
    /// what to do with unsaved changes.
    pending_confirm: Option<PendingAction>,
    /// Set once the user has agreed to close, so the close request goes through.
    exit_confirmed: bool,
    /// Undo/redo snapshots.
    history: History,
    /// The project as it was when the current edit burst started; `Some` only while a
    /// frame is being captured, so a redraw that changes nothing costs no clone.
    pre_edit: Option<Project>,
    /// The project as it was last written to disk, used to decide whether undo has
    /// brought the project back to a clean state.
    saved_project: Option<Project>,
    /// Set by `--screenshot <path>`: capture the window and exit. A developer tool,
    /// so a UI change can be looked at instead of imagined.
    screenshot: Option<ShotJob>,
    /// Welcome-page content height as measured last frame. Used to centre the
    /// page vertically when it fits and let it scroll when it does not; a
    /// one-frame lag on a page this quiet is invisible.
    welcome_content_h: f32,
    /// Persisted preferences: theme, auto-calculate, canvas zoom and the last
    /// directory a file dialog visited. Mirrored from the live fields by
    /// `sync_settings` once per frame, so a new preference control cannot
    /// forget to persist itself.
    settings: crate::settings::Settings,
    /// When a preference last changed. The write to disk follows half a second
    /// later, so a zoom gesture costs one write instead of one per frame.
    settings_changed_at: Option<std::time::Instant>,
}

/// One `--screenshot` request in flight.
struct ShotJob {
    path: PathBuf,
    started: std::time::Instant,
    requested: bool,
}

/// Something the user asked for that would throw away the current project.
///
/// Nothing here is destructive on its own: `request` only performs it once the
/// project is saved or the user has explicitly discarded it.
#[derive(Clone, Debug)]
enum PendingAction {
    /// Show the Open dialog, then load whatever is picked
    OpenDialog,
    /// Load a known path (recent-projects gallery)
    OpenPath(PathBuf),
    /// Show the New Project dialog
    NewProject,
    /// Drop the current project and return to the welcome screen
    CloseProject,
    /// Close the window
    Exit,
}

/// One entry of the recent-projects gallery on the welcome screen.
struct RecentCard {
    texture: Option<egui::TextureHandle>,
    meta: crate::hgb::PreviewMeta,
}

/// A background export/print job so the UI stays responsive and can explain
/// the wait in the status bar.
struct BusyTask {
    label: String,
    rx: std::sync::mpsc::Receiver<Result<String, String>>,
}

/// One layout calculation running on a worker thread.
///
/// `calculate` is CPU-bound and, on a large project, long enough to freeze the
/// window. Running it here keeps the canvas panning and the cancel button live.
/// The thread is never joined: a superseded run is left to finish and drop its
/// result, because waiting for it is exactly the stall this exists to avoid.
struct CalcTask {
    id: u64,
    rx: std::sync::mpsc::Receiver<CalculationResult>,
}

/// Auto-calculate waits this long after the last input change. Long enough that
/// dragging a value produces one calculation, short enough to feel immediate.
const AUTO_CALC_DELAY: std::time::Duration = std::time::Duration::from_millis(250);

/// Preference writes follow a change by this much. Long enough that a zoom
/// gesture is one write to disk, short enough that a crash loses at most a
/// toggled theme.
const SETTINGS_SAVE_DELAY: std::time::Duration = std::time::Duration::from_millis(500);

// ---------------------------------------------------------------- undo history

/// Snapshots of the project, one per user-visible edit.
///
/// Snapshots rather than inverse operations: `Project` is small plain data, so a clone
/// is cheaper than maintaining an undo command per field, and it cannot get the
/// inverse wrong. Two bounds keep a long session from growing without limit - a step
/// count and an approximate byte budget, because step count alone still scales with
/// project size.
#[derive(Default)]
struct History {
    undo: std::collections::VecDeque<Project>,
    redo: Vec<Project>,
    /// When the last snapshot was taken, so a burst of edits becomes one step.
    last_at: Option<std::time::Instant>,
}

const MAX_STEPS: usize = 100;
/// Roughly 32 MB of snapshots. Evicts the oldest steps first.
const MAX_BYTES: usize = 32 * 1024 * 1024;
/// Edits closer together than this belong to the same undo step.
const COALESCE: std::time::Duration = std::time::Duration::from_millis(600);

/// Coarse size estimate; good enough to bound the history, not a real allocation count.
fn approx_bytes(project: &Project) -> usize {
    // Uuid + two f64 + u32 + String overhead for stock, a bit more for parts.
    1024 + project.stock.len() * 128 + project.parts.len() * 160
}

impl History {
    /// Record the state the project was in *before* the current edit.
    ///
    /// Repeated calls inside the coalescing window are ignored: the snapshot already on
    /// top is the state before the whole burst, which is what one Ctrl+Z should reach.
    fn record(&mut self, before: Project) {
        let now = std::time::Instant::now();
        let same_burst = self
            .last_at
            .is_some_and(|t| now.duration_since(t) < COALESCE)
            && !self.undo.is_empty();
        self.last_at = Some(now);
        self.redo.clear();
        if same_burst {
            return;
        }

        if self.undo.len() >= MAX_STEPS {
            self.undo.pop_front();
        }
        self.undo.push_back(before);

        while self.undo.len() > 1 {
            let total: usize = self.undo.iter().map(approx_bytes).sum();
            if total <= MAX_BYTES {
                break;
            }
            self.undo.pop_front();
        }
    }

    /// The state to restore, with the current one pushed onto the redo stack.
    fn undo(&mut self, current: &Project) -> Option<Project> {
        let previous = self.undo.pop_back()?;
        self.redo.push(current.clone());
        // Never merge an edit that follows an undo into the step before it.
        self.last_at = None;
        Some(previous)
    }

    fn redo(&mut self, current: &Project) -> Option<Project> {
        let next = self.redo.pop()?;
        self.undo.push_back(current.clone());
        self.last_at = None;
        Some(next)
    }

    fn clear(&mut self) {
        self.undo.clear();
        self.redo.clear();
        self.last_at = None;
    }

    fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }
}

impl Default for MaterialCutApp {
    fn default() -> Self {
        // Preferences survive restarts; every field below that a preference
        // owns is seeded from the file rather than from a literal.
        let settings = crate::settings::load();
        Self {
            // Fresh, fully empty project on every launch
            project: Project::new(),
            calculation_result: None,
            auto_calculate: settings.auto_calculate,
            needs_recalculate: true,
            selected_sheet: None,
            canvas_offset: egui::Vec2::ZERO,
            canvas_zoom: settings.canvas_zoom,
            dragging_canvas: false,
            drag_start: None,
            offset_start: None,
            show_settings: false,
            status_message: "Welcome - create a new project to get started".to_string(),
            status_is_error: false,
            project_path: None,
            project_dirty: false,
            window_title: String::new(),
            theme: settings.theme,
            // The welcome page is the landing surface and carries its own
            // primary "New Project" action; a dialog opening over it on every
            // launch hid the page and, worse, popped an empty zeroed form over
            // a project opened from the command line.
            new_project: NewProjectDraft::default(),
            busy_task: None,
            calc_task: None,
            calc_seq: 0,
            calc_wanted: false,
            // `None` means "due immediately", so the first calculation starts on the
            // first frame instead of waiting out a debounce nothing is racing.
            inputs_changed_at: None,
            recent: crate::recent::load(),
            recent_cards: HashMap::new(),
            pending_open: None,
            pending_confirm: None,
            exit_confirmed: false,
            history: History::default(),
            pre_edit: None,
            saved_project: None,
            screenshot: None,
            welcome_content_h: 0.0,
            settings,
            settings_changed_at: None,
        }
    }
}

impl MaterialCutApp {
    pub fn new() -> Self {
        Self::default()
    }

    /// Open this file on the first frame (used for `material-cut.exe project.hgb`).
    pub fn with_startup_file(mut self, path: Option<PathBuf>) -> Self {
        self.pending_open = path;
        self
    }

    /// Capture the window to `path` once the UI has settled, then close.
    pub fn with_screenshot(mut self, path: Option<PathBuf>) -> Self {
        self.screenshot = path.map(|path| ShotJob {
            path,
            started: std::time::Instant::now(),
            requested: false,
        });
        self
    }

    /// Drive a pending `--screenshot` request.
    ///
    /// Waits for the first calculation to land before asking for the framebuffer,
    /// otherwise the capture shows a spinner rather than the result. The wait is
    /// bounded so a broken calculation cannot hang a capture forever.
    fn tick_screenshot(&mut self, ctx: &egui::Context) {
        let Some(job) = self.screenshot.as_ref() else {
            return;
        };
        let (path, started, requested) = (job.path.clone(), job.started, job.requested);

        if requested {
            let image = ctx.input(|i| {
                i.raw.events.iter().find_map(|e| match e {
                    egui::Event::Screenshot { image, .. } => Some(image.clone()),
                    _ => None,
                })
            });
            let Some(image) = image else {
                ctx.request_repaint();
                return;
            };
            self.screenshot = None;
            match write_screenshot_png(&path, &image) {
                Ok(()) => tracing::info!("Screenshot written to {}", path.display()),
                Err(e) => tracing::error!("Could not write screenshot: {}", e),
            }
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }

        let settled = self.calc_task.is_none() && self.busy_task.is_none();
        if (settled && started.elapsed().as_millis() > 900) || started.elapsed().as_secs() > 10 {
            if let Some(job) = self.screenshot.as_mut() {
                job.requested = true;
            }
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot);
        }
        // Keep frames coming while the capture is pending.
        ctx.request_repaint();
    }

    fn set_status(&mut self, msg: impl Into<String>) {
        self.status_message = msg.into();
        self.status_is_error = false;
    }

    fn set_error(&mut self, msg: impl Into<String>) {
        self.status_message = msg.into();
        self.status_is_error = true;
    }

    /// Title shows the project file name once the project has been saved or
    /// opened, so several windows can be told apart at a glance.
    fn refresh_window_title(&mut self, ctx: &egui::Context) {
        let title = match &self.project_path {
            Some(path) => {
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| path.display().to_string());
                format!(
                    "{}{} - Material Cut",
                    if self.project_dirty { "* " } else { "" },
                    name
                )
            }
            None => {
                if self.project_dirty {
                    "* Untitled - Material Cut".to_string()
                } else {
                    "Material Cut".to_string()
                }
            }
        };
        if title != self.window_title {
            self.window_title = title.clone();
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title));
        }
    }

    /// Adopt a finished calculation: status line, sheet selection, result.
    ///
    /// Shared by the worker thread and the synchronous export path so the two
    /// cannot drift apart in what they report.
    fn apply_calculation(&mut self, result: CalculationResult) {
        if let Some(i) = self.selected_sheet {
            if i >= result.sheets.len() {
                self.selected_sheet = None;
            }
        }
        self.set_status(format!(
            "Calculated: {} sheets ({} to order), {:.1}% waste{}",
            result.summary.sheets_needed,
            result.summary.sheets_to_order,
            result.summary.total_waste_percent,
            if result.summary.unplaced_units > 0 {
                format!(", {} pieces unplaced", result.summary.unplaced_units)
            } else {
                String::new()
            }
        ));
        self.calculation_result = Some(result);
        self.needs_recalculate = false;
        self.inputs_changed_at = None;
    }

    /// Calculate on this thread. Used by the export paths, which cannot write a
    /// file until they hold a result, and by tests.
    fn recalculate(&mut self) {
        // A calculation done here supersedes any in flight; dropping the task
        // guarantees the older answer cannot land on top of this one.
        self.calc_seq = self.calc_seq.wrapping_add(1);
        self.calc_task = None;
        self.calc_wanted = false;
        let result = calculate(&self.project);
        self.apply_calculation(result);
    }

    fn ensure_calculated(&mut self) {
        if self.needs_recalculate || self.calculation_result.is_none() {
            self.recalculate();
        }
    }

    /// Ask for a calculation - Ctrl+Enter, the Calculate button, the menu.
    ///
    /// Starts one immediately unless a run is already going, in which case the
    /// request is remembered and `tick_calculation` picks it up the moment that run
    /// finishes. Queueing rather than starting a second thread is deliberate: each
    /// run allocates the packer's working set, so overlapping runs would multiply
    /// peak memory to produce an answer that is already stale.
    fn request_recalculate(&mut self, ctx: &egui::Context) {
        self.calc_wanted = true;
        self.tick_calculation(ctx);
        ctx.request_repaint();
    }

    /// Spawn the worker. Only called when no run is in flight.
    ///
    /// The project is cloned before the spawn so the worker never reads state the
    /// UI thread can mutate underneath it. `needs_recalculate` is cleared here
    /// rather than when the result lands: that snapshot is what is being computed,
    /// so any change arriving during the run sets the flag again and is picked up
    /// after it finishes.
    fn start_calculation(&mut self, ctx: &egui::Context) {
        self.calc_seq = self.calc_seq.wrapping_add(1);
        let id = self.calc_seq;
        let snapshot = self.project.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("layout-calc".to_string())
            .spawn(move || {
                let _ = tx.send(calculate(&snapshot));
            });

        match spawned {
            Ok(_) => {
                self.calc_task = Some(CalcTask { id, rx });
                self.needs_recalculate = false;
                self.calc_wanted = false;
                self.inputs_changed_at = None;
            }
            Err(e) => {
                // Out of threads or handles. A frozen frame beats no answer, so do
                // the work here instead of leaving the user with a stale layout.
                tracing::warn!("could not start the calculation thread: {}", e);
                self.recalculate();
            }
        }
        ctx.request_repaint();
    }

    /// Collect a finished calculation, once per frame.
    fn poll_calc_task(&mut self, ctx: &egui::Context) {
        let outcome = self.calc_task.as_ref().map(|t| (t.id, t.rx.try_recv()));
        match outcome {
            Some((id, Ok(result))) => {
                self.calc_task = None;
                if id == self.calc_seq {
                    self.apply_calculation(result);
                }
                // Otherwise a synchronous run finished while this one was going;
                // that answer is newer, so this one is dropped.
            }
            Some((_, Err(std::sync::mpsc::TryRecvError::Empty))) => {
                ctx.request_repaint();
            }
            Some((_, Err(std::sync::mpsc::TryRecvError::Disconnected))) => {
                self.calc_task = None;
                // Do not retry on its own: a calculation that died will die again.
                // The panic hook has already written the details to the log, and
                // Calculate is one click away.
                self.set_error("Layout calculation failed - see the log for details");
            }
            None => {}
        }
    }

    /// Per-frame driver for the calculation: start a queued request, or start one
    /// once the inputs have settled.
    ///
    /// Runs every frame instead of at each mutation site, so a new edit control
    /// cannot forget to schedule a recalculation. At most one worker exists at a
    /// time; anything asked for during a run waits here until it finishes.
    fn tick_calculation(&mut self, ctx: &egui::Context) {
        if self.calc_task.is_some() {
            return;
        }
        // An explicit request never waits for the debounce.
        if self.calc_wanted {
            self.start_calculation(ctx);
            return;
        }
        if !self.needs_recalculate {
            return;
        }
        // With auto-calculate off, only fill in a result that does not exist yet;
        // chasing every edit is exactly what the user turned off. Without this an
        // opened project would show an empty canvas until Calculate was pressed.
        if !self.auto_calculate && self.calculation_result.is_some() {
            return;
        }
        match self.inputs_changed_at {
            Some(at) => {
                let elapsed = at.elapsed();
                if elapsed >= AUTO_CALC_DELAY {
                    self.start_calculation(ctx);
                } else {
                    // egui only repaints on input; wake it when the wait is over.
                    ctx.request_repaint_after(AUTO_CALC_DELAY - elapsed);
                }
            }
            None => self.start_calculation(ctx),
        }
    }

    /// Mark the inputs as changed: results are stale and the debounce restarts.
    fn mark_inputs_changed(&mut self) {
        self.needs_recalculate = true;
        self.inputs_changed_at = Some(std::time::Instant::now());
    }

    /// Run a slow export/print job off the UI thread. The status bar shows a
    /// spinner plus `label` until the job reports back.
    fn run_background(
        &mut self,
        label: &str,
        job: impl FnOnce() -> Result<String, String> + Send + 'static,
    ) {
        if self.busy_task.is_some() {
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(job());
        });
        self.busy_task = Some(BusyTask {
            label: label.to_string(),
            rx,
        });
    }

    /// Drain the background job channel once per frame; keeps repainting while
    /// the job runs so the spinner animates and the result lands promptly.
    fn poll_busy_task(&mut self, ctx: &egui::Context) {
        let outcome = self.busy_task.as_ref().map(|t| t.rx.try_recv());
        match outcome {
            Some(Ok(Ok(msg))) => {
                self.set_status(msg);
                self.busy_task = None;
            }
            Some(Ok(Err(e))) => {
                self.set_error(e);
                self.busy_task = None;
            }
            Some(Err(std::sync::mpsc::TryRecvError::Empty)) => {
                ctx.request_repaint();
            }
            Some(Err(std::sync::mpsc::TryRecvError::Disconnected)) => {
                self.set_error("Background task stopped unexpectedly");
                self.busy_task = None;
            }
            None => {}
        }
    }

    fn set_unit_system(&mut self, new: UnitSystem) {
        if self.project.unit_system == new {
            return;
        }
        let factor = match new {
            UnitSystem::Imperial => 1.0 / 25.4,
            UnitSystem::Metric => 25.4,
        };
        for sheet in &mut self.project.stock {
            sheet.width *= factor;
            sheet.height *= factor;
        }
        self.project.kerf *= factor;
        self.project.min_offcut_size *= factor;
        for part in &mut self.project.parts {
            part.width *= factor;
            part.height *= factor;
        }
        self.project.unit_system = new;
        self.mark_inputs_changed();
        self.project_dirty = true;
    }

    // ---------------------------------------------------------------- undo / redo

    /// Capture the project at the start of a frame that could change it.
    ///
    /// Gated on there being input at all: a redraw with no interaction cannot modify the
    /// project, so idle frames cost no clone. One snapshot is held for the whole burst
    /// rather than one per frame, which is what makes a typed number one undo step.
    fn begin_edit_frame(&mut self, ctx: &egui::Context) {
        if self.pre_edit.is_some() {
            return;
        }
        let interacting = ctx.input(|i| {
            i.pointer.any_down()
                || i.pointer.any_click()
                || i.events.iter().any(|e| {
                    matches!(
                        e,
                        egui::Event::Text(_) | egui::Event::Key { pressed: true, .. }
                    )
                })
        });
        if interacting {
            self.pre_edit = Some(self.project.clone());
        }
    }

    /// Compare against the start of the burst and record one step if the project moved.
    ///
    /// This is the only place that records history, so a new edit site cannot forget to.
    fn end_edit_frame(&mut self) {
        let changed = self
            .pre_edit
            .as_ref()
            .is_some_and(|before| before != &self.project);
        if !changed {
            return;
        }
        if let Some(before) = self.pre_edit.take() {
            self.history.record(before);
        }
        self.refresh_dirty();
    }

    /// Recompute the dirty flag from the last saved state, so undoing back to the saved
    /// project clears the title bar's asterisk instead of leaving a phantom change.
    fn refresh_dirty(&mut self) {
        self.project_dirty = match &self.saved_project {
            Some(saved) => saved != &self.project,
            // Never saved: everything in it is unsaved work.
            None => true,
        };
    }

    fn undo(&mut self) {
        let Some(previous) = self.history.undo(&self.project) else {
            return;
        };
        self.project = previous;
        // The undo must not itself be captured as a new edit.
        self.pre_edit = None;
        self.mark_inputs_changed();
        self.refresh_dirty();
    }

    fn redo(&mut self) {
        let Some(next) = self.history.redo(&self.project) else {
            return;
        };
        self.project = next;
        self.pre_edit = None;
        self.mark_inputs_changed();
        self.refresh_dirty();
    }

    // ---------------------------------------------------------------- unsaved changes

    /// Run `action` now, or hold it back until the user decides about unsaved work.
    ///
    /// Every path that replaces the in-memory project goes through here. The
    /// destructive bodies are named `*_now` and are called from nowhere else, so a new
    /// entry point has to make a deliberate choice rather than silently bypassing this.
    fn request(&mut self, action: PendingAction) {
        if self.project_dirty {
            self.pending_confirm = Some(action);
        } else {
            self.perform(action);
        }
    }

    fn perform(&mut self, action: PendingAction) {
        match action {
            PendingAction::OpenDialog => self.open_project_file_now(),
            PendingAction::OpenPath(path) => self.open_path(path),
            PendingAction::NewProject => self.open_new_project_dialog_now(),
            PendingAction::CloseProject => self.close_project_now(),
            // The close itself is sent from `update`, so the window cannot disappear
            // from under the confirmation dialog.
            PendingAction::Exit => self.exit_confirmed = true,
        }
    }

    fn close_project(&mut self) {
        // Nothing to close while the welcome page is up. The keyboard shortcut
        // still fires there, and a no-op must not rewrite the status line.
        if self.project.stock.is_empty() && self.project.parts.is_empty() {
            return;
        }
        self.request(PendingAction::CloseProject);
    }

    /// Drop the project and go back to the welcome screen.
    ///
    /// The welcome page is not a mode of its own: it is what the window shows
    /// while the project holds nothing. So closing means returning to the state
    /// the app launches in - empty project, no path, no result, no history -
    /// rather than flipping a flag that the rest of the UI would have to check.
    /// Preferences and the recent list are deliberately kept: they belong to the
    /// user, not to the project being closed.
    fn close_project_now(&mut self) {
        let name = self
            .project_path
            .as_ref()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned());
        self.project = Project::new();
        self.project_path = None;
        self.project_dirty = false;
        self.saved_project = None;
        self.calculation_result = None;
        self.selected_sheet = None;
        self.canvas_offset = egui::Vec2::ZERO;
        // Back to the preference, not to 1.0: the zoom belongs to the user,
        // and `sync_settings` would otherwise persist a 1.0 it was never asked for.
        self.canvas_zoom = self.settings.canvas_zoom;
        // A run in flight belongs to the project being closed. Bumping the
        // sequence retires its answer, so it cannot land on the welcome screen
        // and report sheets for a project that is no longer open.
        self.calc_seq = self.calc_seq.wrapping_add(1);
        self.calc_task = None;
        self.calc_wanted = false;
        self.needs_recalculate = false;
        self.inputs_changed_at = None;
        self.history.clear();
        self.pre_edit = None;
        self.new_project.open = false;
        self.set_status(match name {
            Some(name) => format!("Closed {}", name),
            None => "Project closed".to_string(),
        });
    }

    fn open_new_project_dialog(&mut self) {
        self.request(PendingAction::NewProject);
    }

    fn open_new_project_dialog_now(&mut self) {
        self.new_project = NewProjectDraft {
            open: true,
            unit: self.project.unit_system,
            ..Default::default()
        };
    }

    fn create_project_from_dialog(&mut self) {
        self.project = self.new_project.build_project();
        self.calculation_result = None;
        self.selected_sheet = None;
        self.canvas_offset = egui::Vec2::ZERO;
        self.canvas_zoom = 1.0;
        self.mark_inputs_changed();
        self.new_project.open = false;
        self.project_path = None;
        self.project_dirty = true;
        // A brand new project starts with a clean history: undoing into the previous
        // project would be a surprise, and the open/new guard already asked about it.
        self.saved_project = None;
        self.history.clear();
        self.pre_edit = None;
        self.set_status(format!(
            "New project created: {} stock sheet(s), {} cut type(s)",
            self.project.stock.len(),
            self.project.parts.len()
        ));
    }

    fn open_project_file(&mut self) {
        self.request(PendingAction::OpenDialog);
    }

    fn open_project_file_now(&mut self) {
        if let Some(path) = self
            .file_dialog()
            .add_filter("HighBlossom Glass Project", &["hgb"])
            .add_filter("Legacy RON Project", &["ron"])
            .pick_file()
        {
            self.remember_dir(&path);
            self.open_path(path);
        }
    }

    /// Open a project from disk (file dialog, recent gallery or command line).
    fn open_path(&mut self, path: PathBuf) {
        match load_project(&path) {
            Ok(loaded) => {
                self.project = loaded.project;
                self.calculation_result = None;
                self.selected_sheet = None;
                self.mark_inputs_changed();
                // A freshly opened project is the new baseline for both undo and "dirty".
                self.history.clear();
                self.pre_edit = None;
                if loaded.legacy_ron {
                    // Never overwrite the old text file: the next save asks for a new .hgb
                    self.project_path = None;
                    self.project_dirty = true;
                    self.saved_project = None;
                    self.set_status(format!(
                        "Opened legacy file {} - use Save to convert it to .hgb",
                        path.display()
                    ));
                } else {
                    self.project_path = Some(path.clone());
                    self.project_dirty = false;
                    self.saved_project = Some(self.project.clone());
                    self.remember_recent(&path);
                    self.set_status(if loaded.migrated {
                        format!(
                            "Opened {} - older file: sheet size moved to stock line S-001 with quantity 0, set the quantity in stock",
                            path.display()
                        )
                    } else {
                        format!("Opened: {}", path.display())
                    });
                }
            }
            Err(e) => self.set_error(format!("Error opening: {}", e)),
        }
    }

    /// Put a file at the top of the recent list and refresh its gallery card.
    fn remember_recent(&mut self, path: &Path) {
        crate::recent::push(&mut self.recent, path);
        crate::recent::save(&self.recent);
        self.recent_cards.remove(path);
    }

    /// Ctrl+S / Save: writes back to the current file when the project came
    /// from (or was already saved to) disk, otherwise asks where to save.
    ///
    /// Returns whether the project actually reached the disk. The unsaved-changes
    /// prompt uses this to tell "saved" from "the user cancelled Save As".
    fn save_project_file(&mut self) -> bool {
        if let Some(path) = self.project_path.clone() {
            match save_project(&self.project, self.calculation_result.as_ref(), &path) {
                Ok(()) => {
                    self.project_dirty = false;
                    self.saved_project = Some(self.project.clone());
                    self.remember_recent(&path);
                    self.set_status(format!("Saved: {}", path.display()));
                    true
                }
                Err(e) => {
                    self.set_error(format!("Error saving: {}", e));
                    false
                }
            }
        } else {
            self.save_project_file_as()
        }
    }

    fn save_project_file_as(&mut self) -> bool {
        let Some(path) = self
            .file_dialog()
            .add_filter("HighBlossom Glass Project", &["hgb"])
            .set_file_name("project.hgb")
            .save_file()
        else {
            return false;
        };
        // Always land on .hgb, whatever the dialog returned
        let is_hgb = path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case(crate::hgb::EXTENSION));
        let path = if is_hgb {
            path
        } else {
            path.with_extension(crate::hgb::EXTENSION)
        };
        self.remember_dir(&path);
        match save_project(&self.project, self.calculation_result.as_ref(), &path) {
            Ok(()) => {
                self.project_path = Some(path.clone());
                self.project_dirty = false;
                self.saved_project = Some(self.project.clone());
                self.remember_recent(&path);
                self.set_status(format!("Saved: {}", path.display()));
                true
            }
            Err(e) => {
                self.set_error(format!("Error saving: {}", e));
                false
            }
        }
    }

    // ---------------------------------------------------------------- theme

    /// The palette for the current theme. Cheap to copy, so call sites can hold
    /// it across a borrow of `self`.
    fn pal(&self) -> theme::Palette {
        self.theme.palette()
    }

    /// Mirror the live preference values into `settings`; the write to disk
    /// follows `SETTINGS_SAVE_DELAY` later. Comparing here rather than at
    /// every mutation site means a new control cannot forget to persist
    /// itself, and the delay turns a zoom gesture into one write instead of
    /// one per frame.
    fn sync_settings(&mut self) {
        let s = &mut self.settings;
        if s.theme != self.theme
            || s.auto_calculate != self.auto_calculate
            || (s.canvas_zoom - self.canvas_zoom).abs() > f32::EPSILON
        {
            s.theme = self.theme;
            s.auto_calculate = self.auto_calculate;
            s.canvas_zoom = self.canvas_zoom;
            self.settings_changed_at = Some(std::time::Instant::now());
        }
        if let Some(at) = self.settings_changed_at {
            if at.elapsed() >= SETTINGS_SAVE_DELAY {
                crate::settings::save(&self.settings);
                self.settings_changed_at = None;
            }
        }
    }

    /// A file dialog that starts where the user last worked beats whatever
    /// the OS picks as a default; `last_dir` is the persisted memory of that.
    fn file_dialog(&self) -> rfd::FileDialog {
        let dialog = rfd::FileDialog::new();
        match &self.settings.last_dir {
            Some(dir) => dialog.set_directory(dir),
            None => dialog,
        }
    }

    /// Record the folder a chosen file came from, so the next dialog opens
    /// there instead of the OS default.
    fn remember_dir(&mut self, path: &Path) {
        if let Some(dir) = path.parent() {
            if self.settings.last_dir.as_deref() != Some(dir) {
                self.settings.last_dir = Some(dir.to_path_buf());
                self.settings_changed_at = Some(std::time::Instant::now());
            }
        }
    }

    fn apply_theme(&self, ctx: &egui::Context) {
        ctx.set_style(theme::style(self.theme));
    }

    fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        // While a dialog is up it owns the keyboard: only Esc reaches through,
        // so Ctrl+O can't spawn a file picker behind the New Project window.
        if self.new_project.open || self.show_settings || self.pending_confirm.is_some() {
            let esc = ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
            if esc {
                self.new_project.open = false;
                self.show_settings = false;
                // Escape on the unsaved-changes prompt means "cancel", never "discard".
                self.pending_confirm = None;
            }
            return;
        }
        let (n, o, w, s, p, enter, esc, undo, redo, zoom_in, zoom_out, zoom_fit) =
            ctx.input_mut(|i| {
                let cmd = egui::Modifiers::COMMAND;
                let cmd_shift = cmd | egui::Modifiers::SHIFT;
                let key = |k| egui::KeyboardShortcut::new(cmd, k);
                (
                    i.consume_shortcut(&key(egui::Key::N)),
                    i.consume_shortcut(&key(egui::Key::O)),
                    i.consume_shortcut(&key(egui::Key::W)),
                    i.consume_shortcut(&key(egui::Key::S)),
                    i.consume_shortcut(&key(egui::Key::P)),
                    i.consume_shortcut(&key(egui::Key::Enter)),
                    i.consume_key(egui::Modifiers::NONE, egui::Key::Escape),
                    i.consume_shortcut(&key(egui::Key::Z)),
                    // Ctrl+Shift+Z is the habit on Windows; Ctrl+Y is the older one.
                    i.consume_shortcut(&egui::KeyboardShortcut::new(cmd_shift, egui::Key::Z))
                        || i.consume_shortcut(&key(egui::Key::Y)),
                    // Zoom, so the canvas is usable without the mouse. Ctrl+= is
                    // what the browser habit expects; Ctrl+Plus needs Shift, which
                    // egui would report as a different modifier set.
                    i.consume_shortcut(&key(egui::Key::Equals)),
                    i.consume_shortcut(&key(egui::Key::Minus)),
                    i.consume_shortcut(&key(egui::Key::Num0)),
                )
            });
        if zoom_in {
            self.canvas_zoom = (self.canvas_zoom * 1.25)
                .clamp(crate::settings::ZOOM_MIN, crate::settings::ZOOM_MAX);
        }
        if zoom_out {
            self.canvas_zoom = (self.canvas_zoom / 1.25)
                .clamp(crate::settings::ZOOM_MIN, crate::settings::ZOOM_MAX);
        }
        if zoom_fit {
            self.canvas_zoom = 1.0;
            self.canvas_offset = egui::Vec2::ZERO;
        }
        if undo {
            self.undo();
        }
        if redo {
            self.redo();
        }
        if n {
            self.open_new_project_dialog();
        }
        if o {
            self.open_project_file();
        }
        if w {
            self.close_project();
        }
        if s {
            self.save_project_file();
        }
        if p {
            self.print_report();
        }
        if enter {
            self.request_recalculate(ctx);
        }
        if esc {
            self.new_project.open = false;
            self.show_settings = false;
        }
    }

    // ---------------------------------------------------------------- brand mark

    fn diamond_pts(center: egui::Pos2, half: f32, corner: f32) -> Vec<egui::Pos2> {
        let dirs = [
            egui::vec2(0.0, -1.0),
            egui::vec2(1.0, 0.0),
            egui::vec2(0.0, 1.0),
            egui::vec2(-1.0, 0.0),
        ];
        let inset = corner * std::f32::consts::SQRT_2;
        let mut pts = Vec::with_capacity(20);
        for u in dirs {
            let c = center + u * half - u * inset;
            let base = u.y.atan2(u.x);
            for s in 0..=4 {
                let a = base - std::f32::consts::FRAC_PI_4
                    + (s as f32 / 4.0) * std::f32::consts::FRAC_PI_2;
                pts.push(c + egui::vec2(a.cos(), a.sin()) * corner);
            }
        }
        pts
    }

    fn stroke_closed(painter: &egui::Painter, pts: &[egui::Pos2], stroke: egui::Stroke) {
        for i in 0..pts.len() {
            painter.line_segment([pts[i], pts[(i + 1) % pts.len()]], stroke);
        }
    }

    /// The HighBlossom mark: silver diamond behind, crimson in front.
    ///
    /// `front` is passed in because the mark is brand furniture, not UI chrome: on
    /// ink the deep crimson reads as almost black, so the dark theme uses the
    /// bright variant. This is the one place a colour is chosen by eye rather than
    /// by role, which is why it is the only signature that takes one.
    fn brand_mark(painter: &egui::Painter, center: egui::Pos2, half: f32, front: egui::Color32) {
        let off = half * 0.26;
        let corner = half * 0.17;
        let sw = (half * 0.10).max(1.2);
        Self::stroke_closed(
            painter,
            &Self::diamond_pts(center - egui::vec2(off, 0.0), half, corner),
            egui::Stroke::new(sw, theme::brand::SILVER),
        );
        Self::stroke_closed(
            painter,
            &Self::diamond_pts(center + egui::vec2(off, 0.0), half, corner),
            egui::Stroke::new(sw, front),
        );
    }
}

/// `egui::DragValue` shows a resize cursor on hover, which reads as a splitter
/// rather than an editable number. Show the normal arrow instead; egui still
/// shows the resize cursor while the value is actually being dragged.
fn drag_value(ui: &mut egui::Ui, widget: egui::DragValue<'_>) -> egui::Response {
    let response = ui.add(widget);
    if response.dragged() {
        response
    } else {
        response.on_hover_cursor(egui::CursorIcon::Default)
    }
}

/// Draw a primary action: accent-filled, with real hover, pressed and focus states.
///
/// `egui::Button::fill` is *static* - it overrides the state visuals outright, so
/// every accent button in this app looked identical whether the pointer was over
/// it, pressing it, or nowhere near it. Scoping the widget visuals instead lets
/// egui's own state machine drive the fill, which is also what gives keyboard
/// focus a visible ring. The label colour has to be set per state too, otherwise
/// it stays dark-on-crimson.
fn primary_button<R>(
    ui: &mut egui::Ui,
    pal: theme::Palette,
    add: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    ui.scope(|ui| {
        let on_accent = egui::Stroke::new(1.0_f32, pal.text_on_accent);
        let w = &mut ui.visuals_mut().widgets;

        w.inactive.bg_fill = pal.accent_fill;
        w.inactive.weak_bg_fill = pal.accent_fill;
        w.inactive.bg_stroke = egui::Stroke::NONE;
        w.inactive.fg_stroke = on_accent;

        w.hovered.bg_fill = pal.accent_hover;
        w.hovered.weak_bg_fill = pal.accent_hover;
        w.hovered.bg_stroke = egui::Stroke::NONE;
        w.hovered.fg_stroke = on_accent;

        w.active.bg_fill = pal.accent_pressed;
        w.active.weak_bg_fill = pal.accent_pressed;
        // `active` covers pressed *and* focused, so the ring doubles as focus.
        w.active.bg_stroke = egui::Stroke::new(2.0_f32, pal.text_on_accent);
        w.active.fg_stroke = on_accent;

        add(ui)
    })
    .inner
}

/// One segment of a segmented control.
///
/// `selectable_label` paints *nothing* at rest unless it is the selected option,
/// so the unselected choices ("in", "Smallest first", "Light") rendered as plain
/// text and read as labels rather than controls. Here every segment is a button
/// with a resting fill and border, and the selected one is accent-filled - the
/// same idiom as the primary action, at a smaller size.
fn segment(
    ui: &mut egui::Ui,
    pal: theme::Palette,
    label: &str,
    selected: bool,
    rounding: egui::Rounding,
) -> egui::Response {
    ui.scope(|ui| {
        let w = &mut ui.visuals_mut().widgets;
        if selected {
            let on_accent = egui::Stroke::new(1.0_f32, pal.text_on_accent);
            // `Button` paints `weak_bg_fill`, not `bg_fill`; setting only the
            // latter leaves the selected segment looking like a plain label.
            w.inactive.bg_fill = pal.accent_fill;
            w.inactive.weak_bg_fill = pal.accent_fill;
            w.inactive.bg_stroke = egui::Stroke::NONE;
            w.inactive.fg_stroke = on_accent;
            w.hovered.bg_fill = pal.accent_hover;
            w.hovered.weak_bg_fill = pal.accent_hover;
            w.hovered.bg_stroke = egui::Stroke::NONE;
            w.hovered.fg_stroke = on_accent;
            w.active.bg_fill = pal.accent_pressed;
            w.active.weak_bg_fill = pal.accent_pressed;
            w.active.fg_stroke = on_accent;
        } else {
            w.inactive.bg_fill = pal.surface_raised;
            w.inactive.weak_bg_fill = pal.surface_raised;
            w.inactive.bg_stroke = egui::Stroke::new(1.0_f32, pal.border);
            w.inactive.fg_stroke = egui::Stroke::new(1.0_f32, pal.text_weak);
            w.hovered.bg_fill = pal.surface_hover;
            w.hovered.weak_bg_fill = pal.surface_hover;
            w.hovered.bg_stroke = egui::Stroke::new(1.0_f32, pal.border_strong);
            w.hovered.fg_stroke = egui::Stroke::new(1.0_f32, pal.text);
            w.active.bg_fill = pal.surface_pressed;
            w.active.weak_bg_fill = pal.surface_pressed;
            w.active.fg_stroke = egui::Stroke::new(1.0_f32, pal.text);
            // Focus ring only; a filled active state would look selected.
            w.active.bg_stroke = egui::Stroke::new(2.0_f32, pal.accent_text);
        }
        ui.add(
            egui::Button::new(egui::RichText::new(label).size(theme::text::SMALL))
                .rounding(rounding)
                .min_size(egui::vec2(0.0, theme::INTERACT_HEIGHT)),
        )
    })
    .inner
}

/// A row of mutually exclusive segments. Returns the newly picked value, or
/// `None` when the click was on the current value (so callers do not mark the
/// project dirty for a no-op).
fn segmented<T: Copy + PartialEq>(
    ui: &mut egui::Ui,
    pal: theme::Palette,
    current: T,
    options: &[(T, &str)],
) -> Option<T> {
    let mut picked = None;
    // A horizontal row nested in a right-to-left parent inherits that direction,
    // so the segments render in reverse ("in mm" instead of "mm in"). Iterate in
    // reverse there. `ui.horizontal` rather than `with_layout`, because a child
    // created with an explicit layout claims the whole remaining row and the
    // "Units" label after it disappears.
    let rtl = ui.layout().main_dir() == egui::Direction::RightToLeft;
    let order: Vec<usize> = if rtl {
        (0..options.len()).rev().collect()
    } else {
        (0..options.len()).collect()
    };
    ui.horizontal(|ui| {
        // Segments butt together: 1px of spacing, and only the outer corners of
        // the group are rounded, so it reads as one control rather than N buttons.
        ui.spacing_mut().item_spacing.x = 1.0;
        let last = options.len().saturating_sub(1);
        for i in order {
            let (value, label) = options[i];
            let selected = value == current;
            let r = theme::radius::DEFAULT;
            let rounding = egui::Rounding {
                nw: if i == 0 { r } else { 0.0 },
                sw: if i == 0 { r } else { 0.0 },
                ne: if i == last { r } else { 0.0 },
                se: if i == last { r } else { 0.0 },
            };
            if segment(ui, pal, label, selected, rounding).clicked() && !selected {
                picked = Some(value);
            }
        }
    });
    picked
}

// ---------------------------------------------------------------- frame

impl eframe::App for MaterialCutApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // The window X and Alt+F4 arrive as a close request. Refuse it while there is
        // unsaved work and ask instead; `exit_confirmed` lets the retry through.
        if self.project_dirty
            && !self.exit_confirmed
            && ctx.input(|i| i.viewport().close_requested())
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.pending_confirm = Some(PendingAction::Exit);
        }
        if self.exit_confirmed {
            // Flush preferences now rather than waiting out the debounce:
            // after this frame there is no later frame to write them in.
            crate::settings::save(&self.settings);
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }

        if let Some(path) = self.pending_open.take() {
            self.open_path(path);
        }
        self.tick_screenshot(ctx);
        // Must run before any panel can mutate the project.
        self.begin_edit_frame(ctx);
        self.apply_theme(ctx);
        self.refresh_window_title(ctx);
        self.handle_shortcuts(ctx);
        self.poll_busy_task(ctx);
        self.poll_calc_task(ctx);
        self.tick_calculation(ctx);

        // The cover page owns the whole window while there is nothing to set
        // up; the same flag hides the setup panel and swaps the status line.
        let welcome = self.project.stock.is_empty() && self.project.parts.is_empty();

        // ---- Branded header ----
        egui::TopBottomPanel::top("header_bar")
            .frame(
                egui::Frame::none()
                    .fill(self.pal().surface_sunken)
                    .inner_margin(egui::Margin::symmetric(
                        theme::space::PANEL_MARGIN_X,
                        theme::space::PANEL_MARGIN_Y,
                    )),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    let (mark, _) =
                        ui.allocate_exact_size(egui::vec2(30.0, 30.0), egui::Sense::hover());
                    let front = match self.theme {
                        ThemeMode::Dark => theme::brand::CRIMSON_BRIGHT,
                        ThemeMode::Light => theme::brand::CRIMSON,
                    };
                    Self::brand_mark(ui.painter(), mark.center(), 13.0, front);
                    ui.vertical(|ui| {
                        ui.label(
                            egui::RichText::new("HIGH BLOSSOM GLASS")
                                .strong()
                                .size(theme::text::SUBHEAD)
                                .color(ui.visuals().text_color()),
                        );
                        ui.label(
                            egui::RichText::new("Material Cut - Glass Cutting Optimizer")
                                .weak()
                                .size(theme::text::CAPTION),
                        );
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let theme_label = format!("Theme: {}", self.theme.label());
                        if ui.button(theme_label).clicked() {
                            self.theme = self.theme.toggle();
                        }
                        if ui.button("Preferences").clicked() {
                            self.show_settings = true;
                        }
                        ui.separator();
                        if ui
                            .button("Save")
                            .on_hover_text("Save project (Ctrl+S)")
                            .clicked()
                        {
                            self.save_project_file();
                        }
                        if ui.button("Open").on_hover_text("Ctrl+O").clicked() {
                            self.open_project_file();
                        }
                        let pal = self.pal();
                        let new_btn = primary_button(ui, pal, |ui| {
                            ui.add(
                                egui::Button::new(egui::RichText::new("New Project").strong())
                                    .rounding(theme::radius::DEFAULT),
                            )
                        });
                        if new_btn
                            .on_hover_text("Start a fresh project (Ctrl+N)")
                            .clicked()
                        {
                            self.open_new_project_dialog();
                        }
                    });
                });
            });

        // ---- Menu bar ----
        egui::TopBottomPanel::top("menu_bar").show(ctx, |ui| {
            egui::menu::bar(ui, |ui| {
                ui.menu_button("File", |ui| {
                    if ui.button("New Project...").clicked() {
                        self.open_new_project_dialog();
                        ui.close_menu();
                    }
                    if ui.button("Open Project...").clicked() {
                        self.open_project_file();
                        ui.close_menu();
                    }
                    if ui.button("Save Project").clicked() {
                        self.save_project_file();
                        ui.close_menu();
                    }
                    if ui.button("Save Project As...").clicked() {
                        self.save_project_file_as();
                        ui.close_menu();
                    }
                    ui.separator();
                    // Greyed out on the welcome page: there is no project to close.
                    let close = ui.add_enabled(
                        !welcome,
                        egui::Button::new("Close Project").shortcut_text("Ctrl+W"),
                    );
                    if close.clicked() {
                        self.close_project();
                        ui.close_menu();
                    }
                    ui.separator();
                    if ui.button("Print Report... (Ctrl+P)").clicked() {
                        self.print_report();
                        ui.close_menu();
                    }
                    ui.separator();
                    if ui.button("Exit").clicked() {
                        self.request(PendingAction::Exit);
                        ui.close_menu();
                    }
                });
                ui.menu_button("Edit", |ui| {
                    let undo = ui.add_enabled(
                        self.history.can_undo(),
                        egui::Button::new("Undo").shortcut_text("Ctrl+Z"),
                    );
                    if undo.clicked() {
                        self.undo();
                        ui.close_menu();
                    }
                    let redo = ui.add_enabled(
                        self.history.can_redo(),
                        egui::Button::new("Redo").shortcut_text("Ctrl+Shift+Z"),
                    );
                    if redo.clicked() {
                        self.redo();
                        ui.close_menu();
                    }
                });
                ui.menu_button("Project", |ui| {
                    if ui.button("Calculate Now (Ctrl+Enter)").clicked() {
                        self.request_recalculate(ui.ctx());
                        ui.close_menu();
                    }
                    ui.checkbox(&mut self.auto_calculate, "Auto-calculate");
                });
                ui.menu_button("Export", |ui| {
                    if ui.button("Cut List (CSV)...").clicked() {
                        self.export_csv();
                        ui.close_menu();
                    }
                    if ui.button("Stock Summary (CSV)...").clicked() {
                        self.export_stock_csv();
                        ui.close_menu();
                    }
                    if ui.button("Layout (SVG)...").clicked() {
                        self.export_svg();
                        ui.close_menu();
                    }
                    if ui.button("Report (HTML)...").clicked() {
                        self.export_html();
                        ui.close_menu();
                    }
                    ui.separator();
                    if ui.button("Report (PDF)...").clicked() {
                        self.export_pdf();
                        ui.close_menu();
                    }
                    if ui.button("Workbook (Excel .xlsx)...").clicked() {
                        self.export_excel();
                        ui.close_menu();
                    }
                    ui.separator();
                    if ui.button("Print Report...").clicked() {
                        self.print_report();
                        ui.close_menu();
                    }
                });
                ui.menu_button("Settings", |ui| {
                    if ui.button("Preferences...").clicked() {
                        self.show_settings = true;
                        ui.close_menu();
                    }
                });
                ui.menu_button("Help", |ui| {
                    if ui.button("About").clicked() {
                        self.set_status(format!(
                            "HighBlossom Pty Ltd - Material Cut v{}",
                            env!("CARGO_PKG_VERSION")
                        ));
                        ui.close_menu();
                    }
                });
            });
        });

        // ---- Status bar ----
        egui::TopBottomPanel::bottom("status_bar")
            .frame(
                egui::Frame::none()
                    .fill(self.pal().surface_sunken)
                    .inner_margin(egui::Margin::symmetric(
                        theme::space::PANEL_MARGIN_X,
                        theme::space::PANEL_MARGIN_Y,
                    )),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    if let Some(task) = &self.busy_task {
                        ui.spinner();
                        ui.label(
                            egui::RichText::new(&task.label)
                                .size(theme::text::SMALL)
                                .weak(),
                        );
                    } else if self.calc_task.is_some() {
                        ui.spinner();
                        ui.label(
                            egui::RichText::new("Calculating layout...")
                                .size(theme::text::SMALL)
                                .weak(),
                        );
                    } else {
                        // On the cover page a zeroed "Calculated: 0 sheets" is
                        // true but useless; the greeting says what to do next.
                        // Errors still win: a failed open on an empty project
                        // must not hide behind the welcome text.
                        let text = if welcome && !self.status_is_error {
                            WELCOME_STATUS
                        } else {
                            &self.status_message
                        };
                        let msg = egui::RichText::new(text).size(theme::text::SMALL);
                        if self.status_is_error {
                            ui.colored_label(self.pal().danger, msg);
                        } else {
                            ui.label(msg);
                        }
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let weak = self.pal().text_weak;
                        // `wrap(false)` is load-bearing: a right-to-left layout
                        // reports almost no remaining width to each label, so an
                        // auto-wrapping label collapses to a clipped sliver and
                        // disappears. This is why these readouts were invisible.
                        for text in [
                            format!("Unit: {}", self.project.unit_system.label()),
                            format!("Stock lines: {}", self.project.stock.len()),
                            format!("Parts: {}", self.project.parts.len()),
                        ] {
                            ui.separator();
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(text)
                                        .color(weak)
                                        .size(theme::text::SMALL),
                                )
                                .wrap(false),
                            );
                        }
                    });
                });
            });

        // The welcome screen owns the whole window: while there is nothing to
        // set up, an empty setup form beside the cover page only contradicts
        // it ("add at least one stock sheet" next to a screen offering "new
        // project"). The panel appears the moment the project holds anything.
        if !welcome {
            egui::SidePanel::left("inputs_panel")
                .exact_width(430.0)
                .resizable(true)
                .show(ctx, |ui| self.render_inputs_panel(ui));
        }

        egui::CentralPanel::default().show(ctx, |ui| {
            if welcome {
                self.render_welcome(ui);
            } else {
                self.render_results_panel(ui);
            }
        });

        // New Project dialog. Only the title-bar X writes `window_open`;
        // Create/Cancel set `new_project.open = false` inside and it now sticks.
        if self.new_project.open {
            let mut window_open = true;
            egui::Window::new("New Project")
                .open(&mut window_open)
                .collapsible(false)
                .resizable(true)
                .min_width(560.0)
                .default_width(640.0)
                .show(ctx, |ui| self.render_new_project_dialog(ui));
            if !window_open {
                self.new_project.open = false;
            }
        }

        if self.show_settings {
            let mut window_open = true;
            egui::Window::new("Preferences")
                .open(&mut window_open)
                .collapsible(false)
                .resizable(false)
                .default_width(360.0)
                .show(ctx, |ui| self.render_settings_panel(ui));
            if !window_open {
                self.show_settings = false;
            }
        }

        // Last, so it sits above anything it was opened from.
        self.render_confirm_discard(ctx);

        // ...and this after everything that could have changed the project.
        self.end_edit_frame();
        self.sync_settings();
    }
}

// ---------------------------------------------------------------- unsaved changes

impl MaterialCutApp {
    /// Modal shown when an action would discard unsaved work.
    ///
    /// Three outcomes only: save first, throw the changes away, or go back. There is
    /// deliberately no title-bar close button - a click outside this question should
    /// not be read as an answer.
    fn render_confirm_discard(&mut self, ctx: &egui::Context) {
        let Some(action) = self.pending_confirm.clone() else {
            return;
        };

        let name = self
            .project_path
            .as_ref()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "This project".to_string());
        let can_save_in_place = self.project_path.is_some();

        let mut choice: Option<ConfirmChoice> = None;

        egui::Window::new("Unsaved changes")
            .collapsible(false)
            .resizable(false)
            .default_width(430.0)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .show(ctx, |ui| {
                ui.label(format!("{} has unsaved changes.", name));
                ui.add_space(theme::space::TIGHT);
                ui.label(
                    egui::RichText::new(match action {
                        PendingAction::Exit => "Save them before closing?",
                        PendingAction::CloseProject => "Save them before closing the project?",
                        _ => "Save them before opening something else?",
                    })
                    .weak(),
                );
                ui.add_space(theme::space::GROUP);
                ui.horizontal(|ui| {
                    let save_label = if can_save_in_place {
                        "Save and continue"
                    } else {
                        "Save as..."
                    };
                    let pal = self.pal();
                    let save = primary_button(ui, pal, |ui| {
                        ui.add(egui::Button::new(egui::RichText::new(save_label).strong()))
                    });
                    if save.clicked() {
                        choice = Some(ConfirmChoice::Save);
                    }
                    if ui.button("Discard changes").clicked() {
                        choice = Some(ConfirmChoice::Discard);
                    }
                    if ui.button("Cancel").clicked() {
                        choice = Some(ConfirmChoice::Cancel);
                    }
                });
            });

        match choice {
            // Only continue once the bytes are actually on disk. A cancelled Save As
            // leaves the question open rather than silently discarding the work.
            Some(ConfirmChoice::Save) => {
                if self.save_project_file() {
                    self.pending_confirm = None;
                    self.perform(action);
                }
            }
            Some(ConfirmChoice::Discard) => {
                tracing::info!("Unsaved changes discarded on user request");
                self.project_dirty = false;
                self.pending_confirm = None;
                self.perform(action);
            }
            Some(ConfirmChoice::Cancel) => self.pending_confirm = None,
            None => {}
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ConfirmChoice {
    Save,
    Discard,
    Cancel,
}

// ---------------------------------------------------------------- welcome

impl MaterialCutApp {
    fn render_welcome(&mut self, ui: &mut egui::Ui) {
        // The page owns the whole window, so its content sits in a centred
        // column of capped width: without the cap a wide window stretches one
        // line of prose and the gallery row edge to edge, which reads as an
        // accident of window size rather than as a designed page.
        //
        // Centred vertically when it fits and scrolling when it does not - at
        // the minimum window size the cover plus the gallery is taller than
        // the panel, and clipped cards read as a bug rather than as "scroll".
        // The lead space comes from the content height measured last frame; a
        // one-frame lag on a page this quiet is invisible.
        let visible_h = ui.available_height();
        let lead = ((visible_h - self.welcome_content_h) / 2.0).max(theme::space::SECTION);
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            // The centring lead leaves a hair of nominal overflow at heights
            // where the page almost fits, which painted a full-height bar
            // down the cover's right edge. Wheel and trackpad still scroll
            // the page; a bar adds nothing to a cover page.
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
            .show(ui, |ui| {
                // `vertical_centered` centres the column itself, not just its
                // contents: the scroll region lays items out left-aligned, so
                // without it a wide window parks the whole page against the
                // left edge and leaves the right half of the glass empty.
                ui.vertical_centered(|ui| {
                    let col_w = ui.available_width().min(WELCOME_COLUMN_W);
                    let body = ui.allocate_ui_with_layout(
                        egui::vec2(col_w, ui.available_height()),
                        egui::Layout::top_down(egui::Align::Center),
                        |ui| self.render_welcome_body(ui, lead),
                    );
                    // The body's rect includes the lead space added to centre
                    // it; subtracting that back out stops the measurement
                    // feeding into itself and drifting off frame after frame.
                    self.welcome_content_h = (body.response.rect.height() - lead).max(0.0);
                });
            });
    }

    fn render_welcome_body(&mut self, ui: &mut egui::Ui, lead: f32) {
        ui.add_space(lead);
        let (mark, _) = ui.allocate_exact_size(egui::vec2(120.0, 120.0), egui::Sense::hover());
        let front = match self.theme {
            ThemeMode::Dark => theme::brand::CRIMSON_BRIGHT,
            ThemeMode::Light => theme::brand::CRIMSON,
        };
        Self::brand_mark(ui.painter(), mark.center(), 46.0, front);
        ui.add_space(theme::space::GROUP);
        ui.label(
            egui::RichText::new("HIGH BLOSSOM GLASS")
                .strong()
                .size(theme::text::TITLE),
        );
        ui.add_space(theme::space::TIGHT);
        ui.label(
            egui::RichText::new("Material Cut - Glass Cutting Optimizer")
                .weak()
                .size(theme::text::BODY),
        );
        ui.add_space(theme::space::SNUG);
        ui.label(
            egui::RichText::new(
                "Define your stock sheets, cutting settings and required cuts to optimize a layout.",
            )
            .weak()
            .size(theme::text::SMALL),
        );
        ui.add_space(theme::space::SECTION);
        // Centred by hand, like the step cards and the gallery row below: a
        // horizontal child reports the column width rather than its content
        // width to the centre-aligning layout, so a plain row parks against
        // the left edge. Both buttons carry fixed widths, which makes the
        // pair's width known without laying it out - and keeps the indent
        // from drifting when a label changes, which is what the old
        // half-available-width space got wrong.
        let row_w = WELCOME_BTN_PRIMARY_W + WELCOME_BTN_SECOND_W + ui.spacing().item_spacing.x;
        ui.horizontal(|ui| {
            let avail = ui.available_width();
            if avail > row_w {
                ui.add_space((avail - row_w) / 2.0);
            }
            let pal = self.pal();
            let btn = primary_button(ui, pal, |ui| {
                ui.add(
                    egui::Button::new(
                        egui::RichText::new("New Project")
                            .size(theme::text::SUBHEAD)
                            .strong(),
                    )
                    .rounding(theme::radius::CARD)
                    .min_size(egui::vec2(WELCOME_BTN_PRIMARY_W, 42.0)),
                )
            });
            if btn.clicked() {
                self.open_new_project_dialog();
            }
            if ui
                .add(
                    egui::Button::new("Open project...")
                        .min_size(egui::vec2(WELCOME_BTN_SECOND_W, 42.0)),
                )
                .on_hover_text("Open an existing .hgb project (Ctrl+O)")
                .clicked()
            {
                self.open_project_file();
            }
        });
        ui.add_space(theme::space::SECTION);
        ui.horizontal_wrapped(|ui| {
            const CARD_W: f32 = 172.0;
            const CARD_PAD: f32 = 10.0;
            let gap = ui.spacing().item_spacing.x;
            let total = 3.0 * (CARD_W + 2.0 * CARD_PAD) + 2.0 * gap;
            let avail = ui.available_width();
            // Indenting a row that does not fit is what clipped the third card.
            let indent = if avail >= total {
                (avail - total) / 2.0
            } else {
                0.0
            };
            ui.add_space(indent);
            for (n, t, d) in [
                ("1", "Define stock", "Sheet sizes and quantities on hand"),
                ("2", "Add cuts", "Labels, sizes and quantities"),
                ("3", "Calculate", "Review layout, waste and orders"),
            ] {
                egui::Frame::none()
                    .fill(ui.visuals().window_fill)
                    .rounding(theme::radius::DEFAULT)
                    .stroke(ui.visuals().widgets.noninteractive.bg_stroke)
                    .inner_margin(egui::Margin::same(CARD_PAD))
                    .show(ui, |ui| {
                        // An explicit fixed-size, top-down child: `set_width`
                        // alone let a long description widen its own card, so the
                        // three came out different widths and the last one ran off
                        // the panel.
                        ui.allocate_ui_with_layout(
                            egui::vec2(CARD_W, 58.0),
                            egui::Layout::top_down(egui::Align::Min),
                            |ui| {
                                // A fixed max alone let a short description
                                // shrink its own card: the child's used width
                                // is its content's, so the three cards came
                                // out ragged and the row off-centre. Pin the
                                // min as well.
                                ui.set_min_width(CARD_W);
                                ui.horizontal(|ui| {
                                    Self::step_badge(ui, n);
                                    ui.strong(t);
                                });
                                ui.add(
                                    egui::Label::new(
                                        egui::RichText::new(d).weak().size(theme::text::CAPTION),
                                    )
                                    .wrap(true),
                                );
                            },
                        );
                    });
            }
        });
        self.render_recent_gallery(ui);
        ui.add_space(theme::space::SECTION);
    }

    /// Thumbnail cards for recently used projects. Cards load lazily, once per file.
    fn render_recent_gallery(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        for path in self.recent.clone() {
            self.recent_cards.entry(path.clone()).or_insert_with(|| {
                let preview = load_preview(&path).ok()?;
                let texture = preview
                    .thumbnail_png
                    .as_deref()
                    .and_then(|png| crate::hgb::decode_png(png).ok())
                    .map(|(w, h, px)| {
                        let img =
                            egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &px);
                        ctx.load_texture(
                            format!("recent:{}", path.display()),
                            img,
                            egui::TextureOptions::LINEAR,
                        )
                    });
                Some(RecentCard {
                    texture,
                    meta: preview.meta,
                })
            });
        }
        if !self
            .recent
            .iter()
            .any(|p| matches!(self.recent_cards.get(p), Some(Some(_))))
        {
            return;
        }

        ui.add_space(theme::space::SECTION);
        ui.label(
            egui::RichText::new("Recent projects")
                .strong()
                .size(theme::text::BODY),
        );
        ui.add_space(theme::space::SNUG);
        let pal = self.pal();
        let visible: Vec<PathBuf> = self
            .recent
            .iter()
            .filter(|p| matches!(self.recent_cards.get(*p), Some(Some(_))))
            .cloned()
            .collect();
        // The heading is centred by the enclosing layout but this row is a
        // full-width child, so it starts at the left margin and the two do not
        // line up. Same indent trick as the three step cards above: centre the
        // row only when it actually fits, never indent it off the panel.
        let gap = ui.spacing().item_spacing.x;
        let row_w = visible.len() as f32 * (RECENT_CARD_W + 2.0 * RECENT_CARD_PAD)
            + (visible.len() as f32 - 1.0).max(0.0) * gap;
        let avail = ui.available_width();
        let indent = if avail >= row_w {
            (avail - row_w) / 2.0
        } else {
            0.0
        };
        let mut to_open: Option<PathBuf> = None;
        ui.horizontal_wrapped(|ui| {
            ui.add_space(indent);
            for path in &visible {
                let Some(Some(card)) = self.recent_cards.get(path) else {
                    continue;
                };
                let name = path
                    .file_stem()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| path.display().to_string());
                let resp = egui::Frame::none()
                    .fill(pal.surface_raised)
                    .rounding(theme::radius::CARD)
                    .stroke(egui::Stroke::new(1.0_f32, pal.border))
                    .inner_margin(egui::Margin::same(RECENT_CARD_PAD))
                    .show(ui, |ui| {
                        ui.set_width(RECENT_CARD_W);
                        // `Frame` gives its content the *parent's* layout, and the
                        // parent here is a horizontal row. Without this the name,
                        // the stats and the date all tried to share one line and
                        // ran out through the card border.
                        ui.vertical(|ui| {
                            ui.set_width(RECENT_CARD_W);
                            let size = egui::vec2(RECENT_CARD_W, 132.0);
                            match &card.texture {
                                Some(tex) => {
                                    ui.add(egui::Image::new(egui::load::SizedTexture::new(
                                        tex.id(),
                                        size,
                                    )));
                                }
                                None => {
                                    ui.allocate_exact_size(size, egui::Sense::hover());
                                }
                            }
                            ui.add_space(theme::space::TIGHT);
                            ui.strong(name);
                            // Two short lines instead of one long one. The long
                            // line wrapped to two lines on some cards and one on
                            // others, which left the row ragged and pushed the
                            // date out of the card frame entirely.
                            let facts = format!(
                                "{} stock \u{00b7} {} cuts \u{00b7} {} sheets",
                                card.meta.stock_lines, card.meta.part_types, card.meta.sheets
                            );
                            ui.label(egui::RichText::new(facts).weak().size(theme::text::CAPTION));
                            let stamp = card.meta.saved_at.format("%Y-%m-%d").to_string();
                            let sub = match card.meta.waste_percent {
                                Some(w) => format!("{:.1}% waste \u{00b7} {}", w, stamp),
                                None => stamp,
                            };
                            ui.label(egui::RichText::new(sub).weak().size(theme::text::CAPTION));
                        });
                    })
                    .response
                    .interact(egui::Sense::click())
                    .on_hover_text(path.display().to_string())
                    .on_hover_cursor(egui::CursorIcon::PointingHand);
                if resp.clicked() {
                    to_open = Some(path.clone());
                }
            }
        });
        if let Some(p) = to_open {
            self.request(PendingAction::OpenPath(p));
        }
    }
}

// ---------------------------------------------------------------- setup panel

impl MaterialCutApp {
    fn render_inputs_panel(&mut self, ui: &mut egui::Ui) {
        // Primary action pinned to the bottom, never scrolls away
        egui::TopBottomPanel::bottom("calculate_bar")
            .frame(
                egui::Frame::none()
                    .fill(ui.visuals().panel_fill)
                    .inner_margin(egui::Margin::symmetric(
                        theme::space::PANEL_MARGIN_X,
                        theme::space::PANEL_MARGIN_Y,
                    )),
            )
            .show_inside(ui, |ui| {
                ui.separator();
                ui.horizontal(|ui| {
                    let w = (ui.available_width() - 64.0).max(120.0);
                    let pal = self.pal();
                    let clicked = primary_button(ui, pal, |ui| {
                        ui.add_sized(
                            [w, 32.0],
                            egui::Button::new(egui::RichText::new("Calculate").strong())
                                .rounding(theme::radius::DEFAULT),
                        )
                    })
                    .on_hover_text("Recalculate the layout (Ctrl+Enter)")
                    .clicked();
                    ui.checkbox(&mut self.auto_calculate, "Auto")
                        .on_hover_text("Recalculate automatically when inputs change");
                    // The automatic case is handled by `tick_calculation`, which
                    // debounces; an explicit click should not wait for it.
                    if clicked {
                        self.request_recalculate(ui.ctx());
                    }
                });
                if self.needs_recalculate && !self.auto_calculate {
                    ui.label(
                        egui::RichText::new("Inputs changed - results are out of date")
                            .size(theme::text::CAPTION)
                            .color(self.pal().warning),
                    );
                }
            });

        egui::ScrollArea::vertical()
            .auto_shrink([false; 2])
            .show(ui, |ui| self.render_inputs_contents(ui));
    }

    fn render_inputs_contents(&mut self, ui: &mut egui::Ui) {
        let unit = self.project.unit_system.label();
        let mut changed = false;

        // Global unit control, one place only
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new("Project setup")
                    .strong()
                    .size(theme::text::SUBHEAD),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                // The segment row is its own left-to-right child, so the
                // options keep their declared order even inside this
                // right-to-left parent; the label lands to their left.
                let picked = segmented(
                    ui,
                    self.pal(),
                    self.project.unit_system,
                    &[(UnitSystem::Metric, "mm"), (UnitSystem::Imperial, "in")],
                );
                if let Some(unit) = picked {
                    self.set_unit_system(unit);
                }
                ui.label(
                    egui::RichText::new("Units")
                        .weak()
                        .size(theme::text::CAPTION),
                );
            });
        });
        ui.add_space(theme::space::SNUG);

        // ---- Step 1: stock ----
        Self::step_card(ui, "1", "Stock sheets", |ui| {
            let dups = self.project.duplicate_sheet_nos();
            let mut to_remove_stock: Option<usize> = None;
            egui::Grid::new("stock_grid").striped(true).show(ui, |ui| {
                // A header row above nothing reads as a broken table; the empty
                // state below it already explains what to do.
                if !self.project.stock.is_empty() {
                    ui.strong("Sheet No");
                    ui.strong(format!("Width ({})", unit));
                    ui.strong(format!("Length ({})", unit));
                    ui.strong("In stock");
                    ui.strong("Orderable");
                    ui.strong("");
                    ui.end_row();
                }
                let danger = self.pal().danger;
                for (i, sheet) in self.project.stock.iter_mut().enumerate() {
                    let bad_no =
                        sheet.sheet_no.trim().is_empty() || dups.contains(&sheet.sheet_no);
                    let mut edit = egui::TextEdit::singleline(&mut sheet.sheet_no)
                        .desired_width(70.0)
                        .hint_text("S-001");
                    if bad_no {
                        edit = edit.text_color(danger);
                    }
                    changed |= ui.add(edit).changed();
                    changed |= drag_value(ui, egui::DragValue::new(&mut sheet.width).speed(1.0).clamp_range(1.0..=MAX_DIMENSION))
                        .changed();
                    changed |= drag_value(ui, egui::DragValue::new(&mut sheet.height).speed(1.0).clamp_range(1.0..=MAX_DIMENSION))
                        .changed();
                    changed |= drag_value(ui, egui::DragValue::new(&mut sheet.qty_available).speed(1.0).clamp_range(0..=MAX_STOCK_QUANTITY))
                        .changed();
                    changed |= ui
                        .checkbox(&mut sheet.orderable, "")
                        .on_hover_text("Can more of this size be ordered when stock runs out? Turn off for remnants.")
                        .changed();
                    if ui.small_button("Remove").clicked() {
                        to_remove_stock = Some(i);
                    }
                    ui.end_row();
                }
            });
            if let Some(idx) = to_remove_stock {
                self.project.stock.remove(idx);
                changed = true;
            }
            if ui.button("+ Add sheet").clicked() {
                let (w, h) = self
                    .project
                    .stock
                    .last()
                    .map(|s| (s.width, s.height))
                    .unwrap_or((0.0, 0.0));
                let no = self.project.next_sheet_no();
                self.project.stock.push(StockSheet::new(no, w, h, 1));
                changed = true;
            }
            if self.project.stock.is_empty() {
                // Guidance, not an error: a brand-new project has no stock yet,
                // and painting that in `danger` makes a correct empty state look
                // broken before the user has done anything wrong. It escalates to
                // `warning` only once there are parts waiting to be placed.
                let (colour, size) = if self.project.parts.is_empty() {
                    (self.pal().text_weak, theme::text::SMALL)
                } else {
                    (self.pal().warning, theme::text::BODY)
                };
                ui.label(
                    egui::RichText::new("Add at least one stock sheet to place parts.")
                        .color(colour)
                        .size(size),
                );
            }
            if !dups.is_empty() {
                ui.colored_label(
                    self.pal().danger,
                    format!("Sheet numbers must be unique: {}", dups.join(", ")),
                );
            }
            ui.label(
                egui::RichText::new("Uncheck Orderable for remnants and one-off offcuts.")
                    .weak()
                    .size(theme::text::CAPTION),
            );
        });

        // ---- Step 2: cutting rules ----
        Self::step_card(ui, "2", "Cutting rules", |ui| {
            egui::Grid::new("settings_grid")
                .num_columns(2)
                .show(ui, |ui| {
                    ui.label("Kerf:");
                    ui.horizontal(|ui| {
                        changed |= drag_value(
                            ui,
                            egui::DragValue::new(&mut self.project.kerf)
                                .speed(0.1)
                                .clamp_range(0.0..=100.0),
                        )
                        .changed();
                        ui.label(unit);
                    });
                    ui.end_row();
                    ui.label("Min offcut:");
                    ui.horizontal(|ui| {
                        changed |= drag_value(
                            ui,
                            egui::DragValue::new(&mut self.project.min_offcut_size)
                                .speed(1.0)
                                .clamp_range(0.0..=10000.0),
                        )
                        .changed();
                        ui.label(unit);
                    });
                    ui.end_row();
                    ui.label("Sheet choice:");
                    ui.horizontal_wrapped(|ui| {
                        let picked = segmented(
                            ui,
                            self.pal(),
                            self.project.sheet_policy,
                            &[
                                (SheetPolicy::BestYield, SheetPolicy::BestYield.label()),
                                (
                                    SheetPolicy::SmallestFirst,
                                    SheetPolicy::SmallestFirst.label(),
                                ),
                                (SheetPolicy::LargestFirst, SheetPolicy::LargestFirst.label()),
                            ],
                        );
                        if let Some(policy) = picked {
                            self.project.sheet_policy = policy;
                            changed = true;
                        }
                    });
                    ui.end_row();
                });
            changed |= ui
                .checkbox(
                    &mut self.project.allow_extra_sheets,
                    "Allow extra sheets when stock runs out",
                )
                .changed();
            ui.label(
                egui::RichText::new("Extra sheets are reported as \"to order\".")
                    .weak()
                    .size(theme::text::CAPTION),
            );
        });

        // ---- Step 3: required cuts ----
        Self::step_card(ui, "3", "Required cuts", |ui| {
            let mut to_remove: Option<usize> = None;
            egui::Grid::new("parts_grid").striped(true).show(ui, |ui| {
                // A header row above nothing reads as a broken table; the empty
                // state below it already explains what to do.
                if !self.project.parts.is_empty() {
                    ui.strong("Label");
                    ui.strong(format!("Width ({})", unit));
                    ui.strong(format!("Length ({})", unit));
                    ui.strong("Qty");
                    ui.strong("");
                    ui.end_row();
                }
                for (i, part) in self.project.parts.iter_mut().enumerate() {
                    changed |= ui
                        .add(
                            egui::TextEdit::singleline(&mut part.label)
                                .desired_width(70.0)
                                .hint_text(format!("P{}", i + 1)),
                        )
                        .changed();
                    changed |= drag_value(
                        ui,
                        egui::DragValue::new(&mut part.width)
                            .speed(1.0)
                            .clamp_range(0.001..=MAX_DIMENSION),
                    )
                    .changed();
                    changed |= drag_value(
                        ui,
                        egui::DragValue::new(&mut part.height)
                            .speed(1.0)
                            .clamp_range(0.001..=MAX_DIMENSION),
                    )
                    .changed();
                    changed |= drag_value(
                        ui,
                        egui::DragValue::new(&mut part.quantity)
                            .speed(1.0)
                            .clamp_range(0..=MAX_PART_QUANTITY),
                    )
                    .on_hover_text("Set to 0 to skip this cut without deleting the row")
                    .changed();
                    if ui.small_button("Remove").clicked() {
                        to_remove = Some(i);
                    }
                    ui.end_row();
                }
            });
            if let Some(idx) = to_remove {
                self.project.parts.remove(idx);
                changed = true;
            }
            ui.horizontal(|ui| {
                if ui.button("+ Add cut").clicked() {
                    self.project
                        .parts
                        .push(Part::new(String::new(), 0.0, 0.0, 1));
                    changed = true;
                }
                // Right-aligned, frameless, in the danger colour, and disabled when
                // there is nothing to clear. It used to sit one pixel from
                // "+ Add cut" with identical size and weight, which made a mis-click
                // indistinguishable from a hit.
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let empty = self.project.parts.is_empty();
                    let clear = egui::Button::new(
                        egui::RichText::new("Clear all")
                            .size(theme::text::SMALL)
                            .color(self.pal().danger),
                    )
                    .frame(false);
                    if ui
                        .add_enabled(!empty, clear)
                        .on_hover_text(if empty {
                            "There are no cuts to clear"
                        } else {
                            "Remove every cut (Ctrl+Z to undo)"
                        })
                        .clicked()
                    {
                        self.project.parts.clear();
                        changed = true;
                    }
                });
            });
        });

        if changed {
            self.mark_inputs_changed();
            self.project_dirty = true;
        }
        ui.add_space(theme::space::TIGHT);
    }

    // ---------------------------------------------------------------- shared widgets

    fn step_badge(ui: &mut egui::Ui, n: &str) {
        let accent = ui.visuals().selection.bg_fill;
        let (rect, _) = ui.allocate_exact_size(egui::vec2(18.0, 18.0), egui::Sense::hover());
        ui.painter().circle_filled(rect.center(), 9.0, accent);
        ui.painter().text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            n,
            egui::FontId::proportional(11.0),
            egui::Color32::WHITE,
        );
    }

    fn step_card(ui: &mut egui::Ui, step: &str, title: &str, body: impl FnOnce(&mut egui::Ui)) {
        let fill = ui.visuals().window_fill;
        let stroke = ui.visuals().widgets.noninteractive.bg_stroke;
        egui::Frame::none()
            .fill(fill)
            .rounding(theme::radius::DEFAULT)
            .stroke(stroke)
            .inner_margin(egui::Margin::same(12.0))
            .show(ui, |ui| {
                // Fill the column. The frame sizes itself to its content, so a
                // card whose rows happen to be narrow ("Cutting rules") came
                // out narrower than its neighbours and the column read ragged.
                ui.set_min_width(ui.available_width());
                ui.horizontal(|ui| {
                    Self::step_badge(ui, step);
                    ui.label(egui::RichText::new(title).strong().size(theme::text::BODY));
                });
                ui.add_space(theme::space::TIGHT);
                body(ui);
            });
        ui.add_space(theme::space::SNUG);
    }

    fn section_card(ui: &mut egui::Ui, title: &str, body: impl FnOnce(&mut egui::Ui)) {
        let fill = ui.visuals().window_fill;
        let stroke = ui.visuals().widgets.noninteractive.bg_stroke;
        let accent = ui.visuals().selection.bg_fill;
        egui::Frame::none()
            .fill(fill)
            .rounding(theme::radius::DEFAULT)
            .stroke(stroke)
            .inner_margin(egui::Margin::same(12.0))
            .show(ui, |ui| {
                // Fill the column, for the same reason as `step_card`.
                ui.set_min_width(ui.available_width());
                ui.horizontal(|ui| {
                    let (bar, _) =
                        ui.allocate_exact_size(egui::vec2(3.0, 14.0), egui::Sense::hover());
                    ui.painter().rect_filled(bar, 2.0, accent);
                    ui.label(
                        egui::RichText::new(title)
                            .strong()
                            .size(theme::text::SUBHEAD),
                    );
                });
                ui.add_space(theme::space::HAIRLINE);
                body(ui);
            });
        ui.add_space(theme::space::SNUG);
    }

    /// Fixed-width KPI card. Width is locked so the grid pitch is exact and
    /// cards can never paint outside the panel.
    ///
    /// Two tiers, and the difference between them is *size only*: both use the
    /// same label size, the same padding and the same surface. Before this the
    /// tiers also differed by half a point of label size and two points of
    /// padding, which read as sloppiness rather than as hierarchy.
    fn kpi(
        ui: &mut egui::Ui,
        pal: theme::Palette,
        label: &str,
        value: &str,
        value_color: egui::Color32,
        big: bool,
        hint: &str,
    ) {
        egui::Frame::none()
            .fill(pal.surface_raised)
            .rounding(theme::radius::DEFAULT)
            .stroke(egui::Stroke::new(1.0_f32, pal.border))
            .inner_margin(egui::Margin::symmetric(
                theme::space::GROUP,
                theme::space::SNUG,
            ))
            .show(ui, |ui| {
                ui.set_min_width(KPI_WIDTH);
                ui.set_max_width(KPI_WIDTH);
                ui.vertical(|ui| {
                    ui.label(egui::RichText::new(label).weak().size(theme::text::CAPTION));
                    ui.add_space(theme::space::HAIRLINE);
                    ui.label(
                        egui::RichText::new(value)
                            .strong()
                            .size(if big {
                                theme::text::TITLE
                            } else {
                                theme::text::SUBHEAD
                            })
                            .color(value_color),
                    );
                });
            })
            // The labels are shop shorthand ("To order", "Unplaced"), and
            // whether "waste" includes offcuts is exactly the kind of
            // definition a reader should not have to guess. The card is one
            // quiet rectangle, so the hint lives on hover rather than in a
            // footnote under every figure.
            .response
            .on_hover_text(hint);
    }

    // ---------------------------------------------------------------- new project dialog

    fn render_new_project_dialog(&mut self, ui: &mut egui::Ui) {
        let unit = self.new_project.unit.label();
        ui.horizontal(|ui| {
            ui.label("Unit system:");
            let picked = segmented(
                ui,
                self.pal(),
                self.new_project.unit,
                &[
                    (UnitSystem::Metric, "Metric (mm)"),
                    (UnitSystem::Imperial, "Imperial (in)"),
                ],
            );
            if let Some(unit) = picked {
                self.new_project.unit = unit;
            }
        });
        ui.separator();

        ui.label(
            egui::RichText::new("Stock sheet")
                .strong()
                .size(theme::text::BODY),
        );
        egui::Grid::new("np_stock_grid")
            .num_columns(2)
            .spacing([12.0, 7.0])
            .show(ui, |ui| {
                ui.label("Sheet No:");
                ui.add(
                    egui::TextEdit::singleline(&mut self.new_project.sheet_no)
                        .desired_width(130.0)
                        .hint_text("S-001"),
                );
                ui.end_row();
                ui.label(format!("Width ({}):", unit));
                drag_value(
                    ui,
                    egui::DragValue::new(&mut self.new_project.sheet_width)
                        .speed(1.0)
                        .clamp_range(0.0..=MAX_DIMENSION),
                );
                ui.end_row();
                ui.label(format!("Length ({}):", unit));
                drag_value(
                    ui,
                    egui::DragValue::new(&mut self.new_project.sheet_height)
                        .speed(1.0)
                        .clamp_range(0.0..=MAX_DIMENSION),
                );
                ui.end_row();
                ui.label("In stock:");
                drag_value(
                    ui,
                    egui::DragValue::new(&mut self.new_project.sheet_qty)
                        .speed(1.0)
                        .clamp_range(0..=MAX_STOCK_QUANTITY),
                );
                ui.end_row();
                ui.label("Orderable:");
                ui.checkbox(&mut self.new_project.sheet_orderable, "")
                    .on_hover_text("Can more of this size be ordered when stock runs out?");
                ui.end_row();
            });
        ui.label(
            egui::RichText::new("More stock lines can be added later in the setup panel.")
                .weak()
                .size(theme::text::CAPTION),
        );
        ui.separator();

        ui.label(
            egui::RichText::new("Cutting rules")
                .strong()
                .size(theme::text::BODY),
        );
        egui::Grid::new("np_settings_grid")
            .num_columns(2)
            .spacing([12.0, 7.0])
            .show(ui, |ui| {
                ui.label(format!("Kerf ({}):", unit));
                drag_value(
                    ui,
                    egui::DragValue::new(&mut self.new_project.kerf)
                        .speed(0.1)
                        .clamp_range(0.0..=100.0),
                );
                ui.end_row();
                ui.label(format!("Min offcut ({}):", unit));
                drag_value(
                    ui,
                    egui::DragValue::new(&mut self.new_project.min_offcut)
                        .speed(1.0)
                        .clamp_range(0.0..=10000.0),
                );
                ui.end_row();
                ui.label("Extra sheets:");
                ui.checkbox(
                    &mut self.new_project.allow_extra_sheets,
                    "Allow \"to order\" sheets when stock runs out",
                );
                ui.end_row();
            });
        ui.separator();

        ui.label(
            egui::RichText::new("Required cuts")
                .strong()
                .size(theme::text::BODY),
        );
        egui::ScrollArea::vertical()
            .max_height(180.0)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                let mut to_remove: Option<usize> = None;
                egui::Grid::new("np_parts_grid")
                    .striped(true)
                    .show(ui, |ui| {
                        // A header row above nothing reads as a broken table; the empty
                        // state below it already explains what to do.
                        if !self.new_project.parts.is_empty() {
                            ui.strong("Label");
                            ui.strong(format!("Width ({})", unit));
                            ui.strong(format!("Length ({})", unit));
                            ui.strong("Qty");
                            ui.strong("");
                            ui.end_row();
                        }
                        for (i, p) in self.new_project.parts.iter_mut().enumerate() {
                            ui.add(
                                egui::TextEdit::singleline(&mut p.label)
                                    .desired_width(70.0)
                                    .hint_text(format!("P{}", i + 1)),
                            );
                            drag_value(
                                ui,
                                egui::DragValue::new(&mut p.width)
                                    .speed(1.0)
                                    .clamp_range(0.0..=MAX_DIMENSION),
                            );
                            drag_value(
                                ui,
                                egui::DragValue::new(&mut p.height)
                                    .speed(1.0)
                                    .clamp_range(0.0..=MAX_DIMENSION),
                            );
                            drag_value(
                                ui,
                                egui::DragValue::new(&mut p.quantity)
                                    .speed(1.0)
                                    .clamp_range(0..=MAX_PART_QUANTITY),
                            );
                            if ui.small_button("Remove").clicked() {
                                to_remove = Some(i);
                            }
                            ui.end_row();
                        }
                    });
                if let Some(idx) = to_remove {
                    self.new_project.parts.remove(idx);
                }
            });
        ui.horizontal(|ui| {
            if ui.button("+ Add cut").clicked() {
                self.new_project.parts.push(DraftPart {
                    label: String::new(),
                    width: 0.0,
                    height: 0.0,
                    quantity: 1,
                });
            }
            if self.new_project.parts.is_empty() {
                ui.label(egui::RichText::new("No cuts yet - add at least one.").weak());
            } else {
                ui.label(
                    egui::RichText::new("Rows with quantity 0 are skipped.")
                        .weak()
                        .size(theme::text::CAPTION),
                );
            }
        });
        ui.separator();

        let error = self.new_project.validation_error();
        if let Some(e) = &error {
            ui.colored_label(self.pal().danger, e);
        }
        ui.horizontal(|ui| {
            if ui.button("Cancel").clicked() {
                self.new_project.open = false;
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let pal = self.pal();
                // Disabled (not hidden) when invalid, so the footer layout is stable
                let create_btn = primary_button(ui, pal, |ui| {
                    ui.add_enabled(
                        error.is_none(),
                        egui::Button::new(egui::RichText::new("Create Project").strong())
                            .rounding(theme::radius::DEFAULT),
                    )
                });
                if create_btn.clicked() {
                    self.create_project_from_dialog();
                }
            });
        });
    }
}

// ---------------------------------------------------------------- results

impl MaterialCutApp {
    fn fmt_area(&self, area_sq_units: f64) -> String {
        match self.project.unit_system {
            UnitSystem::Metric => format!("{:.2} m\u{b2}", area_sq_units / 1_000_000.0),
            UnitSystem::Imperial => format!("{:.2} ft\u{b2}", area_sq_units / 144.0),
        }
    }

    fn fmt_dim(&self, value: f64) -> String {
        match self.project.unit_system {
            UnitSystem::Metric => {
                if (value - value.round()).abs() < 0.05 {
                    format!("{:.0}", value)
                } else {
                    format!("{:.1}", value)
                }
            }
            UnitSystem::Imperial => format!("{:.2}", value),
        }
    }

    fn render_results_panel(&mut self, ui: &mut egui::Ui) {
        let Some(result) = self.calculation_result.take() else {
            // No answer yet: either the first calculation is still running, or it
            // failed and the status bar is already explaining why. Nothing is
            // requested here - `tick_calculation` owns when a calculation starts.
            ui.vertical_centered(|ui| {
                ui.add_space(theme::space::SECTION * 2.0);
                if self.calc_task.is_some() {
                    ui.spinner();
                    ui.add_space(theme::space::SNUG);
                    ui.label(egui::RichText::new("Calculating layout...").weak());
                } else if !self.status_is_error {
                    ui.label(
                        egui::RichText::new("Nothing calculated yet - press Calculate").weak(),
                    );
                }
            });
            return;
        };
        let mut do_csv = false;
        let mut do_stock_csv = false;
        let mut do_svg = false;
        let mut do_html = false;
        let mut do_pdf = false;
        let mut do_xlsx = false;
        let mut do_print = false;
        let mut do_recalc = false;

        let sum = &result.summary;
        let text_color = ui.visuals().text_color();

        // Stale-results feedback. The amber text carries the meaning; the raised
        // surface and border make it read as a banner rather than as another row
        // of the panel.
        if self.needs_recalculate && !self.auto_calculate {
            let pal = self.pal();
            egui::Frame::none()
                .fill(pal.surface_raised)
                .rounding(theme::radius::DEFAULT)
                .stroke(egui::Stroke::new(1.0_f32, pal.warning))
                .inner_margin(egui::Margin::symmetric(
                    theme::space::GROUP,
                    theme::space::TIGHT,
                ))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.colored_label(pal.warning, "Inputs changed - results are out of date.");
                        if ui.button("Recalculate").clicked() {
                            do_recalc = true;
                        }
                    });
                });
            ui.add_space(theme::space::TIGHT);
        }

        // KPI tier 1: decision-critical numbers. Tier 2: supporting areas.
        // Each card carries a one-line definition on hover: the labels are
        // shop shorthand, and whether "waste" includes offcuts is exactly the
        // kind of thing a reader should not have to guess.
        let big: Vec<(&str, String, egui::Color32, &str)> = vec![
            (
                "Sheets needed",
                sum.sheets_needed.to_string(),
                text_color,
                "Sheets this job consumes in total, from stock plus any ordered in.",
            ),
            (
                "To order",
                sum.sheets_to_order.to_string(),
                if sum.sheets_to_order > 0 {
                    self.pal().danger
                } else {
                    text_color
                },
                "Sheets stock on hand does not cover - these must be purchased.",
            ),
            (
                "Unplaced",
                sum.unplaced_units.to_string(),
                if sum.unplaced_units > 0 {
                    self.pal().danger
                } else {
                    text_color
                },
                "Cut units that fit on no sheet: too large, or stock ran out.",
            ),
            (
                "Total waste",
                format!("{:.1}%", sum.total_waste_percent),
                text_color,
                "Share of consumed sheet area that is neither cut nor reusable offcut.",
            ),
        ];
        let small: Vec<(&str, String, egui::Color32, &str)> = vec![
            (
                "From stock",
                sum.sheets_from_stock.to_string(),
                text_color,
                "Sheets taken from existing stock, as opposed to ordered in.",
            ),
            (
                "Used area",
                self.fmt_area(sum.used_area),
                text_color,
                "Area covered by placed cuts across every sheet.",
            ),
            (
                "Waste area",
                self.fmt_area(sum.waste_area),
                text_color,
                "Area lost to kerf, edge trim and unusable remnants.",
            ),
            (
                "Reusable offcut",
                self.fmt_area(sum.offcut_area),
                self.pal().success,
                "Leftovers at least the minimum offcut size - keepable for later jobs.",
            ),
        ];
        // Pitch derived from the card itself rather than hardcoded, so changing
        // the card padding cannot silently desynchronise the grid from the width
        // used to decide how many cards fit per row.
        let gap = theme::space::SNUG;
        let pitch = KPI_WIDTH + 2.0 * theme::space::GROUP + gap;
        let avail = (ui.available_width() - gap).max(pitch);
        let per_row = (((avail + gap) / pitch).floor() as usize).max(1);
        egui::Frame::none()
            .fill(self.pal().surface)
            .inner_margin(egui::Margin::symmetric(
                theme::space::TIGHT,
                theme::space::SNUG,
            ))
            .show(ui, |ui| {
                let pal = self.pal();
                for chunk in big.chunks(per_row) {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing = egui::vec2(gap, gap);
                        for (l, v, c, h) in chunk {
                            Self::kpi(ui, pal, l, v, *c, true, h);
                        }
                    });
                    ui.add_space(theme::space::HAIRLINE);
                }
                for chunk in small.chunks(per_row) {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing = egui::vec2(gap, gap);
                        for (l, v, c, h) in chunk {
                            Self::kpi(ui, pal, l, v, *c, false, h);
                        }
                    });
                    ui.add_space(theme::space::HAIRLINE);
                }
            });
        ui.separator();

        egui::ScrollArea::vertical()
            .auto_shrink([false; 2])
            .show(ui, |ui| {
                // ---- Hero: the sheet layout ----
                if result.sheets.is_empty() {
                    let msg = if self.project.parts.is_empty() {
                        "Add required cuts to see the cutting layout."
                    } else if self.project.stock.is_empty() {
                        "Add stock sheets to see the cutting layout."
                    } else {
                        "No sheets to show - check stock quantities and part sizes."
                    };
                    ui.label(msg);
                } else {
                    Self::section_card(ui, "Sheet layout", |ui| {
                        let sheet_idx = self
                            .selected_sheet
                            .unwrap_or(0)
                            .min(result.sheets.len() - 1);
                        self.selected_sheet = Some(sheet_idx);

                        if result.sheets.len() > 1 {
                            egui::ScrollArea::vertical()
                                .max_height(76.0)
                                .auto_shrink([false, true])
                                .show(ui, |ui| {
                                    ui.horizontal_wrapped(|ui| {
                                        ui.label("View sheet:");
                                        for (i, sheet) in result.sheets.iter().enumerate() {
                                            let text = if sheet.from_order {
                                                format!("#{} {} (order)", i + 1, sheet.sheet_no)
                                            } else {
                                                format!("#{} {}", i + 1, sheet.sheet_no)
                                            };
                                            if ui.selectable_label(sheet_idx == i, text).clicked() {
                                                self.selected_sheet = Some(i);
                                            }
                                        }
                                    });
                                });
                        }

                        let sheet = &result.sheets[sheet_idx];
                        ui.horizontal(|ui| {
                            ui.strong(format!(
                                "Sheet #{} - {} #{}  ({} x {} {})",
                                sheet_idx + 1,
                                sheet.sheet_no,
                                sheet.line_unit_no,
                                self.fmt_dim(sheet.sheet_width),
                                self.fmt_dim(sheet.sheet_height),
                                self.project.unit_system.label()
                            ));
                            if sheet.from_order {
                                ui.colored_label(self.pal().danger, "TO ORDER");
                            }
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    // Fixed cluster, always the same width: a control
                                    // that appears and disappears as you zoom moves the
                                    // buttons out from under the pointer mid-gesture.
                                    let view_moved = (self.canvas_zoom - 1.0).abs() > 0.001
                                        || self.canvas_offset != egui::Vec2::ZERO;
                                    let square =
                                        egui::vec2(theme::INTERACT_HEIGHT, theme::INTERACT_HEIGHT);
                                    if ui
                                        .add_enabled(
                                            view_moved,
                                            egui::Button::new("Fit")
                                                .min_size(egui::vec2(44.0, theme::INTERACT_HEIGHT)),
                                        )
                                        .on_hover_text("Reset zoom and pan (Ctrl+0)")
                                        .clicked()
                                    {
                                        self.canvas_zoom = 1.0;
                                        self.canvas_offset = egui::Vec2::ZERO;
                                    }
                                    if ui
                                        .add(egui::Button::new("+").min_size(square))
                                        .on_hover_text("Zoom in (Ctrl+=)")
                                        .clicked()
                                    {
                                        self.canvas_zoom = (self.canvas_zoom * 1.25).clamp(
                                            crate::settings::ZOOM_MIN,
                                            crate::settings::ZOOM_MAX,
                                        );
                                    }
                                    // Fixed width so the percentage never reflows the row
                                    // between 100% and 9%.
                                    ui.add_sized(
                                        egui::vec2(46.0, theme::INTERACT_HEIGHT),
                                        egui::Label::new(
                                            egui::RichText::new(format!(
                                                "{:.0}%",
                                                self.canvas_zoom * 100.0
                                            ))
                                            .color(self.pal().text_weak)
                                            .size(theme::text::SMALL),
                                        ),
                                    );
                                    if ui
                                        .add(egui::Button::new("−").min_size(square))
                                        .on_hover_text("Zoom out (Ctrl+-)")
                                        .clicked()
                                    {
                                        self.canvas_zoom = (self.canvas_zoom / 1.25).clamp(
                                            crate::settings::ZOOM_MIN,
                                            crate::settings::ZOOM_MAX,
                                        );
                                    }
                                },
                            );
                        });
                        self.render_canvas(ui, &result);
                    });
                }

                // ---- Stock usage ----
                egui::CollapsingHeader::new("Stock usage")
                    .default_open(true)
                    .show(ui, |ui| {
                        ui.label(
                            egui::RichText::new(format!(
                        "In stock: {} sheets ({})   |   Remaining after job: {} sheets ({})",
                        sum.stock_sheets_total,
                        self.fmt_area(sum.stock_area_total),
                        sum.stock_sheets_remaining,
                        self.fmt_area(sum.stock_area_remaining)
                    ))
                            .weak(),
                        );
                        egui::Grid::new("stock_usage_grid")
                            .striped(true)
                            .show(ui, |ui| {
                                for h in [
                                    "Sheet No",
                                    "Size",
                                    "In stock",
                                    "Required",
                                    "Remaining",
                                    "To order",
                                    "Yield",
                                ] {
                                    ui.strong(h);
                                }
                                ui.end_row();
                                let unit = self.project.unit_system.label();
                                for u in &result.stock_usage {
                                    ui.label(&u.sheet_no);
                                    ui.label(format!(
                                        "{} x {} {}",
                                        self.fmt_dim(u.width),
                                        self.fmt_dim(u.height),
                                        unit
                                    ));
                                    ui.label(u.in_stock.to_string());
                                    ui.label(u.required.to_string());
                                    let remaining = egui::RichText::new(u.remaining.to_string());
                                    ui.label(if u.in_stock > 0 && u.remaining == 0 {
                                        remaining.color(self.pal().warning)
                                    } else {
                                        remaining
                                    });
                                    let order = egui::RichText::new(u.shortfall.to_string());
                                    ui.label(if u.shortfall > 0 {
                                        order.color(self.pal().danger).strong()
                                    } else {
                                        order
                                    });
                                    if u.required > 0 {
                                        ui.label(format!("{:.1}%", u.yield_percent()));
                                    } else {
                                        ui.label("-");
                                    }
                                    ui.end_row();
                                }
                                let total_required: u32 =
                                    result.stock_usage.iter().map(|u| u.required).sum();
                                let used: f64 =
                                    result.stock_usage.iter().map(|u| u.used_area).sum();
                                let sheet_area: f64 =
                                    result.stock_usage.iter().map(|u| u.sheet_area).sum();
                                ui.strong("Total");
                                ui.label("");
                                ui.strong(sum.stock_sheets_total.to_string());
                                ui.strong(total_required.to_string());
                                ui.strong(sum.stock_sheets_remaining.to_string());
                                let to_order =
                                    egui::RichText::new(sum.sheets_to_order.to_string()).strong();
                                ui.label(if sum.sheets_to_order > 0 {
                                    to_order.color(self.pal().danger)
                                } else {
                                    to_order
                                });
                                if sheet_area > 0.0 {
                                    ui.strong(format!("{:.1}%", 100.0 * used / sheet_area));
                                } else {
                                    ui.label("-");
                                }
                                ui.end_row();
                            });
                    });

                // ---- Parts ----
                egui::CollapsingHeader::new("Parts")
                    .default_open(sum.unplaced_units > 0)
                    .show(ui, |ui| {
                        egui::Grid::new("part_usage_grid")
                            .striped(true)
                            .show(ui, |ui| {
                                for h in ["Part", "Required", "Placed", "Unplaced", ""] {
                                    ui.strong(h);
                                }
                                ui.end_row();
                                for (idx, p) in result.part_usage.iter().enumerate() {
                                    ui.horizontal(|ui| {
                                        let color = theme::canvas::part_color(idx);
                                        let (r, _) = ui.allocate_exact_size(
                                            egui::vec2(10.0, 10.0),
                                            egui::Sense::hover(),
                                        );
                                        ui.painter().rect_filled(r, 2.0, color);
                                        ui.label(&p.label);
                                    });
                                    ui.label(p.required.to_string());
                                    ui.label(p.placed.to_string());
                                    let unplaced = egui::RichText::new(p.unplaced.to_string());
                                    ui.label(if p.unplaced > 0 {
                                        unplaced.color(self.pal().danger).strong()
                                    } else {
                                        unplaced
                                    });
                                    match (p.unplaced > 0, p.reason) {
                                        (true, Some(reason)) => {
                                            ui.colored_label(self.pal().danger, reason.label())
                                        }
                                        _ => ui.label(""),
                                    };
                                    ui.end_row();
                                }
                            });
                    });

                ui.separator();
                ui.horizontal_wrapped(|ui| {
                    do_csv = ui.button("Export CSV").clicked();
                    do_stock_csv = ui.button("Export Stock CSV").clicked();
                    do_svg = ui.button("Export SVG").clicked();
                    do_html = ui.button("Export HTML").clicked();
                    do_pdf = ui
                        .add_enabled(self.busy_task.is_none(), egui::Button::new("Export PDF"))
                        .on_hover_text("Branded print-ready report")
                        .clicked();
                    do_xlsx = ui
                        .add_enabled(self.busy_task.is_none(), egui::Button::new("Export Excel"))
                        .on_hover_text("Styled .xlsx workbook")
                        .clicked();
                    ui.separator();
                    let pal = self.pal();
                    let idle = self.busy_task.is_none();
                    do_print = primary_button(ui, pal, |ui| {
                        ui.add_enabled(
                            idle,
                            egui::Button::new(egui::RichText::new("Print").strong())
                                .rounding(theme::radius::DEFAULT),
                        )
                    })
                    .on_hover_text("Ctrl+P")
                    .clicked();
                });
            });

        self.calculation_result = Some(result);
        if do_recalc {
            self.request_recalculate(ui.ctx());
        }
        if do_csv {
            self.export_csv();
        }
        if do_stock_csv {
            self.export_stock_csv();
        }
        if do_svg {
            self.export_svg();
        }
        if do_html {
            self.export_html();
        }
        if do_pdf {
            self.export_pdf();
        }
        if do_xlsx {
            self.export_excel();
        }
        if do_print {
            self.print_report();
        }
    }
}

// ---------------------------------------------------------------- canvas

impl MaterialCutApp {
    fn dashed_rect(
        painter: &egui::Painter,
        rect: egui::Rect,
        color: egui::Color32,
        stroke_width: f32,
    ) {
        let dash = 5.0;
        let gap = 3.0;
        let stroke = egui::Stroke::new(stroke_width, color);
        let edges = [
            (rect.left_top(), rect.right_top()),
            (rect.right_top(), rect.right_bottom()),
            (rect.right_bottom(), rect.left_bottom()),
            (rect.left_bottom(), rect.left_top()),
        ];
        for (a, b) in edges {
            let len = (b - a).length();
            if len <= 0.0 {
                continue;
            }
            let dir = (b - a) / len;
            let mut pos = 0.0;
            while pos < len {
                let end = (pos + dash).min(len);
                painter.line_segment([a + dir * pos, a + dir * end], stroke);
                pos += dash + gap;
            }
        }
    }

    fn arrow_head(
        painter: &egui::Painter,
        tip: egui::Pos2,
        along: egui::Vec2,
        color: egui::Color32,
    ) {
        let size = 6.0;
        let half = 2.2;
        let perp = egui::Vec2::new(-along.y, along.x);
        let base = tip + along * size;
        painter.add(egui::Shape::convex_polygon(
            vec![tip, base + perp * half, base - perp * half],
            color,
            egui::Stroke::NONE,
        ));
    }

    fn dim_label(
        painter: &egui::Painter,
        center: egui::Pos2,
        text: &str,
        color: egui::Color32,
        bg: egui::Color32,
    ) -> f32 {
        // The plate is sized from the same helper the caller uses to place it,
        // so the two cannot drift apart.
        let width = theme::canvas::dim_plate_width(text.chars().count());
        painter.rect_filled(
            egui::Rect::from_center_size(
                center,
                egui::Vec2::new(width, theme::canvas::DIM_PLATE_HEIGHT),
            ),
            2.0,
            bg,
        );
        painter.text(
            center,
            egui::Align2::CENTER_CENTER,
            text,
            egui::FontId::proportional(theme::text::MICRO),
            color,
        );
        width
    }

    // Eight geometric arguments, each used exactly once and named at the call site;
    // a parameter struct would add a layer without making the drawing clearer.
    #[allow(clippy::too_many_arguments)]
    fn dimension_line(
        painter: &egui::Painter,
        a: egui::Pos2,
        b: egui::Pos2,
        offset: egui::Vec2,
        label: &str,
        color: egui::Color32,
        bg: egui::Color32,
        extension: bool,
    ) {
        let pa = a + offset;
        let pb = b + offset;
        let v = pb - pa;
        let len = v.length();
        if len < 1.0 {
            return;
        }
        let dir = v / len;
        if extension && offset.length() > 0.0 {
            let out = offset.normalized();
            let reach = offset.length() + 4.0;
            let thin = egui::Stroke::new(0.8_f32, color);
            for p in [a, b] {
                painter.line_segment([p + out * 3.0, p + out * reach], thin);
            }
        }
        painter.line_segment([pa, pb], egui::Stroke::new(1.0_f32, color));
        if len >= 16.0 {
            Self::arrow_head(painter, pa, dir, color);
            Self::arrow_head(painter, pb, -dir, color);
        } else {
            let perp = egui::Vec2::new(-dir.y, dir.x) * 4.0;
            painter.line_segment([pa - perp, pa + perp], egui::Stroke::new(1.0_f32, color));
            painter.line_segment([pb - perp, pb + perp], egui::Stroke::new(1.0_f32, color));
        }
        Self::dim_label(painter, pa.lerp(pb, 0.5), label, color, bg);
    }

    fn render_canvas(&mut self, ui: &mut egui::Ui, result: &CalculationResult) {
        let sheet_idx = self.selected_sheet.unwrap_or(0);
        if sheet_idx >= result.sheets.len() {
            return;
        }
        let sheet = &result.sheets[sheet_idx];
        let stock_w = sheet.sheet_width as f32;
        let stock_h = sheet.sheet_height as f32;
        let unit = self.project.unit_system.label();

        let available = ui.available_size_before_wrap();
        let canvas_w = (available.x - 90.0).max(100.0);
        // Reserve the header, the three-line footer and the dimension arrows.
        // Too small a reserve and the footer is drawn below the panel clip.
        let canvas_h = (available.y - 150.0).max(100.0);
        let fit = (canvas_w / stock_w).min(canvas_h / stock_h).max(0.0001);
        let scale = (fit * self.canvas_zoom).max(0.0001);
        let scaled_w = stock_w * scale;
        let scaled_h = stock_h * scale;

        // Cap allocation width so zoom never pushes the panel wider than the
        // viewport; panning reveals the rest, vertical scroll handles height.
        let alloc_w = (scaled_w + 80.0).min(available.x.max(240.0));
        let alloc_h = scaled_h + 92.0;
        let (response, painter) = ui.allocate_painter(
            egui::Vec2::new(alloc_w, alloc_h),
            egui::Sense::click_and_drag(),
        );
        let response =
            response.on_hover_text("Scroll to zoom - right-drag to pan - double-click to reset");

        let center_x = response.rect.min.x + 70.0 + self.canvas_offset.x;
        let center_y = response.rect.min.y + 28.0 + self.canvas_offset.y;

        if response.double_clicked() {
            self.canvas_zoom = 1.0;
            self.canvas_offset = egui::Vec2::ZERO;
        }

        if response.hovered() {
            let scroll_y = ui.input(|i| i.raw_scroll_delta.y);
            if scroll_y != 0.0 {
                let zoom_factor = if scroll_y > 0.0 { 1.1 } else { 0.9 };
                self.canvas_zoom = (self.canvas_zoom * zoom_factor)
                    .clamp(crate::settings::ZOOM_MIN, crate::settings::ZOOM_MAX);
            }
        }

        // Right-drag pan. Once started it keeps tracking even when the pointer
        // leaves the canvas, and ends on button release anywhere.
        if !self.dragging_canvas
            && response.hovered()
            && ui.input(|i| i.pointer.button_pressed(egui::PointerButton::Secondary))
        {
            self.dragging_canvas = true;
            self.drag_start = ui.input(|i| i.pointer.hover_pos());
            self.offset_start = Some(self.canvas_offset);
        }
        if self.dragging_canvas {
            if ui.input(|i| i.pointer.button_down(egui::PointerButton::Secondary)) {
                if let (Some(start), Some(offset)) = (self.drag_start, self.offset_start) {
                    if let Some(current) = ui.input(|i| i.pointer.hover_pos()) {
                        self.canvas_offset = offset + (current - start);
                    }
                }
            } else {
                self.dragging_canvas = false;
                self.drag_start = None;
                self.offset_start = None;
            }
        }
        if self.dragging_canvas {
            response.clone().on_hover_cursor(egui::CursorIcon::Grabbing);
        } else if response.hovered() {
            response.clone().on_hover_cursor(egui::CursorIcon::Grab);
        }

        let sheet_rect = egui::Rect::from_min_size(
            egui::Pos2::new(center_x, center_y),
            egui::Vec2::new(scaled_w, scaled_h),
        );
        let outside_color = ui.visuals().text_color();
        let card_bg = ui.visuals().window_fill;
        painter.rect_stroke(sheet_rect, 2.0, egui::Stroke::new(2.0_f32, outside_color));

        Self::dimension_line(
            &painter,
            sheet_rect.left_top(),
            sheet_rect.right_top(),
            egui::Vec2::new(0.0, -16.0),
            &format!("{} {}", self.fmt_dim(sheet.sheet_width), unit),
            outside_color,
            card_bg,
            true,
        );
        Self::dimension_line(
            &painter,
            sheet_rect.left_top(),
            sheet_rect.left_bottom(),
            egui::Vec2::new(-34.0, 0.0),
            &format!("{} {}", self.fmt_dim(sheet.sheet_height), unit),
            outside_color,
            card_bg,
            true,
        );

        for cut in sheet.placed_cuts.iter() {
            let color = theme::canvas::part_color(cut.color_index);
            let rect = egui::Rect::from_min_size(
                egui::Pos2::new(
                    center_x + cut.x as f32 * scale,
                    center_y + cut.y as f32 * scale,
                ),
                egui::Vec2::new(cut.width as f32 * scale, cut.height as f32 * scale),
            );
            painter.rect_filled(rect, 2.0, color);
            painter.rect_stroke(
                rect,
                1.0,
                egui::Stroke::new(1.0_f32, theme::canvas::CUT_STROKE),
            );
            let dims = format!("{}x{}", self.fmt_dim(cut.width), self.fmt_dim(cut.height));
            let bw = rect.width();
            let bh = rect.height();
            // One ink for the whole cut: this used to be a pair of greys ten
            // levels apart, a hierarchy nobody could see and two values to keep
            // in step. The palette is light pastel in every slot, so a single
            // near-black clears AA everywhere - the test in `theme.rs` holds it.
            let ink = theme::canvas::CUT_INK;
            if bw >= 110.0 && bh >= 70.0 {
                painter.text(
                    rect.center(),
                    egui::Align2::CENTER_CENTER,
                    &cut.label,
                    egui::FontId::default(),
                    theme::brand::INK,
                );
                let w_text = self.fmt_dim(cut.width);
                let h_text = self.fmt_dim(cut.height);
                Self::dimension_line(
                    &painter,
                    egui::Pos2::new(rect.left() + 16.0, rect.top() + 9.0),
                    egui::Pos2::new(rect.right() - 5.0, rect.top() + 9.0),
                    egui::Vec2::ZERO,
                    &w_text,
                    ink,
                    color,
                    false,
                );
                let h_lw = theme::canvas::dim_plate_width(h_text.chars().count());
                let h_cx = (h_lw / 2.0 + 3.0).max(9.0);
                let h_top = rect.top() + 20.0;
                let h_bottom = rect.bottom() - 5.0;
                if h_bottom - h_top > 16.0 {
                    let line_x = rect.left() + 9.0;
                    painter.line_segment(
                        [
                            egui::Pos2::new(line_x, h_top),
                            egui::Pos2::new(line_x, h_bottom),
                        ],
                        egui::Stroke::new(1.0_f32, ink),
                    );
                    Self::arrow_head(
                        &painter,
                        egui::Pos2::new(line_x, h_top),
                        egui::Vec2::new(0.0, 1.0),
                        ink,
                    );
                    Self::arrow_head(
                        &painter,
                        egui::Pos2::new(line_x, h_bottom),
                        egui::Vec2::new(0.0, -1.0),
                        ink,
                    );
                    Self::dim_label(
                        &painter,
                        egui::Pos2::new(rect.left() + h_cx, (h_top + h_bottom) / 2.0),
                        &h_text,
                        ink,
                        color,
                    );
                }
            } else if bw > 42.0 && bh > 24.0 {
                if bh > 40.0 {
                    painter.text(
                        rect.center() - egui::Vec2::new(0.0, 9.0),
                        egui::Align2::CENTER_CENTER,
                        &cut.label,
                        egui::FontId::default(),
                        theme::brand::INK,
                    );
                    painter.text(
                        rect.center() + egui::Vec2::new(0.0, 9.0),
                        egui::Align2::CENTER_CENTER,
                        &dims,
                        egui::FontId::proportional(theme::text::MICRO),
                        ink,
                    );
                } else {
                    painter.text(
                        rect.center(),
                        egui::Align2::CENTER_CENTER,
                        &dims,
                        egui::FontId::proportional(theme::text::MICRO),
                        ink,
                    );
                }
            }
        }

        // The waste fill is translucent, so what the label has to clear is the
        // composite against the card the canvas is painted in - not the raw
        // tint. Reading `window_fill` rather than assuming a palette role keeps
        // the two in step if the card colour ever changes.
        let pal = self.pal();
        let waste_fill = theme::canvas::waste_over(ui.visuals().window_fill);
        let micro = egui::FontId::proportional(theme::text::MICRO);

        for rect in &sheet.waste_rects {
            let r = egui::Rect::from_min_size(
                egui::Pos2::new(
                    center_x + rect.x as f32 * scale,
                    center_y + rect.y as f32 * scale,
                ),
                egui::Vec2::new(rect.width as f32 * scale, rect.height as f32 * scale),
            );
            painter.rect_filled(r, 0.0, waste_fill);
            // The fill is deliberately faint - about 1.05:1 against a dark card -
            // so this dashed boundary is what actually marks the region, and it
            // is a palette token precisely so the contrast test can hold it to
            // the UI threshold.
            Self::dashed_rect(&painter, r, pal.canvas_waste_stroke, 1.0);
            if r.width() > 30.0 && r.height() > 15.0 {
                painter.text(
                    r.center(),
                    egui::Align2::CENTER_CENTER,
                    "WASTE",
                    micro.clone(),
                    pal.canvas_waste_label,
                );
            }
            if r.width() > 52.0 && r.height() > 30.0 {
                painter.text(
                    r.center() + egui::Vec2::new(0.0, 12.0),
                    egui::Align2::CENTER_CENTER,
                    format!("{}x{}", self.fmt_dim(rect.width), self.fmt_dim(rect.height)),
                    micro.clone(),
                    pal.canvas_waste_label,
                );
            }
        }

        for rect in &sheet.offcut_rects {
            let r = egui::Rect::from_min_size(
                egui::Pos2::new(
                    center_x + rect.x as f32 * scale,
                    center_y + rect.y as f32 * scale,
                ),
                egui::Vec2::new(rect.width as f32 * scale, rect.height as f32 * scale),
            );
            painter.rect_filled(r, 0.0, theme::canvas::OFFCUT_FILL);
            // The edge is the same deep green as the label, not the theme's
            // `success`: in dark mode the semantic success colour is a light
            // mint chosen to read on a dark panel, and against the pale fill it
            // is 1.6:1 - the border all but disappeared. In light mode the old
            // pairing cleared AA, so the defect was dark-only; the token test
            // now covers both. Offcut is a plot colour, fixed across themes for
            // the same reason the part fills are: the exports draw it too.
            painter.rect_stroke(
                r,
                0.0,
                egui::Stroke::new(1.0_f32, theme::canvas::OFFCUT_LABEL),
            );
            if r.width() > 30.0 && r.height() > 15.0 {
                painter.text(
                    r.center() - egui::Vec2::new(0.0, 8.0),
                    egui::Align2::CENTER_CENTER,
                    "OFFCUT",
                    micro.clone(),
                    theme::canvas::OFFCUT_LABEL,
                );
            }
            if r.width() > 58.0 && r.height() > 30.0 {
                painter.text(
                    r.center() + egui::Vec2::new(0.0, 7.0),
                    egui::Align2::CENTER_CENTER,
                    format!("{}x{}", self.fmt_dim(rect.width), self.fmt_dim(rect.height)),
                    micro.clone(),
                    theme::canvas::OFFCUT_LABEL,
                );
            }
        }

        // ---- footer ------------------------------------------------------
        // Three stacked lines. It used to be one left-aligned line of prose and
        // one right-aligned line of percentages sharing a y, which collided the
        // moment the sheet was narrower than the prose ("...reusable offcuts"
        // ran straight into "Used: 84.7%"), and a detail line that overflowed
        // the panel edge instead of truncating.
        let stock_area = (stock_w as f64) * (stock_h as f64);
        let font = egui::FontId::proportional(theme::text::CAPTION);
        let weak = self.pal().text_weak;
        let legend_y = center_y + scaled_h + theme::space::SNUG;
        let avail_w = scaled_w.max(180.0);
        let line_h = theme::text::CAPTION + 3.0;

        // Line 1: composition of this sheet. Each figure carries the colour of
        // the fill it describes, so the reader maps number to drawing by colour
        // rather than by remembering which of three grey numbers was which.
        let mut pen = center_x;
        for (i, (label, pct, colour)) in [
            (
                "Used",
                100.0 * sheet.used_area / stock_area,
                self.pal().text,
            ),
            (
                "Waste",
                100.0 * sheet.waste_area / stock_area,
                self.pal().danger,
            ),
            (
                "Offcut",
                100.0 * sheet.offcut_area / stock_area,
                self.pal().success,
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let text = if i == 0 {
                format!("{} {:.1}%", label, pct)
            } else {
                format!("   {} {:.1}%", label, pct)
            };
            let galley = ui
                .ctx()
                .fonts(|f| f.layout_no_wrap(text, font.clone(), colour));
            // Stop before the figure would overrun the sheet, so a zoomed-out
            // canvas drops figures instead of painting them outside the panel.
            if pen + galley.size().x > center_x + avail_w {
                break;
            }
            painter.galley(egui::pos2(pen, legend_y), galley.clone(), colour);
            pen += galley.size().x;
        }

        // Line 2: what separates an offcut from waste. Static per project, but
        // it is the only place the rule is visible next to the drawing, so it
        // stays - just on its own line where it cannot collide.
        let rule = format!(
            "Reusable offcut: at least {}x{}{}",
            self.fmt_dim(self.project.min_offcut_size),
            self.fmt_dim(self.project.min_offcut_size),
            unit
        );
        let rule = Self::ellipsise(ui.ctx(), &rule, &font, avail_w);
        let galley = ui
            .ctx()
            .fonts(|f| f.layout_no_wrap(rule, font.clone(), weak));
        painter.galley(egui::pos2(center_x, legend_y + line_h), galley, weak);

        // Line 3: the actual rectangles, with repeats collapsed. A sheet with ten
        // identical 600x4 strips reads "600x4 x10" rather than ten copies of the
        // same string, which is what made this line too wide to begin with.
        let dims = |rects: &[Rect]| -> String {
            let mut groups: Vec<(String, usize)> = Vec::new();
            for r in rects {
                let key = format!("{}x{}", self.fmt_dim(r.width), self.fmt_dim(r.height));
                match groups.iter_mut().find(|(k, _)| k.as_str() == key) {
                    Some((_, n)) => *n += 1,
                    None => groups.push((key, 1)),
                }
            }
            if groups.is_empty() {
                return "-".to_string();
            }
            groups
                .into_iter()
                .map(|(k, n)| {
                    if n == 1 {
                        k
                    } else {
                        format!("{} \u{00d7}{}", k, n)
                    }
                })
                .collect::<Vec<_>>()
                .join(", ")
        };
        let detail = format!(
            "Waste ({}): {}   \u{00b7}   Offcuts ({}): {}",
            sheet.waste_rects.len(),
            dims(&sheet.waste_rects),
            sheet.offcut_rects.len(),
            dims(&sheet.offcut_rects),
        );
        let detail = Self::ellipsise(ui.ctx(), &detail, &font, avail_w);
        let galley = ui.ctx().fonts(|f| f.layout_no_wrap(detail, font, weak));
        painter.galley(egui::pos2(center_x, legend_y + 2.0 * line_h), galley, weak);
    }

    /// Shorten `text` with an ellipsis until it fits `max_w`.
    ///
    /// Painter text neither wraps nor clips, so anything measured-free runs off
    /// the panel. Binary search on the character count, because the widths are
    /// not proportional to the count once mixed scripts are involved.
    fn ellipsise(ctx: &egui::Context, text: &str, font: &egui::FontId, max_w: f32) -> String {
        let width = |s: &str| {
            ctx.fonts(|f| {
                f.layout_no_wrap(s.to_owned(), font.clone(), egui::Color32::WHITE)
                    .size()
                    .x
            })
        };
        if width(text) <= max_w {
            return text.to_owned();
        }
        let chars: Vec<char> = text.chars().collect();
        let (mut lo, mut hi) = (0usize, chars.len());
        while lo < hi {
            let mid = (lo + hi).div_ceil(2);
            let candidate: String = chars[..mid].iter().collect::<String>() + "\u{2026}";
            if width(&candidate) <= max_w {
                lo = mid;
            } else {
                hi = mid - 1;
            }
        }
        chars[..lo].iter().collect::<String>() + "\u{2026}"
    }
}

// ---------------------------------------------------------------- settings & exports

impl MaterialCutApp {
    fn render_settings_panel(&mut self, ui: &mut egui::Ui) {
        ui.heading("Preferences");
        ui.separator();
        ui.label("Theme:");
        ui.horizontal(|ui| {
            if let Some(mode) = segmented(
                ui,
                self.pal(),
                self.theme,
                &[(ThemeMode::Dark, "Dark"), (ThemeMode::Light, "Light")],
            ) {
                self.theme = mode;
            }
        });
        ui.separator();
        ui.label("Unit system:");
        ui.horizontal(|ui| {
            if let Some(unit) = segmented(
                ui,
                self.pal(),
                self.project.unit_system,
                &[
                    (UnitSystem::Metric, "Metric (mm)"),
                    (UnitSystem::Imperial, "Imperial (in)"),
                ],
            ) {
                self.set_unit_system(unit);
            }
        });
        ui.separator();
        ui.checkbox(&mut self.auto_calculate, "Auto-calculate on change");
        ui.separator();
        ui.label(
            egui::RichText::new("Keyboard shortcuts")
                .strong()
                .size(theme::text::BODY),
        );
        egui::Grid::new("shortcut_grid")
            .num_columns(2)
            .spacing([16.0, 4.0])
            .show(ui, |ui| {
                for (keys, action) in [
                    ("Ctrl+N", "New project"),
                    ("Ctrl+O", "Open project"),
                    ("Ctrl+S", "Save project"),
                    ("Ctrl+P", "Print report"),
                    ("Ctrl+Enter", "Calculate now"),
                    ("Esc", "Close dialog"),
                ] {
                    ui.label(egui::RichText::new(keys).weak());
                    ui.label(action);
                    ui.end_row();
                }
            });
        ui.separator();
        ui.label(
            egui::RichText::new(format!(
                "HighBlossom Pty Ltd - Material Cut v{}",
                env!("CARGO_PKG_VERSION")
            ))
            .weak()
            .size(theme::text::CAPTION),
        );
        ui.add_space(theme::space::SNUG);
        if ui.button("Close").clicked() {
            self.show_settings = false;
        }
    }

    fn export_csv(&mut self) {
        self.ensure_calculated();
        let result = self.calculation_result.as_ref().unwrap();
        if let Some(path) = self
            .file_dialog()
            .add_filter("CSV", &["csv"])
            .set_file_name("cut_list.csv")
            .save_file()
        {
            match export_cut_list_csv(result, &path) {
                Ok(()) => self.set_status(format!("Exported CSV: {}", path.display())),
                Err(e) => self.set_error(format!("CSV export error: {}", e)),
            }
            self.remember_dir(&path);
        }
    }

    fn export_stock_csv(&mut self) {
        self.ensure_calculated();
        let result = self.calculation_result.as_ref().unwrap();
        if let Some(path) = self
            .file_dialog()
            .add_filter("CSV", &["csv"])
            .set_file_name("stock_summary.csv")
            .save_file()
        {
            match export_stock_summary_csv(result, &path) {
                Ok(()) => self.set_status(format!("Exported stock summary: {}", path.display())),
                Err(e) => self.set_error(format!("CSV export error: {}", e)),
            }
            self.remember_dir(&path);
        }
    }

    fn export_svg(&mut self) {
        self.ensure_calculated();
        let result = self.calculation_result.as_ref().unwrap();
        if let Some(path) = self
            .file_dialog()
            .add_filter("SVG", &["svg"])
            .set_file_name("layout.svg")
            .save_file()
        {
            match export_layout_svg(result, self.project.unit_system.label(), &path) {
                Ok(()) => self.set_status(format!("Exported SVG: {}", path.display())),
                Err(e) => self.set_error(format!("SVG export error: {}", e)),
            }
            self.remember_dir(&path);
        }
    }

    fn export_html(&mut self) {
        self.ensure_calculated();
        let result = self.calculation_result.as_ref().unwrap();
        if let Some(path) = self
            .file_dialog()
            .add_filter("HTML", &["html"])
            .set_file_name("report.html")
            .save_file()
        {
            match export_report_html(result, &self.project, &path) {
                Ok(()) => self.set_status(format!("Exported HTML: {}", path.display())),
                Err(e) => self.set_error(format!("HTML export error: {}", e)),
            }
            self.remember_dir(&path);
        }
    }

    fn export_pdf(&mut self) {
        self.ensure_calculated();
        let result = self.calculation_result.as_ref().unwrap();
        if let Some(path) = self
            .file_dialog()
            .add_filter("PDF", &["pdf"])
            .set_file_name("cut_report.pdf")
            .save_file()
        {
            let result = result.clone();
            let project = self.project.clone();
            // Before the closure: it moves `path` into the worker thread.
            self.remember_dir(&path);
            self.run_background("Generating PDF report…", move || {
                export_report_pdf(&result, &project, &path)
                    .map(|_| format!("Exported PDF: {}", path.display()))
                    .map_err(|e| format!("PDF export error: {}", e))
            });
        }
    }

    fn export_excel(&mut self) {
        self.ensure_calculated();
        let result = self.calculation_result.as_ref().unwrap();
        if let Some(path) = self
            .file_dialog()
            .add_filter("Excel Workbook", &["xlsx"])
            .set_file_name("cut_report.xlsx")
            .save_file()
        {
            let result = result.clone();
            let project = self.project.clone();
            // Before the closure: it moves `path` into the worker thread.
            self.remember_dir(&path);
            self.run_background("Generating Excel workbook…", move || {
                export_workbook_xlsx(&result, &project, &path)
                    .map(|_| format!("Exported Excel: {}", path.display()))
                    .map_err(|e| format!("Excel export error: {}", e))
            });
        }
    }

    fn print_report(&mut self) {
        self.ensure_calculated();
        let result = self.calculation_result.as_ref().unwrap().clone();
        let project = self.project.clone();
        self.run_background(
            "Generating PDF report and sending it to the printer…",
            move || print_report(&result, &project),
        );
    }
}
#[cfg(test)]
mod tests {
    // Tests set one or two fields on a default app; the struct-update rewrite clippy
    // wants is longer and less readable than the assignment.
    #![allow(clippy::field_reassign_with_default)]

    use super::*;

    /// The guard is the only thing standing between a mis-click and lost work, so it
    /// is tested without a UI: `request` is pure state manipulation.
    #[test]
    fn a_dirty_project_holds_the_action_back() {
        let mut app = MaterialCutApp::default();
        app.project_dirty = true;

        app.request(PendingAction::Exit);

        assert!(app.pending_confirm.is_some(), "the action must be held");
        assert!(!app.exit_confirmed, "the window must not close yet");
    }

    #[test]
    fn a_clean_project_runs_the_action_immediately() {
        let mut app = MaterialCutApp::default();
        assert!(!app.project_dirty);

        app.request(PendingAction::Exit);

        assert!(app.pending_confirm.is_none(), "nothing to ask about");
        assert!(app.exit_confirmed, "the action should have gone through");
    }

    fn project_with_qty(qty: u32) -> Project {
        let mut p = Project::new();
        p.stock = vec![StockSheet::new("S-001".into(), 1000.0, 1000.0, qty)];
        p
    }

    #[test]
    fn closing_a_clean_project_returns_to_the_welcome_screen() {
        let mut app = MaterialCutApp::default();
        app.project = project_with_qty(5);
        app.project_path = Some(PathBuf::from("somewhere.hgb"));
        app.project_dirty = false;
        app.saved_project = Some(app.project.clone());
        app.calculation_result = Some(calculate(&app.project));

        app.close_project();

        // The welcome page is what the window shows while the project is empty.
        assert!(app.project.stock.is_empty() && app.project.parts.is_empty());
        assert!(app.project_path.is_none());
        assert!(!app.project_dirty);
        assert!(app.calculation_result.is_none());
        assert!(!app.history.can_undo());
    }

    #[test]
    fn closing_a_dirty_project_asks_first() {
        let mut app = MaterialCutApp::default();
        app.project = project_with_qty(5);
        app.project_dirty = true;

        app.close_project();

        assert!(
            matches!(app.pending_confirm, Some(PendingAction::CloseProject)),
            "the unsaved-changes prompt must come before the project goes"
        );
        assert!(!app.project.stock.is_empty(), "nothing was closed yet");
    }

    #[test]
    fn closing_the_welcome_screen_is_a_no_op() {
        let mut app = MaterialCutApp::default();
        app.status_message = "something the user should keep seeing".to_string();

        app.close_project();

        assert!(app.pending_confirm.is_none(), "nothing to ask about");
        assert!(
            app.status_message.contains("keep seeing"),
            "a no-op must not rewrite the status line"
        );
    }

    #[test]
    fn a_stale_calculation_cannot_land_after_close() {
        let mut app = MaterialCutApp::default();
        app.project = project_with_qty(5);
        let ctx = egui::Context::default();
        app.start_calculation(&ctx);
        let seq_at_close = app.calc_seq;

        app.close_project();

        assert!(app.calc_task.is_none());
        // `close_project_now` bumps the sequence past whatever the worker holds,
        // so a result landing later is dropped rather than applied.
        assert!(app.calc_seq != seq_at_close);
    }

    /// Record as if the coalescing window had elapsed between calls.
    fn record_separately(h: &mut History, p: Project) {
        h.last_at = None;
        h.record(p);
    }

    #[test]
    fn undo_restores_the_state_before_the_edit() {
        let mut h = History::default();
        record_separately(&mut h, project_with_qty(1));
        record_separately(&mut h, project_with_qty(2));

        let restored = h.undo(&project_with_qty(3)).expect("one step back");
        assert_eq!(restored.stock[0].qty_available, 2);
        let restored = h.undo(&restored).expect("two steps back");
        assert_eq!(restored.stock[0].qty_available, 1);
        assert!(!h.can_undo());
    }

    #[test]
    fn a_burst_of_edits_is_one_undo_step() {
        let mut h = History::default();
        h.record(project_with_qty(1));
        // Same burst: these are the intermediate states of one typed number.
        h.record(project_with_qty(2));
        h.record(project_with_qty(3));
        assert_eq!(h.undo.len(), 1);

        let restored = h.undo(&project_with_qty(4)).expect("one step back");
        assert_eq!(
            restored.stock[0].qty_available, 1,
            "back to before the burst"
        );
    }

    #[test]
    fn redo_walks_forward_again_and_is_dropped_by_a_new_edit() {
        let mut h = History::default();
        record_separately(&mut h, project_with_qty(1));
        record_separately(&mut h, project_with_qty(2));

        let back = h.undo(&project_with_qty(3)).expect("undo");
        assert!(h.can_redo());
        let forward = h.redo(&back).expect("redo");
        assert_eq!(forward.stock[0].qty_available, 3);

        let back = h.undo(&forward).expect("undo again");
        record_separately(&mut h, back);
        assert!(!h.can_redo(), "a new edit invalidates the redo stack");
    }

    #[test]
    fn history_is_bounded_by_step_count() {
        let mut h = History::default();
        for i in 0..(MAX_STEPS + 25) {
            record_separately(&mut h, project_with_qty(i as u32));
        }
        assert_eq!(
            h.undo.len(),
            MAX_STEPS,
            "old steps are dropped, not accumulated"
        );
    }

    #[test]
    fn undoing_back_to_the_saved_project_clears_the_dirty_flag() {
        let mut app = MaterialCutApp::default();
        app.project = project_with_qty(1);
        app.saved_project = Some(app.project.clone());
        app.project_dirty = false;

        // Simulate one edit: capture, mutate, finish the frame.
        app.pre_edit = Some(app.project.clone());
        app.project.stock[0].qty_available = 5;
        app.end_edit_frame();
        assert!(app.project_dirty, "the edit is a real change");

        app.undo();
        assert!(
            !app.project_dirty,
            "back at the saved state, so nothing to save"
        );
        assert_eq!(app.project.stock[0].qty_available, 1);
    }

    /// The frame hook is what makes undo catch every edit site, so it is exercised
    /// against a real `egui::Context` rather than by calling `record` directly.
    #[test]
    fn a_click_captures_the_project_before_a_panel_can_change_it() {
        let ctx = egui::Context::default();
        let mut app = MaterialCutApp::default();
        app.project = project_with_qty(1);

        let mut input = egui::RawInput::default();
        input.events.push(egui::Event::PointerButton {
            pos: egui::Pos2::ZERO,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        });

        let _ = ctx.run(input, |ctx| {
            app.begin_edit_frame(ctx);
            // Stand-in for what a panel does on that click.
            app.project.stock[0].qty_available = 7;
            app.end_edit_frame();
        });

        assert!(
            app.history.can_undo(),
            "the click should have captured the prior state"
        );
        app.undo();
        assert_eq!(app.project.stock[0].qty_available, 1);
    }

    /// No input means nothing can have changed, so idle frames must not grow history.
    #[test]
    fn an_idle_frame_records_nothing() {
        let ctx = egui::Context::default();
        let mut app = MaterialCutApp::default();
        app.project = project_with_qty(1);
        app.saved_project = Some(app.project.clone());
        app.project_dirty = false;

        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            app.begin_edit_frame(ctx);
            app.end_edit_frame();
        });

        assert!(!app.history.can_undo());
        assert!(!app.project_dirty);
    }

    /// Opening a different project must be held too, not just closing.
    #[test]
    fn opening_another_project_is_also_guarded() {
        let mut app = MaterialCutApp::default();
        app.project_dirty = true;

        app.request(PendingAction::OpenPath(PathBuf::from("somewhere.hgb")));

        match &app.pending_confirm {
            Some(PendingAction::OpenPath(p)) => assert_eq!(p, &PathBuf::from("somewhere.hgb")),
            other => panic!("expected the open to be held, got {:?}", other),
        }
    }

    // ---- calculation off the UI thread ----

    /// Pump the poll loop until the worker reports back, so the test does not race it.
    fn wait_for_calc(ctx: &egui::Context, app: &mut MaterialCutApp) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while app.calc_task.is_some() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(2));
            app.poll_calc_task(ctx);
        }
        assert!(app.calc_task.is_none(), "the worker should have finished");
    }

    /// A run started before the inputs changed again must not paint over the newer
    /// answer. The id is the only thing distinguishing the two.
    #[test]
    fn a_superseded_calculation_is_discarded() {
        let ctx = egui::Context::default();
        let mut app = MaterialCutApp::default();

        let (tx, rx) = std::sync::mpsc::channel();
        tx.send(calculate(&app.project)).expect("send");
        app.calc_task = Some(CalcTask { id: 1, rx });
        app.calc_seq = 2;

        app.poll_calc_task(&ctx);

        assert!(app.calc_task.is_none(), "the run is finished either way");
        assert!(
            app.calculation_result.is_none(),
            "a stale answer must not be applied"
        );
    }

    #[test]
    fn the_current_calculation_is_applied() {
        let ctx = egui::Context::default();
        let mut app = MaterialCutApp::default();
        app.needs_recalculate = true;

        let (tx, rx) = std::sync::mpsc::channel();
        tx.send(calculate(&app.project)).expect("send");
        app.calc_task = Some(CalcTask { id: 7, rx });
        app.calc_seq = 7;

        app.poll_calc_task(&ctx);

        assert!(app.calculation_result.is_some(), "the answer is adopted");
        assert!(!app.needs_recalculate, "results are now current");
    }

    #[test]
    fn an_explicit_request_covers_the_pending_change() {
        let ctx = egui::Context::default();
        let mut app = MaterialCutApp::default();
        app.mark_inputs_changed();

        app.request_recalculate(&ctx);

        assert!(app.calc_task.is_some(), "a worker was started");
        assert!(
            !app.needs_recalculate,
            "the snapshot taken is what is being computed"
        );
        assert_eq!(app.calc_seq, 1);
    }

    /// End-to-end through the real channel, because the tests above only prove the
    /// state machine and could pass with a worker that never sends anything.
    #[test]
    fn a_background_calculation_reaches_the_ui() {
        let ctx = egui::Context::default();
        let mut app = MaterialCutApp::default();
        app.project = project_with_qty(4);
        app.mark_inputs_changed();

        app.request_recalculate(&ctx);
        wait_for_calc(&ctx, &mut app);

        assert!(app.calculation_result.is_some(), "the answer landed");
        assert!(!app.needs_recalculate);
    }

    /// Each run allocates the packer's working set, so overlapping runs would
    /// multiply peak memory to produce an answer that is already stale.
    #[test]
    fn a_request_during_a_run_waits_instead_of_starting_a_second_worker() {
        let ctx = egui::Context::default();
        let mut app = MaterialCutApp::default();

        app.request_recalculate(&ctx);
        assert_eq!(app.calc_seq, 1, "the first request started a run");

        app.request_recalculate(&ctx);

        assert!(app.calc_wanted, "the second request is remembered");
        assert_eq!(app.calc_seq, 1, "but no second worker was started");
    }

    #[test]
    fn a_queued_request_runs_after_the_current_one_finishes() {
        let ctx = egui::Context::default();
        let mut app = MaterialCutApp::default();
        app.request_recalculate(&ctx);
        app.request_recalculate(&ctx);

        wait_for_calc(&ctx, &mut app);
        assert!(app.calc_wanted, "still queued after the first run");
        app.tick_calculation(&ctx);

        assert!(app.calc_task.is_some(), "the queued request starts now");
        assert_eq!(app.calc_seq, 2);
        wait_for_calc(&ctx, &mut app);
    }

    #[test]
    fn auto_calculate_waits_for_the_input_to_settle() {
        let ctx = egui::Context::default();
        let mut app = MaterialCutApp::default();
        app.auto_calculate = true;
        app.calculation_result = Some(calculate(&app.project));
        app.mark_inputs_changed();

        app.tick_calculation(&ctx);

        assert!(app.calc_task.is_none(), "the debounce has not expired yet");
        assert!(app.needs_recalculate, "still stale, still pending");
    }

    #[test]
    fn with_auto_off_a_stale_result_is_left_alone() {
        let ctx = egui::Context::default();
        let mut app = MaterialCutApp::default();
        app.auto_calculate = false;
        app.calculation_result = Some(calculate(&app.project));
        app.mark_inputs_changed();

        app.tick_calculation(&ctx);

        assert!(app.calc_task.is_none(), "no background work");
        assert!(app.needs_recalculate, "the user is told results are stale");
    }

    /// With auto off, a project that has never been calculated still gets a first
    /// answer - otherwise opening a file would show an empty canvas.
    #[test]
    fn a_missing_result_is_filled_in_even_with_auto_off() {
        let ctx = egui::Context::default();
        let mut app = MaterialCutApp::default();
        app.auto_calculate = false;
        app.calculation_result = None;
        app.mark_inputs_changed();
        app.inputs_changed_at = None; // long settled

        app.tick_calculation(&ctx);

        assert!(app.calc_task.is_some(), "the first answer must be produced");
    }
}

/// Write an egui framebuffer to a PNG.
///
/// Lives here rather than in `io.rs` because it is a debugging aid for this
/// module, not part of the project file format.
fn write_screenshot_png(path: &Path, image: &egui::ColorImage) -> Result<(), String> {
    let [w, h] = image.size;
    if w == 0 || h == 0 {
        return Err("the window reported an empty framebuffer".to_string());
    }
    let mut rgba = Vec::with_capacity(w * h * 4);
    for px in &image.pixels {
        rgba.extend_from_slice(&[px.r(), px.g(), px.b(), px.a()]);
    }
    let file = std::fs::File::create(path).map_err(|e| format!("create: {}", e))?;
    let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), w as u32, h as u32);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder
        .write_header()
        .map_err(|e| format!("header: {}", e))?;
    writer
        .write_image_data(&rgba)
        .map_err(|e| format!("write: {}", e))?;
    Ok(())
}

#[cfg(test)]
mod fixture {
    use super::*;
    #[test]
    fn write_manual_check_fixture() {
        let mut p = Project::new();
        p.stock = vec![StockSheet::new("S-001".into(), 2440.0, 1220.0, 10)];
        p.parts = vec![
            Part::new("Door".into(), 600.0, 400.0, 8),
            Part::new("Shelf".into(), 500.0, 300.0, 12),
        ];
        p.kerf = 4.0;
        p.min_offcut_size = 300.0;
        let r = calculate(&p);
        for s in &r.sheets {
            let area = s.sheet_width * s.sheet_height;
            eprintln!(
                "sheet {} used {:.0} ({:.1}%) waste {:.0} ({:.1}%) offcut {:.0} ({:.1}%) sum {:.1}%",
                s.sheet_index,
                s.used_area,
                100.0 * s.used_area / area,
                s.waste_area,
                100.0 * s.waste_area / area,
                s.offcut_area,
                100.0 * s.offcut_area / area,
                100.0 * (s.used_area + s.waste_area + s.offcut_area) / area,
            );
        }
        crate::io::save_project(&p, Some(&r), &PathBuf::from(".fixture.hgb")).unwrap();
    }
}
