use crate::storage;
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use std::{fs, path::Path};
use sysinfo::{Pid, ProcessesToUpdate, System};

pub(super) fn register(output: &Path, scratch: &Path) -> Result<()> {
    let identity = json!({"schema":1,"nonce":format!("{:032x}",rand::random::<u128>()),
        "directory":scratch.file_name().and_then(|name|name.to_str()).context("Invalid scratch name")?});
    storage::write_json(&scratch.join("owner.json"), &identity)?;
    storage::write_json(&output.join("scratch.json"), &identity)
}

fn lease(output: &Path) -> Result<fs::File> {
    Ok(fs::File::options()
        .read(true)
        .write(true)
        .open(storage::safe_join(output, "run.lock")?)?)
}

pub fn status(output: &Path) -> Result<Value> {
    let file = lease(output)?;
    let active = match file.try_lock_shared() {
        Ok(()) => false,
        Err(fs::TryLockError::WouldBlock) => true,
        Err(error) => return Err(error.into()),
    };
    let read = |name| storage::read_optional::<Value>(&storage::safe_join(output, name)?);
    Ok(
        json!({"schema":1,"active":active,"summary":read("summary.json")?,
        "client":read("client-stage.json")?,"server":read("server-stage.json")?,
        "terrain":read("terrain-progress.json")?}),
    )
}

pub(super) fn children_stopped(output: &Path) -> Result<()> {
    let mut processes = System::new();
    for side in ["client", "server"] {
        let file = storage::safe_join(output, &format!("{side}-pid.json"))?;
        if let Some(number) = storage::read_optional::<u32>(&file)? {
            let pid = Pid::from_u32(number);
            processes.refresh_processes(ProcessesToUpdate::Some(&[pid]), true);
            ensure!(
                processes.process(pid).is_none(),
                "{side} process {number} is still present; wait for it to exit"
            );
        }
    }
    Ok(())
}

pub fn recover(output: &Path, data: &Path) -> Result<Value> {
    let output = output.canonicalize()?;
    let file = lease(&output)?;
    file.try_lock().context("Run is still active")?;
    let identity: Value = storage::read_json(&storage::safe_join(&output, "scratch.json")?)?;
    let directory = identity["directory"]
        .as_str()
        .context("Missing workspace name")?;
    ensure!(
        directory.starts_with("bench-")
            && !directory.contains('/')
            && identity["nonce"]
                .as_str()
                .is_some_and(|value| value.len() == 32),
        "Invalid scratch identity"
    );
    let scratch = storage::safe_join(&data.canonicalize()?, directory)?;
    ensure!(
        !output.starts_with(&scratch),
        "Cannot remove a workspace containing results"
    );
    let removed = scratch.try_exists()?;
    if removed {
        let owner: Value = storage::read_json(&storage::safe_join(&scratch, "owner.json")?)?;
        ensure!(owner == identity, "This workspace belongs to another run");
        children_stopped(&output)?;
        fs::remove_dir_all(&scratch)?;
    }
    Ok(json!({"schema":1,"removed":removed,"output":output}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recovery_requires_exclusive_ownership_and_is_idempotent() -> Result<()> {
        let root = tempfile::tempdir()?;
        let scratch = root.path().join("bench-test");
        let run = root.path().join("output");
        fs::create_dir(&run)?;
        let active = fs::File::create_new(run.join("run.lock"))?;
        active.try_lock()?;
        register(&run, &scratch)?;
        assert_eq!(status(&run)?["active"], true);
        assert!(recover(&run, root.path()).is_err());
        active.unlock()?;
        assert_eq!(status(&run)?["active"], false);
        storage::write_json(&scratch.join("owner.json"), &false)?;
        assert!(recover(&run, root.path()).is_err());
        register(&run, &scratch)?;
        let marker = run.join("server-pid.json");
        storage::write_json(&marker, &std::process::id())?;
        assert!(recover(&run, root.path()).is_err());
        fs::remove_file(marker)?;
        assert_eq!(recover(&run, root.path())?["removed"], true);
        assert_eq!(recover(&run, root.path())?["removed"], false);
        assert!(run.exists());
        Ok(())
    }
}
