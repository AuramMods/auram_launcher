use std::ffi::OsStr;
use std::sync::atomic::{AtomicBool, Ordering};
use tauri::{Manager, State};

#[derive(Default)]
pub(crate) struct BugReportRequest(AtomicBool);

impl BugReportRequest {
    pub(crate) fn receive(&self, args: impl IntoIterator<Item = impl AsRef<OsStr>>) -> bool {
        let requested = args
            .into_iter()
            .skip(1)
            .any(|arg| arg.as_ref() == "--report-bug");
        if requested {
            self.0.store(true, Ordering::Release);
        }
        requested
    }

    pub(crate) fn pending(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }

    fn take(&self) -> bool {
        self.0.swap(false, Ordering::AcqRel)
    }
}

#[tauri::command]
pub(crate) fn take_bug_report_request(request: State<'_, BugReportRequest>) -> bool {
    request.take()
}

pub(crate) fn show_launcher(app: &tauri::AppHandle, report_bug: bool) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        if report_bug {
            let _ = window.unminimize();
            let _ = window.set_focus();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_exact_flag_requests_a_report() {
        let request = BugReportRequest::default();
        assert!(!request.receive(["--report-bug", "--report-bug=submit", "bug"]));
        assert!(!request.take());
        assert!(request.receive(["Auram", "--report-bug"]));
        assert!(!request.receive(["Auram"]));
        assert!(request.take());
        assert!(!request.take());
    }

    #[test]
    fn startup_and_forwarded_requests_coalesce_until_consumed() {
        let request = BugReportRequest::default();
        for _ in 0..2 {
            assert!(request.receive(["Auram", "--report-bug"]));
            assert!(request.receive(["Auram", "--report-bug"]));
            assert!(request.take());
            assert!(!request.take());
        }
    }
}
