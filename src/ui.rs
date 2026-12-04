use crate::io::{
    export_cut_list_csv, export_layout_svg, export_report_html, export_report_pdf,
    export_stock_summary_csv, export_workbook_xlsx, load_preview, load_project, print_report,
    save_project,
};
use crate::model::{
    CalculationResult, Part, Project, SheetPolicy, StockSheet, UnitSystem, MAX_DIMENSION,
    MAX_PART_QUANTITY, MAX_STOCK_QUANTITY,
};
use crate::packer::calculate;
use eframe::egui;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

// ---------------------------------------------------------------- brand palette
// HighBlossom: crimson + silver diamonds on ink / porcelain.

const CRIMSON: egui::Color32 = egui::Color32::from_rgb(0xC2, 0x22, 0x3A);
const CRIMSON_BRIGHT: egui::Color32 = egui::Color32::from_rgb(0xE0, 0x32, 0x4B);
const CRIMSON_DEEP: egui::Color32 = egui::Color32::from_rgb(0x8F, 0x10, 0x24);
const SILVER: egui::Color32 = egui::Color32::from_rgb(0xAB, 0xAD, 0xB5);
const INK: egui::Color32 = egui::Color32::from_rgb(0x17, 0x18, 0x1C);
const STEEL: egui::Color32 = egui::Color32::from_rgb(0x7C, 0x8A, 0xA0);
const GREEN: egui::Color32 = egui::Color32::from_rgb(0x1F, 0xA4, 0x63);
const AMBER: egui::Color32 = egui::Color32::from_rgb(0xF5, 0x9E, 0x0B);
/// Semantic danger shares the brand crimson family.
const RED: egui::Color32 = CRIMSON_BRIGHT;

