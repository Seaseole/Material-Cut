//! Diagnostic log file and panic capture.
//!
//! Release builds are `windows_subsystem = "windows"`: there is no console, so
//! anything written to stderr - including every `tracing` line - goes nowhere.
//! This module gives the app a file to write to, and a panic hook that leaves a
//! trace behind instead of letting the process vanish silently.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use tracing_subscriber::EnvFilter;

const LOG_SUBDIR: &str = "logs";
const LOG_NAME: &str = "material-cut.log";
/// Rotate once the log passes this size. One previous file is kept.
const MAX_BYTES: u64 = 2 * 1024 * 1024;

/// Set by `init`; the panic hook reads it to find the file.
static LOG_PATH: OnceLock<PathBuf> = OnceLock::new();
/// Guards against a panic inside the panic hook (which would abort the process).
static IN_HOOK: AtomicBool = AtomicBool::new(false);

/// The log file path, once `init` has run.
pub fn log_path() -> Option<&'static Path> {
    LOG_PATH.get().map(|p| p.as_path())
}

/// Directory the log lives in, created on demand.
fn log_dir() -> Option<PathBuf> {
    crate::recent::config_dir().map(|d| d.join(LOG_SUBDIR))
}

/// Move `material-cut.log` to `material-cut.log.1` when it grows too large.
fn rotate_if_large(path: &Path) {
    let too_big = fs::metadata(path)
        .map(|m| m.len() > MAX_BYTES)
        .unwrap_or(false);
    if !too_big {
        return;
    }
    let mut old = path.as_os_str().to_owned();
    old.push(".1");
    let old = PathBuf::from(old);
    // Both are best effort: failing to rotate must not stop the app from logging.
    let _ = fs::remove_file(&old);
    let _ = fs::rename(path, &old);
}

/// Append raw text to the log file, bypassing `tracing`.
///
/// Used by the panic hook, which must work even if the subscriber failed to install.
fn append_raw(text: &str) {
    let Some(path) = log_path() else { return };
    let Ok(mut file) = fs::OpenOptions::new().create(true).append(true).open(path) else {
        return;
    };
    let _ = file.write_all(text.as_bytes());
    let _ = file.flush();
}

/// A writer that appends to the shared log file (and to stderr in debug builds).
struct FileSink {
    file: Arc<Mutex<fs::File>>,
}

impl Write for FileSink {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        {
            // A poisoned lock means another thread panicked mid-write; the handle is
            // still usable, and logging must never be the thing that panics.
            let mut file = self.file.lock().unwrap_or_else(|e| e.into_inner());
            file.write_all(buf)?;
        }
        #[cfg(debug_assertions)]
        {
            let _ = std::io::stderr().write_all(buf);
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        let mut file = self.file.lock().unwrap_or_else(|e| e.into_inner());
        file.flush()
    }
}

/// Install the file log as the `tracing` subscriber.
///
/// Falls back to stderr if the directory cannot be created, so a locked-down
/// machine still gets console output in debug builds rather than nothing at all.
pub fn init() {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));

    if let Some(dir) = log_dir() {
        if fs::create_dir_all(&dir).is_ok() {
            let path = dir.join(LOG_NAME);
            rotate_if_large(&path);
            if let Ok(file) = fs::OpenOptions::new().create(true).append(true).open(&path) {
                let sink = Arc::new(Mutex::new(file));
                let _ = LOG_PATH.set(path);
                let shared = sink.clone();
                let _ = tracing_subscriber::fmt()
                    .with_env_filter(filter)
                    .with_ansi(false)
                    .with_writer(move || FileSink {
                        file: shared.clone(),
                    })
                    .try_init();
                return;
            }
        }
    }

    let _ = tracing_subscriber::fmt().with_env_filter(filter).try_init();
}

