//! Issue submission stays in the native process so GitHub credentials never enter the webview.
mod github;
mod images;
pub(crate) mod shortcut;

use super::desktop::Backend;
use anyhow::{bail, Context, Result};
use serde::Deserialize;
use tauri::State;

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T, String> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| format!("{e:#}"))
}

#[tauri::command]
pub async fn report_screenshots(backend: State<'_, Backend>) -> Result<Vec<String>, String> {
    let directory = backend.core()?.layout.game().join("screenshots");
    blocking(move || images::list(&directory)).await
}

#[tauri::command]
pub async fn report_thumbnail(
    backend: State<'_, Backend>,
    name: String,
) -> Result<tauri::ipc::Response, String> {
    let directory = backend.core()?.layout.game().join("screenshots");
    blocking(move || images::thumbnail(&directory, &name).map(tauri::ipc::Response::new)).await
}

#[tauri::command]
pub async fn upload_report_images(
    backend: State<'_, Backend>,
    attachments: Vec<images::Attachment>,
) -> Result<Vec<String>, String> {
    let directory = backend.core()?.layout.game().join("screenshots");
    blocking(move || {
        let images = images::load(&directory, attachments)?;
        github::upload(&images)
    })
    .await
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ReportKind {
    Bug,
    Feature,
}

#[tauri::command]
pub async fn create_pack_issue(
    kind: ReportKind,
    title: String,
    description: String,
    report_id: String,
) -> Result<u64, String> {
    blocking(move || {
        let marker = marker(&report_id)?;
        let kind = match kind {
            ReportKind::Bug => "Bug",
            ReportKind::Feature => "Feature request",
        };
        let title = title.trim();
        let description = description.trim();
        if title.is_empty() || description.is_empty() {
            bail!("Enter a title and description.");
        }
        let issue = serde_json::json!({
            "title": format!("[{kind}] {title}"),
            "body": format!("{description}\n\n{marker}"),
        });
        github::create_issue(issue)
    })
    .await
}

fn marker(id: &str) -> Result<String> {
    if id.len() != 36 || !id.bytes().all(|c| c.is_ascii_hexdigit() || c == b'-') {
        bail!("Invalid report identifier");
    }
    Ok(format!("<!-- auram-report:{id} -->"))
}

#[tauri::command]
pub async fn recover_pack_issue(report_id: String) -> Result<Option<u64>, String> {
    blocking(move || github::find_issue(&marker(&report_id)?)).await
}

#[tauri::command]
pub fn open_pack_issue(number: u64) -> Result<(), String> {
    tauri_plugin_opener::open_url(
        format!("https://github.com/AuramMods/Auram/issues/{number}"),
        None::<&str>,
    )
    .context("Open the issue in your browser")
    .map_err(|e| format!("{e:#}"))
}
