use super::{
    connection::{wait, Remote},
    plan::{Action, ActionKind, DeploymentPlan},
    safe_path, ROOTS,
};
use crate::jobs::Job;
use anyhow::{bail, Context, Result};
use std::time::Duration;

pub(super) fn validate_world(world: &str) -> Result<()> {
    safe_path(world)?;
    let root = world.split('/').next().unwrap_or_default();
    if ROOTS.iter().any(|name| name.eq_ignore_ascii_case(root))
        || root.to_ascii_lowercase().starts_with(".auram-")
    {
        bail!("Server world overlaps a launcher-managed directory: {world}");
    }
    Ok(())
}

fn destination(world: &str, source: &str) -> Option<String> {
    Some(format!(
        "{world}/serverconfig/{}",
        source.strip_prefix("defaultconfigs/")?
    ))
}

pub(super) fn is_overlay(world: &str, action: &Action) -> bool {
    matches!(action.kind, ActionKind::Upload)
        && action.from.is_none()
        && action.file.is_some()
        && action
            .payload
            .as_deref()
            .and_then(|source| destination(world, source))
            .as_deref()
            == Some(&action.path)
}

pub(super) async fn plan(plan: &mut DeploymentPlan, remote: &impl Remote, job: &Job) -> Result<()> {
    if !plan
        .payload
        .files
        .keys()
        .any(|path| path.starts_with("defaultconfigs/"))
    {
        return Ok(());
    }
    let world = wait(
        job,
        "finding the server world",
        Duration::from_secs(30),
        async {
            let world = if remote.stat("server.properties").await?.is_some() {
                let bytes = remote.read("server.properties", 1024 * 1024).await?;
                let mut properties =
                    java_properties::read(bytes.as_slice()).context("Read server.properties")?;
                properties
                    .remove("level-name")
                    .unwrap_or_else(|| "world".into())
            } else {
                "world".into()
            };
            validate_world(&world).context("Invalid level-name in server.properties")?;
            match remote.stat(&world).await? {
                None => Ok(None),
                Some(meta) if meta.directory && !meta.symlink => Ok(Some(world)),
                Some(_) => bail!("Server world is not a regular directory: {world}"),
            }
        },
    )
    .await?;
    let Some(world) = world else {
        return Ok(());
    };
    for (source, file) in &plan.payload.files {
        let Some(path) = destination(&world, source) else {
            continue;
        };
        plan.actions.push(Action {
            kind: ActionKind::Upload,
            path,
            from: None,
            file: Some(file.clone()),
            payload: Some(source.clone()),
        });
        plan.uploads += 1;
        plan.bytes += file.size;
    }
    plan.world = Some(world);
    Ok(())
}