/// Log the panic (message, thread, backtrace) and tell the user where it went.
///
/// A desktop app that closes without a word is indistinguishable from a crash caused
/// by the file the user just opened. The dialog and the log file are what turn that
/// into a support request instead of a mystery.
pub fn install_panic_hook() {
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if IN_HOOK.swap(true, Ordering::SeqCst) {
            // Already handling a panic: do not recurse.
            return;
        }

        let payload = info.payload();
        let message = if let Some(s) = payload.downcast_ref::<&str>() {
            (*s).to_string()
        } else if let Some(s) = payload.downcast_ref::<String>() {
            s.clone()
        } else {
            "non-string panic payload".to_string()
        };
        let thread = std::thread::current();
        let thread_name = thread.name().unwrap_or("unnamed");
        let location = info
            .location()
            .map(|l| format!("{}:{}", l.file(), l.line()))
            .unwrap_or_else(|| "unknown location".to_string());
        let backtrace = std::backtrace::Backtrace::force_capture();

        let text = format!(
            "\n=== PANIC ===\nversion: {}\nthread: {}\nlocation: {}\nmessage: {}\n{}",
            env!("CARGO_PKG_VERSION"),
            thread_name,
            location,
            message,
            backtrace
        );
        append_raw(&text);
        let _ = std::io::stderr().write_all(text.as_bytes());

        // Let the default hook print its usual message before we take over the UI.
        default_hook(info);

        let body = match log_path() {
            Some(p) => format!(
                "Material Cut hit an unexpected error and has to close.\n\n{}\n\nDetails were written to:\n{}",
                message,
                p.display()
            ),
            None => format!(
                "Material Cut hit an unexpected error and has to close.\n\n{}",
                message
            ),
        };
        // A panic inside the dialog would abort the process outright.
        let _ = std::panic::catch_unwind(move || {
            rfd::MessageDialog::new()
                .set_level(rfd::MessageLevel::Error)
                .set_title("Material Cut stopped unexpectedly")
                .set_description(body)
                .set_buttons(rfd::MessageButtons::Ok)
                .show();
        });

        // Allow a later panic on another thread to be reported too. A panic raised
        // inside the dialog above re-enters this hook while the flag is still set,
        // which is exactly how the recursion guard is meant to work.
        IN_HOOK.store(false, Ordering::SeqCst);
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("mc_log_{}_{}", std::process::id(), name))
    }

    #[test]
    fn rotation_renames_an_oversized_log_and_keeps_one_previous() {
        let path = temp("rotate.log");
        let _ = fs::remove_file(&path);
        let _ = fs::remove_file(path.with_extension("log.1"));

        // Under the limit: left alone.
        fs::write(&path, b"small").unwrap();
        rotate_if_large(&path);
        assert!(path.exists());
        assert!(!path.with_extension("log.1").exists());

        // Over the limit: moved aside.
        fs::write(&path, vec![b'x'; (MAX_BYTES + 1) as usize]).unwrap();
        rotate_if_large(&path);
        assert!(!path.exists(), "the oversized log should have been moved");
        let rotated = path.with_extension("log.1");
        assert_eq!(fs::metadata(&rotated).unwrap().len(), MAX_BYTES + 1);

        // A second rotation replaces the old one rather than failing.
        fs::write(&path, vec![b'y'; (MAX_BYTES + 1) as usize]).unwrap();
        rotate_if_large(&path);
        assert_eq!(fs::read(&rotated).unwrap()[0], b'y');

        let _ = fs::remove_file(&path);
        let _ = fs::remove_file(&rotated);
    }

    #[test]
    fn file_sink_appends_and_never_panics_on_a_poisoned_lock() {
        let path = temp("sink.log");
        let _ = fs::remove_file(&path);
        let file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .unwrap();
        let shared = Arc::new(Mutex::new(file));

        let mut sink = FileSink {
            file: shared.clone(),
        };
        sink.write_all(b"first\n").unwrap();
        sink.flush().unwrap();

        // Poison the mutex the way a panicking writer thread would.
        let poison = shared.clone();
        let _ = std::panic::catch_unwind(move || {
            let _guard = poison.lock().unwrap();
            panic!("poison the lock");
        });

        let mut sink = FileSink { file: shared };
        sink.write_all(b"second\n").unwrap();
        sink.flush().unwrap();

        let text = fs::read_to_string(&path).unwrap();
        assert_eq!(text, "first\nsecond\n");
        let _ = fs::remove_file(&path);
    }
}
