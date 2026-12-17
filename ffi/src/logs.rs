//! The engine's side of the log and of crash reports. The app keeps the log (`os.Logger` and a file in its Logs
//! folder); what the engine has to say from a thread of its own, such as how a Hook went, reaches it through a
//! [`LogSink`] it hands over at launch. A panic in the engine writes a report beside the log, as the GPUI app's do, and
//! [`unseen_crash_report`] finds the newest one the person hasn't been told about, the app's own crash reports from
//! macOS included.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use jiff::Zoned;
use redpen_core::{crash, write_atomically};

/// How much a line in the log matters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum LogLevel {
    Info,
    Warning,
    Error,
}

/// Where the engine's lines go: the app's log.
#[uniffi::export(with_foreign)]
pub trait LogSink: Send + Sync {
    fn log(&self, level: LogLevel, message: String);
}

static SINK: Mutex<Option<Arc<dyn LogSink>>> = Mutex::new(None);

/// Sends the engine's lines to `sink` from now on.
#[uniffi::export]
pub fn set_log_sink(sink: Arc<dyn LogSink>) {
    *SINK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(sink);
}

/// Says `message` in the app's log, or on stderr before the app has handed its log over.
pub(crate) fn log(level: LogLevel, message: impl Into<String>) {
    let message = message.into();
    let sink = SINK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    match sink {
        Some(sink) => sink.log(level, message),
        None => eprintln!("{level:?}: {message}"),
    }
}

/// Writes a report into `folder` for any panic in the engine from now on, then lets the panic go on as it would. A
/// panic in a call is turned into an error by UniFFI, so the app goes on, but the report says what happened.
#[uniffi::export]
pub fn install_crash_reports(folder: String) {
    let folder = PathBuf::from(folder);
    let usual = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let backtrace = std::backtrace::Backtrace::force_capture().to_string();
        let location = info.location().map(ToString::to_string);
        let now = Zoned::now();
        let text = crash::report(
            &now,
            crash::message(info.payload()),
            location.as_deref(),
            &backtrace,
        );
        let path = folder.join(crash::file_name(now.timestamp()));
        if fs::create_dir_all(&folder).is_ok() && write_atomically(&path, text.as_bytes()).is_ok() {
            log(
                LogLevel::Error,
                format!("crash report in {}", path.display()),
            );
        }
        usual(info);
    }));
}

/// When a file was last written, in seconds since 1970.
fn written(path: &Path) -> Option<f64> {
    let modified = fs::metadata(path).ok()?.modified().ok()?;
    Some(modified.duration_since(UNIX_EPOCH).ok()?.as_secs_f64())
}

/// The reports in `folder` that `is_one` picks out by name, each with when it was written.
fn reports(folder: &Path, is_one: impl Fn(&str) -> bool) -> Vec<(f64, PathBuf)> {
    let Ok(entries) = fs::read_dir(folder) else {
        return vec![];
    };
    entries
        .filter_map(Result::ok)
        .filter(|entry| entry.file_name().to_str().is_some_and(&is_one))
        .filter_map(|entry| Some((written(&entry.path())?, entry.path())))
        .collect()
}

/// The newest crash report written since the person was last told of one, marking it told: the engine's, in `logs`,
/// or macOS's of the app (`<process>-….ips`) in `diagnostics`. The first launch only notes the time, so reports from
/// before the app could tell of them aren't brought up.
#[uniffi::export]
pub fn unseen_crash_report(logs: String, diagnostics: String, process: String) -> Option<String> {
    let logs = PathBuf::from(logs);
    let marker = logs.join(".seen");
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|since| since.as_secs_f64())
        .unwrap_or_default();
    let Some(seen) = fs::read_to_string(&marker)
        .ok()
        .and_then(|text| text.trim().parse::<f64>().ok())
    else {
        let _ = fs::create_dir_all(&logs);
        let _ = write_atomically(&marker, now.to_string().as_bytes());
        return None;
    };
    let prefix = format!("{process}-");
    let newest = reports(&logs, crash::is_report)
        .into_iter()
        .chain(reports(Path::new(&diagnostics), |name| {
            name.starts_with(&prefix) && name.ends_with(".ips")
        }))
        .filter(|(at, _)| *at > seen)
        .max_by(|a, b| a.0.total_cmp(&b.0))?;
    let _ = write_atomically(&marker, newest.0.to_string().as_bytes());
    Some(newest.1.display().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let folder =
            std::env::temp_dir().join(format!("redpen-ffi-logs-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        folder
    }

    fn told(logs: &Path, diagnostics: &Path) -> Option<String> {
        unseen_crash_report(
            logs.display().to_string(),
            diagnostics.display().to_string(),
            "Red Pen Native".into(),
        )
    }

    #[test]
    fn a_crash_after_the_first_launch_is_told_once_and_older_ones_never() {
        let logs = scratch("told-logs");
        let diagnostics = scratch("told-diagnostics");
        fs::write(
            diagnostics.join("Red Pen Native-2026-01-01-000000.ips"),
            "old",
        )
        .unwrap();
        assert_eq!(
            told(&logs, &diagnostics),
            None,
            "the first launch only notes the time"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
        let report = diagnostics.join("Red Pen Native-2026-12-06-120000.ips");
        fs::write(&report, "crashed").unwrap();
        fs::write(
            diagnostics.join("Another App-2026-12-06-120000.ips"),
            "not ours",
        )
        .unwrap();
        assert_eq!(
            told(&logs, &diagnostics),
            Some(report.display().to_string())
        );
        assert_eq!(told(&logs, &diagnostics), None, "told once");
    }

    #[test]
    fn a_panic_report_in_the_logs_is_told_too() {
        let logs = scratch("panic-logs");
        let diagnostics = scratch("panic-diagnostics");
        assert_eq!(told(&logs, &diagnostics), None);
        std::thread::sleep(std::time::Duration::from_millis(20));
        let report = logs.join("crash-20261206-120000.log");
        fs::write(&report, "Panicked").unwrap();
        assert_eq!(
            told(&logs, &diagnostics),
            Some(report.display().to_string())
        );
    }

    #[test]
    fn a_panic_in_the_engine_writes_a_report_and_goes_on_as_a_panic() {
        let logs = scratch("hook");
        install_crash_reports(logs.display().to_string());
        let caught = std::panic::catch_unwind(|| panic!("the engine broke"));
        assert!(caught.is_err());
        let written: Vec<String> = fs::read_dir(&logs)
            .unwrap()
            .filter_map(|entry| fs::read_to_string(entry.ok()?.path()).ok())
            .collect();
        assert!(
            written.iter().any(|text| text.contains("the engine broke")),
            "{written:?}"
        );
    }

    #[test]
    fn lines_said_before_the_app_listens_go_to_stderr_and_after_to_its_sink() {
        struct Heard(Mutex<Vec<String>>);
        impl LogSink for Heard {
            fn log(&self, level: LogLevel, message: String) {
                self.0.lock().unwrap().push(format!("{level:?} {message}"));
            }
        }
        let heard = Arc::new(Heard(Mutex::new(vec![])));
        set_log_sink(heard.clone());
        log(LogLevel::Warning, "a hook failed");
        assert!(
            heard
                .0
                .lock()
                .unwrap()
                .contains(&"Warning a hook failed".to_string())
        );
    }
}