/// Cut-part fills. Trimmed hex so `from_hex` parses (trailing spaces broke this).
const COLOR_PALETTE: [&str; 8] = [
    "#CBBEEB", "#FFDFBA", "#FFFFBA", "#C7CEEA", "#E2D5F1", "#BAE1FF", "#D0C4DF", "#F2C6E7",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemeMode {
    Dark,
    Light,
}

impl ThemeMode {
    fn toggle(self) -> Self {
        match self {
            ThemeMode::Dark => ThemeMode::Light,
            ThemeMode::Light => ThemeMode::Dark,
        }
    }
    fn label(self) -> &'static str {
        match self {
            ThemeMode::Dark => "Dark",
            ThemeMode::Light => "Light",
        }
    }
}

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
        Self {
            // Fresh, fully empty project on every launch
            project: Project::new(),
            calculation_result: None,
            auto_calculate: true,
            needs_recalculate: true,
            selected_sheet: None,
            canvas_offset: egui::Vec2::ZERO,
            canvas_zoom: 1.0,
            dragging_canvas: false,
            drag_start: None,
            offset_start: None,
            show_settings: false,
            status_message: "Welcome - create a new project to get started".to_string(),
            status_is_error: false,
            project_path: None,
            project_dirty: false,
            window_title: String::new(),
            theme: ThemeMode::Dark,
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
            // The close itself is sent from `update`, so the window cannot disappear
            // from under the confirmation dialog.
            PendingAction::Exit => self.exit_confirmed = true,
        }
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
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("HighBlossom Glass Project", &["hgb"])
            .add_filter("Legacy RON Project", &["ron"])
            .pick_file()
        {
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
        let Some(path) = rfd::FileDialog::new()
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

    fn visuals(&self) -> egui::Visuals {
        let mut v = match self.theme {
            ThemeMode::Dark => egui::Visuals::dark(),
            ThemeMode::Light => egui::Visuals::light(),
        };
        let accent = self.accent();
        match self.theme {
            ThemeMode::Dark => {
                v.panel_fill = egui::Color32::from_rgb(0x1C, 0x1D, 0x23);
                v.window_fill = egui::Color32::from_rgb(0x23, 0x24, 0x2B);
                v.extreme_bg_color = egui::Color32::from_rgb(0x14, 0x15, 0x1A);
                v.faint_bg_color = egui::Color32::from_rgb(0x2A, 0x2B, 0x33);
                v.override_text_color = Some(egui::Color32::from_rgb(0xED, 0xEE, 0xF1));
                v.widgets.noninteractive.bg_stroke =
                    egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(0x3B, 0x3C, 0x46));
                v.widgets.inactive.bg_fill = egui::Color32::from_rgb(0x2B, 0x2C, 0x34);
                v.widgets.hovered.bg_fill = egui::Color32::from_rgb(0x35, 0x36, 0x40);
                v.widgets.active.bg_fill = accent;
            }
            ThemeMode::Light => {
                v.panel_fill = egui::Color32::from_rgb(0xF4, 0xF4, 0xF7);
                v.window_fill = egui::Color32::from_rgb(0xFF, 0xFF, 0xFF);
                v.extreme_bg_color = egui::Color32::from_rgb(0xFF, 0xFF, 0xFF);
                v.faint_bg_color = egui::Color32::from_rgb(0xEC, 0xEC, 0xF1);
                v.override_text_color = Some(INK);
                v.widgets.noninteractive.bg_stroke =
                    egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(0xD9, 0xDA, 0xE1));
                v.widgets.inactive.bg_fill = egui::Color32::from_rgb(0xEF, 0xEF, 0xF3);
                v.widgets.hovered.bg_fill = egui::Color32::from_rgb(0xE5, 0xE5, 0xEB);
                v.widgets.active.bg_fill = accent;
            }
        }
        v.selection.bg_fill = accent;
        v.selection.stroke = egui::Stroke::new(1.0_f32, egui::Color32::WHITE);
        v.hyperlink_color = accent;
        for w in [
            &mut v.widgets.noninteractive,
            &mut v.widgets.inactive,
            &mut v.widgets.hovered,
            &mut v.widgets.active,
            &mut v.widgets.open,
        ] {
            w.rounding = egui::Rounding::same(6.0);
        }
        v
    }

    fn apply_theme(&self, ctx: &egui::Context) {
        let mut style = (*ctx.style()).clone();
        style.spacing.item_spacing = egui::vec2(10.0, 8.0);
        style.spacing.button_padding = egui::vec2(10.0, 5.0);
        style.spacing.menu_margin = egui::Margin::symmetric(8.0, 6.0);
        style.spacing.window_margin = egui::Margin::same(14.0);
        style.visuals = self.visuals();
        ctx.set_style(style);
    }

    fn accent(&self) -> egui::Color32 {
        match self.theme {
            ThemeMode::Dark => CRIMSON_BRIGHT,
            ThemeMode::Light => CRIMSON,
        }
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
        let (n, o, s, p, enter, esc, undo, redo) = ctx.input_mut(|i| {
            let cmd = egui::Modifiers::COMMAND;
            let cmd_shift = cmd | egui::Modifiers::SHIFT;
            (
                i.consume_shortcut(&egui::KeyboardShortcut::new(cmd, egui::Key::N)),
                i.consume_shortcut(&egui::KeyboardShortcut::new(cmd, egui::Key::O)),
                i.consume_shortcut(&egui::KeyboardShortcut::new(cmd, egui::Key::S)),
                i.consume_shortcut(&egui::KeyboardShortcut::new(cmd, egui::Key::P)),
                i.consume_shortcut(&egui::KeyboardShortcut::new(cmd, egui::Key::Enter)),
                i.consume_key(egui::Modifiers::NONE, egui::Key::Escape),
                i.consume_shortcut(&egui::KeyboardShortcut::new(cmd, egui::Key::Z)),
                // Ctrl+Shift+Z is the habit on Windows; Ctrl+Y is the older one.
                i.consume_shortcut(&egui::KeyboardShortcut::new(cmd_shift, egui::Key::Z))
                    || i.consume_shortcut(&egui::KeyboardShortcut::new(cmd, egui::Key::Y)),
            )
        });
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
    fn brand_mark(painter: &egui::Painter, center: egui::Pos2, half: f32) {
        let off = half * 0.26;
        let corner = half * 0.17;
        let sw = (half * 0.10).max(1.2);
        Self::stroke_closed(
            painter,
            &Self::diamond_pts(center - egui::vec2(off, 0.0), half, corner),
            egui::Stroke::new(sw, SILVER),
        );
        Self::stroke_closed(
            painter,
            &Self::diamond_pts(center + egui::vec2(off, 0.0), half, corner),
            egui::Stroke::new(sw, CRIMSON),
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
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }

        if let Some(path) = self.pending_open.take() {
            self.open_path(path);
        }
        // Must run before any panel can mutate the project.
        self.begin_edit_frame(ctx);
        self.apply_theme(ctx);
        self.refresh_window_title(ctx);
        self.handle_shortcuts(ctx);
        self.poll_busy_task(ctx);
        self.poll_calc_task(ctx);
        self.tick_calculation(ctx);

        // ---- Branded header ----
        egui::TopBottomPanel::top("header_bar")
            .frame(
                egui::Frame::none()
                    .fill(self.visuals().extreme_bg_color)
                    .inner_margin(egui::Margin::symmetric(12.0, 8.0)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    let (mark, _) =
                        ui.allocate_exact_size(egui::vec2(30.0, 30.0), egui::Sense::hover());
                    Self::brand_mark(ui.painter(), mark.center(), 13.0);
                    ui.vertical(|ui| {
                        ui.label(
                            egui::RichText::new("HIGH BLOSSOM GLASS")
                                .strong()
                                .size(15.0)
                                .color(ui.visuals().text_color()),
                        );
                        ui.label(
                            egui::RichText::new("Material Cut - Glass Cutting Optimizer")
                                .weak()
                                .size(10.5),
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
                        let new_btn =
                            egui::Button::new(egui::RichText::new("New Project").strong())
                                .fill(self.accent())
                                .rounding(6.0);
                        if ui
                            .add(new_btn)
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
                    .fill(self.visuals().extreme_bg_color)
                    .inner_margin(egui::Margin::symmetric(12.0, 6.0)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    if let Some(task) = &self.busy_task {
                        ui.spinner();
                        ui.label(egui::RichText::new(&task.label).size(12.0).weak());
                    } else if self.calc_task.is_some() {
                        ui.spinner();
                        ui.label(
                            egui::RichText::new("Calculating layout...")
                                .size(12.0)
                                .weak(),
                        );
                    } else {
                        let msg = egui::RichText::new(&self.status_message).size(12.0);
                        if self.status_is_error {
                            ui.colored_label(RED, msg);
                        } else {
                            ui.label(msg);
                        }
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.separator();
                        ui.label(
                            egui::RichText::new(format!(
                                "Unit: {}",
                                self.project.unit_system.label()
                            ))
                            .weak()
                            .size(12.0),
                        );
                        ui.separator();
                        ui.label(
                            egui::RichText::new(format!(
                                "Stock lines: {}",
                                self.project.stock.len()
                            ))
                            .weak()
                            .size(12.0),
                        );
                        ui.separator();
                        ui.label(
                            egui::RichText::new(format!("Parts: {}", self.project.parts.len()))
                                .weak()
                                .size(12.0),
                        );
                    });
                });
            });

        egui::SidePanel::left("inputs_panel")
            .exact_width(430.0)
            .resizable(true)
            .show(ctx, |ui| self.render_inputs_panel(ui));

        egui::CentralPanel::default().show(ctx, |ui| {
            if self.project.stock.is_empty() && self.project.parts.is_empty() {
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
                ui.add_space(4.0);
                ui.label(
                    egui::RichText::new(match action {
                        PendingAction::Exit => "Save them before closing?",
                        _ => "Save them before opening something else?",
                    })
                    .weak(),
                );
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    let save_label = if can_save_in_place {
                        "Save and continue"
                    } else {
                        "Save as..."
                    };
                    let save = egui::Button::new(egui::RichText::new(save_label).strong())
                        .fill(self.accent());
                    if ui.add(save).clicked() {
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
        let height = ui.available_height();
        ui.vertical_centered(|ui| {
            ui.add_space(height * 0.14);
            let (mark, _) = ui.allocate_exact_size(egui::vec2(120.0, 120.0), egui::Sense::hover());
            Self::brand_mark(ui.painter(), mark.center(), 46.0);
            ui.add_space(10.0);
            ui.label(egui::RichText::new("HIGH BLOSSOM GLASS").strong().size(24.0));
            ui.add_space(4.0);
            ui.label(
                egui::RichText::new("Material Cut - Glass Cutting Optimizer")
                    .weak()
                    .size(13.0),
            );
            ui.add_space(6.0);
            ui.label(
                egui::RichText::new(
                    "Define your stock sheets, cutting settings and required cuts to optimize a layout.",
                )
                .weak()
                .size(12.0),
            );
            ui.add_space(24.0);
            ui.horizontal(|ui| {
                ui.add_space((ui.available_width() - 330.0).max(0.0) / 2.0);
                let btn = egui::Button::new(egui::RichText::new("New Project").size(16.0).strong())
                    .fill(self.accent())
                    .rounding(8.0)
                    .min_size(egui::vec2(170.0, 42.0));
                if ui.add(btn).clicked() {
                    self.open_new_project_dialog();
                }
                if ui
                    .add(egui::Button::new("Open project...").min_size(egui::vec2(140.0, 42.0)))
                    .on_hover_text("Open an existing .hgb project (Ctrl+O)")
                    .clicked()
                {
                    self.open_project_file();
                }
            });
            ui.add_space(26.0);
            ui.horizontal_wrapped(|ui| {
                let indent = (ui.available_width() - 580.0).max(0.0) / 2.0;
                ui.add_space(indent);
                for (n, t, d) in [
                    ("1", "Define stock", "Sheet sizes and quantities on hand"),
                    ("2", "Add cuts", "Labels, sizes and quantities"),
                    ("3", "Calculate", "Review layout, waste and orders"),
                ] {
                    egui::Frame::none()
                        .fill(ui.visuals().window_fill)
                        .rounding(6.0)
                        .stroke(ui.visuals().widgets.noninteractive.bg_stroke)
                        .inner_margin(egui::Margin::same(10.0))
                        .show(ui, |ui| {
                            ui.set_min_size(egui::vec2(178.0, 60.0));
                            ui.horizontal(|ui| {
                                Self::step_badge(ui, n);
                                ui.strong(t);
                            });
                            ui.label(egui::RichText::new(d).weak().size(11.0));
                        });
                }
            });
            self.render_recent_gallery(ui);
        });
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

        ui.add_space(30.0);
        ui.label(egui::RichText::new("Recent projects").strong().size(14.0));
        ui.add_space(8.0);
        let mut to_open: Option<PathBuf> = None;
        ui.horizontal_wrapped(|ui| {
            for path in &self.recent {
                let Some(Some(card)) = self.recent_cards.get(path) else {
                    continue;
                };
                let name = path
                    .file_stem()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| path.display().to_string());
                let resp = egui::Frame::none()
                    .fill(ui.visuals().window_fill)
                    .rounding(8.0)
                    .stroke(ui.visuals().widgets.noninteractive.bg_stroke)
                    .inner_margin(egui::Margin::same(8.0))
                    .show(ui, |ui| {
                        ui.set_width(176.0);
                        let size = egui::vec2(176.0, 132.0);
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
                        ui.add_space(4.0);
                        ui.strong(name);
                        let mut line = format!(
                            "{} stock, {} cuts",
                            card.meta.stock_lines, card.meta.part_types
                        );
                        if let Some(w) = card.meta.waste_percent {
                            line.push_str(&format!(
                                " - {} sheets, {:.1}% waste",
                                card.meta.sheets, w
                            ));
                        }
                        ui.label(egui::RichText::new(line).weak().size(11.0));
                        ui.label(
                            egui::RichText::new(
                                card.meta.saved_at.format("%Y-%m-%d %H:%M UTC").to_string(),
                            )
                            .weak()
                            .size(11.0),
                        );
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
                    .inner_margin(egui::Margin::symmetric(12.0, 10.0)),
            )
            .show_inside(ui, |ui| {
                ui.separator();
                ui.horizontal(|ui| {
                    let btn = egui::Button::new(egui::RichText::new("Calculate").strong())
                        .fill(self.accent())
                        .rounding(6.0);
                    let w = (ui.available_width() - 64.0).max(120.0);
                    let clicked = ui
                        .add_sized([w, 32.0], btn)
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
                            .size(11.0)
                            .color(AMBER),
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
            ui.label(egui::RichText::new("Project setup").strong().size(15.0));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .selectable_label(self.project.unit_system == UnitSystem::Imperial, "in")
                    .on_hover_text("Imperial (inches)")
                    .clicked()
                {
                    self.set_unit_system(UnitSystem::Imperial);
                }
                if ui
                    .selectable_label(self.project.unit_system == UnitSystem::Metric, "mm")
                    .on_hover_text("Metric (millimetres)")
                    .clicked()
                {
                    self.set_unit_system(UnitSystem::Metric);
                }
                ui.label(egui::RichText::new("Units").weak().size(11.0));
            });
        });
        ui.add_space(6.0);

        // ---- Step 1: stock ----
        Self::step_card(ui, "1", "Stock sheets", |ui| {
            let dups = self.project.duplicate_sheet_nos();
            let mut to_remove_stock: Option<usize> = None;
            egui::Grid::new("stock_grid").striped(true).show(ui, |ui| {
                ui.strong("Sheet No");
                ui.strong(format!("Width ({})", unit));
                ui.strong(format!("Length ({})", unit));
                ui.strong("In stock");
                ui.strong("Orderable");
                ui.strong("");
                ui.end_row();
                for (i, sheet) in self.project.stock.iter_mut().enumerate() {
                    let bad_no =
                        sheet.sheet_no.trim().is_empty() || dups.contains(&sheet.sheet_no);
                    let mut edit = egui::TextEdit::singleline(&mut sheet.sheet_no)
                        .desired_width(70.0)
                        .hint_text("S-001");
                    if bad_no {
                        edit = edit.text_color(RED);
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
                ui.colored_label(RED, "Add at least one stock sheet to place parts.");
            }
            if !dups.is_empty() {
                ui.colored_label(
                    RED,
                    format!("Sheet numbers must be unique: {}", dups.join(", ")),
                );
            }
            ui.label(
                egui::RichText::new("Uncheck Orderable for remnants and one-off offcuts.")
                    .weak()
                    .size(11.0),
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
                        for policy in [
                            SheetPolicy::BestYield,
                            SheetPolicy::SmallestFirst,
                            SheetPolicy::LargestFirst,
                        ] {
                            changed |= ui
                                .selectable_value(
                                    &mut self.project.sheet_policy,
                                    policy,
                                    policy.label(),
                                )
                                .changed();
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
                    .size(11.0),
            );
        });

        // ---- Step 3: required cuts ----
        Self::step_card(ui, "3", "Required cuts", |ui| {
            let mut to_remove: Option<usize> = None;
            egui::Grid::new("parts_grid").striped(true).show(ui, |ui| {
                ui.strong("Label");
                ui.strong(format!("Width ({})", unit));
                ui.strong(format!("Length ({})", unit));
                ui.strong("Qty");
                ui.strong("");
                ui.end_row();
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
                if ui.small_button("Clear all").clicked() {
                    self.project.parts.clear();
                    changed = true;
                }
            });
        });

        if changed {
            self.mark_inputs_changed();
            self.project_dirty = true;
        }
        ui.add_space(4.0);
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
            .rounding(6.0)
            .stroke(stroke)
            .inner_margin(egui::Margin::same(12.0))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    Self::step_badge(ui, step);
                    ui.label(egui::RichText::new(title).strong().size(14.0));
                });
                ui.add_space(4.0);
                body(ui);
            });
        ui.add_space(8.0);
    }

    fn section_card(ui: &mut egui::Ui, title: &str, body: impl FnOnce(&mut egui::Ui)) {
        let fill = ui.visuals().window_fill;
        let stroke = ui.visuals().widgets.noninteractive.bg_stroke;
        let accent = ui.visuals().selection.bg_fill;
        egui::Frame::none()
            .fill(fill)
            .rounding(6.0)
            .stroke(stroke)
            .inner_margin(egui::Margin::same(12.0))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let (bar, _) =
                        ui.allocate_exact_size(egui::vec2(3.0, 14.0), egui::Sense::hover());
                    ui.painter().rect_filled(bar, 2.0, accent);
                    ui.label(egui::RichText::new(title).strong().size(15.0));
                });
                ui.add_space(2.0);
                body(ui);
            });
        ui.add_space(6.0);
    }

    /// Fixed-width KPI card. Width is locked so the grid pitch is exact and
    /// cards can never paint outside the panel.
    fn kpi(ui: &mut egui::Ui, label: &str, value: &str, value_color: egui::Color32, big: bool) {
        egui::Frame::none()
            .fill(ui.visuals().window_fill)
            .rounding(6.0)
            .stroke(ui.visuals().widgets.noninteractive.bg_stroke)
            .inner_margin(egui::Margin::symmetric(10.0, if big { 9.0 } else { 7.0 }))
            .show(ui, |ui| {
                ui.set_min_width(150.0);
                ui.set_max_width(150.0);
                ui.set_min_height(if big { 58.0 } else { 44.0 });
                ui.vertical(|ui| {
                    ui.label(
                        egui::RichText::new(label)
                            .weak()
                            .size(if big { 10.5 } else { 10.0 }),
                    );
                    ui.add_space(2.0);
                    ui.label(
                        egui::RichText::new(value)
                            .strong()
                            .size(if big { 22.0 } else { 14.0 })
                            .color(value_color),
                    );
                });
            });
    }

    // ---------------------------------------------------------------- new project dialog

    fn render_new_project_dialog(&mut self, ui: &mut egui::Ui) {
        let unit = self.new_project.unit.label();
        ui.horizontal(|ui| {
            ui.label("Unit system:");
            if ui
                .selectable_label(self.new_project.unit == UnitSystem::Metric, "Metric (mm)")
                .clicked()
            {
                self.new_project.unit = UnitSystem::Metric;
            }
            if ui
                .selectable_label(
                    self.new_project.unit == UnitSystem::Imperial,
                    "Imperial (in)",
                )
                .clicked()
            {
                self.new_project.unit = UnitSystem::Imperial;
            }
        });
        ui.separator();

        ui.label(egui::RichText::new("Stock sheet").strong().size(14.0));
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
                .size(11.0),
        );
        ui.separator();

        ui.label(egui::RichText::new("Cutting rules").strong().size(14.0));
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

        ui.label(egui::RichText::new("Required cuts").strong().size(14.0));
        egui::ScrollArea::vertical()
            .max_height(180.0)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                let mut to_remove: Option<usize> = None;
                egui::Grid::new("np_parts_grid")
                    .striped(true)
                    .show(ui, |ui| {
                        ui.strong("Label");
                        ui.strong(format!("Width ({})", unit));
                        ui.strong(format!("Length ({})", unit));
                        ui.strong("Qty");
                        ui.strong("");
                        ui.end_row();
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
                        .size(10.5),
                );
            }
        });
        ui.separator();

        let error = self.new_project.validation_error();
        if let Some(e) = &error {
            ui.colored_label(RED, e);
        }
        ui.horizontal(|ui| {
            if ui.button("Cancel").clicked() {
                self.new_project.open = false;
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let create_btn = egui::Button::new(egui::RichText::new("Create Project").strong())
                    .fill(self.accent())
                    .rounding(6.0);
                // Disabled (not hidden) when invalid, so the footer layout is stable
                if ui.add_enabled(error.is_none(), create_btn).clicked() {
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
                ui.add_space(60.0);
                if self.calc_task.is_some() {
                    ui.spinner();
                    ui.add_space(6.0);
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

        // Stale-results feedback
        if self.needs_recalculate && !self.auto_calculate {
            egui::Frame::none()
                .fill(ui.visuals().faint_bg_color)
                .rounding(6.0)
                .inner_margin(egui::Margin::symmetric(10.0, 6.0))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.colored_label(AMBER, "Inputs changed - results are out of date.");
                        if ui.button("Recalculate").clicked() {
                            do_recalc = true;
                        }
                    });
                });
            ui.add_space(4.0);
        }

        // KPI tier 1: decision-critical numbers. Tier 2: supporting areas.
        let big: Vec<(&str, String, egui::Color32)> = vec![
            ("Sheets needed", sum.sheets_needed.to_string(), text_color),
            (
                "To order",
                sum.sheets_to_order.to_string(),
                if sum.sheets_to_order > 0 {
                    RED
                } else {
                    text_color
                },
            ),
            (
                "Unplaced",
                sum.unplaced_units.to_string(),
                if sum.unplaced_units > 0 {
                    RED
                } else {
                    text_color
                },
            ),
            (
                "Total waste",
                format!("{:.1}%", sum.total_waste_percent),
                text_color,
            ),
        ];
        let small: Vec<(&str, String, egui::Color32)> = vec![
            ("From stock", sum.sheets_from_stock.to_string(), text_color),
            ("Used area", self.fmt_area(sum.used_area), text_color),
            ("Waste area", self.fmt_area(sum.waste_area), text_color),
            ("Reusable offcut", self.fmt_area(sum.offcut_area), GREEN),
        ];
        // Exact pitch: 150 content + 20 frame margin + 10 spacing.
        let pitch = 180.0;
        let avail = (ui.available_width() - 8.0).max(pitch);
        let per_row = (((avail + 10.0) / pitch).floor() as usize).max(1);
        egui::Frame::none()
            .fill(ui.visuals().panel_fill)
            .inner_margin(egui::Margin::symmetric(4.0, 8.0))
            .show(ui, |ui| {
                for chunk in big.chunks(per_row) {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing = egui::vec2(10.0, 10.0);
                        for (l, v, c) in chunk {
                            Self::kpi(ui, l, v, *c, true);
                        }
                    });
                    ui.add_space(2.0);
                }
                for chunk in small.chunks(per_row) {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing = egui::vec2(10.0, 10.0);
                        for (l, v, c) in chunk {
                            Self::kpi(ui, l, v, *c, false);
                        }
                    });
                    ui.add_space(2.0);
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
                                ui.colored_label(RED, "TO ORDER");
                            }
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    let view_moved = (self.canvas_zoom - 1.0).abs() > 0.001
                                        || self.canvas_offset != egui::Vec2::ZERO;
                                    if view_moved && ui.small_button("Reset view").clicked() {
                                        self.canvas_zoom = 1.0;
                                        self.canvas_offset = egui::Vec2::ZERO;
                                    }
                                    if ui.small_button("+").on_hover_text("Zoom in").clicked() {
                                        self.canvas_zoom =
                                            (self.canvas_zoom * 1.25).clamp(0.1, 5.0);
                                    }
                                    ui.label(
                                        egui::RichText::new(format!(
                                            "{:.0}%",
                                            self.canvas_zoom * 100.0
                                        ))
                                        .weak()
                                        .size(11.0),
                                    );
                                    if ui.small_button("-").on_hover_text("Zoom out").clicked() {
                                        self.canvas_zoom =
                                            (self.canvas_zoom / 1.25).clamp(0.1, 5.0);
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
                                        remaining.color(AMBER)
                                    } else {
                                        remaining
                                    });
                                    let order = egui::RichText::new(u.shortfall.to_string());
                                    ui.label(if u.shortfall > 0 {
                                        order.color(RED).strong()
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
                                    to_order.color(RED)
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
                                        let color = egui::Color32::from_hex(
                                            COLOR_PALETTE[idx % COLOR_PALETTE.len()],
                                        )
                                        .unwrap_or(egui::Color32::LIGHT_BLUE);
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
                                        unplaced.color(RED).strong()
                                    } else {
                                        unplaced
                                    });
                                    match (p.unplaced > 0, p.reason) {
                                        (true, Some(reason)) => {
                                            ui.colored_label(RED, reason.label())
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
                    let print_btn = egui::Button::new(egui::RichText::new("Print").strong())
                        .fill(self.accent())
                        .rounding(6.0);
                    do_print = ui
                        .add_enabled(self.busy_task.is_none(), print_btn)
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
        let width = text.chars().count() as f32 * 5.8 + 6.0;
        painter.rect_filled(
            egui::Rect::from_center_size(center, egui::Vec2::new(width, 13.0)),
            2.0,
            bg,
        );
        painter.text(
            center,
            egui::Align2::CENTER_CENTER,
            text,
            egui::FontId::proportional(10.5),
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
        let canvas_h = (available.y - 130.0).max(100.0);
        let fit = (canvas_w / stock_w).min(canvas_h / stock_h).max(0.0001);
        let scale = (fit * self.canvas_zoom).max(0.0001);
        let scaled_w = stock_w * scale;
        let scaled_h = stock_h * scale;

        // Cap allocation width so zoom never pushes the panel wider than the
        // viewport; panning reveals the rest, vertical scroll handles height.
        let alloc_w = (scaled_w + 80.0).min(available.x.max(240.0));
        let alloc_h = scaled_h + 70.0;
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
                self.canvas_zoom = (self.canvas_zoom * zoom_factor).clamp(0.1, 5.0);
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
            let color =
                egui::Color32::from_hex(COLOR_PALETTE[cut.color_index % COLOR_PALETTE.len()])
                    .unwrap_or(egui::Color32::LIGHT_BLUE);
            let rect = egui::Rect::from_min_size(
                egui::Pos2::new(
                    center_x + cut.x as f32 * scale,
                    center_y + cut.y as f32 * scale,
                ),
                egui::Vec2::new(cut.width as f32 * scale, cut.height as f32 * scale),
            );
            painter.rect_filled(rect, 2.0, color);
            painter.rect_stroke(rect, 1.0, egui::Stroke::new(1.0_f32, INK));
            let dims = format!("{}x{}", self.fmt_dim(cut.width), self.fmt_dim(cut.height));
            let bw = rect.width();
            let bh = rect.height();
            let ink = egui::Color32::from_gray(30);
            if bw >= 110.0 && bh >= 70.0 {
                painter.text(
                    rect.center(),
                    egui::Align2::CENTER_CENTER,
                    &cut.label,
                    egui::FontId::default(),
                    INK,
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
                let h_lw = h_text.chars().count() as f32 * 5.8 + 6.0;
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
                        INK,
                    );
                    painter.text(
                        rect.center() + egui::Vec2::new(0.0, 9.0),
                        egui::Align2::CENTER_CENTER,
                        &dims,
                        egui::FontId::proportional(10.0),
                        egui::Color32::from_gray(40),
                    );
                } else {
                    painter.text(
                        rect.center(),
                        egui::Align2::CENTER_CENTER,
                        &dims,
                        egui::FontId::proportional(10.0),
                        INK,
                    );
                }
            }
        }

        for rect in &sheet.waste_rects {
            let r = egui::Rect::from_min_size(
                egui::Pos2::new(
                    center_x + rect.x as f32 * scale,
                    center_y + rect.y as f32 * scale,
                ),
                egui::Vec2::new(rect.width as f32 * scale, rect.height as f32 * scale),
            );
            painter.rect_filled(
                r,
                0.0,
                egui::Color32::from_rgba_unmultiplied(194, 34, 58, 26),
            );
            Self::dashed_rect(&painter, r, CRIMSON, 1.0);
            if r.width() > 30.0 && r.height() > 15.0 {
                painter.text(
                    r.center(),
                    egui::Align2::CENTER_CENTER,
                    "WASTE",
                    egui::FontId::proportional(9.0),
                    CRIMSON_DEEP,
                );
            }
            if r.width() > 52.0 && r.height() > 30.0 {
                painter.text(
                    r.center() + egui::Vec2::new(0.0, 12.0),
                    egui::Align2::CENTER_CENTER,
                    format!("{}x{}", self.fmt_dim(rect.width), self.fmt_dim(rect.height)),
                    egui::FontId::proportional(9.0),
                    CRIMSON_DEEP,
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
            painter.rect_filled(r, 0.0, egui::Color32::from_rgb(204, 255, 204));
            painter.rect_stroke(r, 0.0, egui::Stroke::new(1.0_f32, GREEN));
            if r.width() > 30.0 && r.height() > 15.0 {
                painter.text(
                    r.center() - egui::Vec2::new(0.0, 8.0),
                    egui::Align2::CENTER_CENTER,
                    "OFFCUT",
                    egui::FontId::proportional(10.0),
                    egui::Color32::from_rgb(0, 100, 0),
                );
            }
            if r.width() > 58.0 && r.height() > 30.0 {
                painter.text(
                    r.center() + egui::Vec2::new(0.0, 7.0),
                    egui::Align2::CENTER_CENTER,
                    format!("{}x{}", self.fmt_dim(rect.width), self.fmt_dim(rect.height)),
                    egui::FontId::proportional(10.0),
                    egui::Color32::from_rgb(0, 100, 0),
                );
            }
        }

        let legend_y = center_y + scaled_h + 8.0;
        painter.text(
            egui::Pos2::new(center_x, legend_y),
            egui::Align2::LEFT_TOP,
            format!(
                "Empty areas {}{} or larger on both sides are reusable offcuts",
                self.fmt_dim(self.project.min_offcut_size),
                unit
            ),
            egui::FontId::proportional(10.0),
            STEEL,
        );
        let waste_dims: Vec<String> = sheet
            .waste_rects
            .iter()
            .map(|r| format!("{}x{}", self.fmt_dim(r.width), self.fmt_dim(r.height)))
            .collect();
        let offcut_dims: Vec<String> = sheet
            .offcut_rects
            .iter()
            .map(|r| format!("{}x{}", self.fmt_dim(r.width), self.fmt_dim(r.height)))
            .collect();
        painter.text(
            egui::Pos2::new(center_x, legend_y + 14.0),
            egui::Align2::LEFT_TOP,
            format!(
                "Waste ({}): {}   |   Offcuts ({}): {}",
                waste_dims.len(),
                if waste_dims.is_empty() {
                    "-".to_string()
                } else {
                    waste_dims.join(", ")
                },
                offcut_dims.len(),
                if offcut_dims.is_empty() {
                    "-".to_string()
                } else {
                    offcut_dims.join(", ")
                },
            ),
            egui::FontId::proportional(10.0),
            STEEL,
        );
        let stock_area = (stock_w as f64) * (stock_h as f64);
        painter.text(
            egui::Pos2::new(center_x + scaled_w, legend_y),
            egui::Align2::RIGHT_TOP,
            format!(
                "Used: {:.1}% | Waste: {:.1}% | Offcut: {:.1}%",
                100.0 * sheet.used_area / stock_area,
                100.0 * sheet.waste_area / stock_area,
                100.0 * sheet.offcut_area / stock_area,
            ),
            egui::FontId::proportional(10.0),
            STEEL,
        );
    }
}

// ---------------------------------------------------------------- settings & exports

impl MaterialCutApp {
    fn render_settings_panel(&mut self, ui: &mut egui::Ui) {
        ui.heading("Preferences");
        ui.separator();
        ui.label("Theme:");
        ui.horizontal(|ui| {
            if ui
                .selectable_label(self.theme == ThemeMode::Dark, "Dark")
                .clicked()
            {
                self.theme = ThemeMode::Dark;
            }
            if ui
                .selectable_label(self.theme == ThemeMode::Light, "Light")
                .clicked()
            {
                self.theme = ThemeMode::Light;
            }
        });
        ui.separator();
        ui.label("Unit system:");
        ui.horizontal(|ui| {
            if ui
                .selectable_label(
                    self.project.unit_system == UnitSystem::Metric,
                    "Metric (mm)",
                )
                .clicked()
            {
                self.set_unit_system(UnitSystem::Metric);
            }
            if ui
                .selectable_label(
                    self.project.unit_system == UnitSystem::Imperial,
                    "Imperial (in)",
                )
                .clicked()
            {
                self.set_unit_system(UnitSystem::Imperial);
            }
        });
        ui.separator();
        ui.checkbox(&mut self.auto_calculate, "Auto-calculate on change");
        ui.separator();
        ui.label(
            egui::RichText::new("Keyboard shortcuts")
                .strong()
                .size(13.0),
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
            .size(11.0),
        );
        ui.add_space(6.0);
        if ui.button("Close").clicked() {
            self.show_settings = false;
        }
    }

    fn export_csv(&mut self) {
        self.ensure_calculated();
        let result = self.calculation_result.as_ref().unwrap();
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("CSV", &["csv"])
            .set_file_name("cut_list.csv")
            .save_file()
        {
            match export_cut_list_csv(result, &path) {
                Ok(()) => self.set_status(format!("Exported CSV: {}", path.display())),
                Err(e) => self.set_error(format!("CSV export error: {}", e)),
            }
        }
    }

    fn export_stock_csv(&mut self) {
        self.ensure_calculated();
        let result = self.calculation_result.as_ref().unwrap();
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("CSV", &["csv"])
            .set_file_name("stock_summary.csv")
            .save_file()
        {
            match export_stock_summary_csv(result, &path) {
                Ok(()) => self.set_status(format!("Exported stock summary: {}", path.display())),
                Err(e) => self.set_error(format!("CSV export error: {}", e)),
            }
        }
    }

    fn export_svg(&mut self) {
        self.ensure_calculated();
        let result = self.calculation_result.as_ref().unwrap();
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("SVG", &["svg"])
            .set_file_name("layout.svg")
            .save_file()
        {
            match export_layout_svg(result, self.project.unit_system.label(), &path) {
                Ok(()) => self.set_status(format!("Exported SVG: {}", path.display())),
                Err(e) => self.set_error(format!("SVG export error: {}", e)),
            }
        }
    }

    fn export_html(&mut self) {
        self.ensure_calculated();
        let result = self.calculation_result.as_ref().unwrap();
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("HTML", &["html"])
            .set_file_name("report.html")
            .save_file()
        {
            match export_report_html(result, &self.project, &path) {
                Ok(()) => self.set_status(format!("Exported HTML: {}", path.display())),
                Err(e) => self.set_error(format!("HTML export error: {}", e)),
            }
        }
    }

    fn export_pdf(&mut self) {
        self.ensure_calculated();
        let result = self.calculation_result.as_ref().unwrap();
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("PDF", &["pdf"])
            .set_file_name("cut_report.pdf")
            .save_file()
        {
            let result = result.clone();
            let project = self.project.clone();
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
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("Excel Workbook", &["xlsx"])
            .set_file_name("cut_report.xlsx")
            .save_file()
        {
            let result = result.clone();
            let project = self.project.clone();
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
