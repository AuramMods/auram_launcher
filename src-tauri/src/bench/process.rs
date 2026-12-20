use super::{Run, Runner};
use crate::{
    auth::Credentials,
    java_bridge,
    jobs::Job,
    runtime::{self, Ready},
    storage,
};
use anyhow::{bail, ensure, Context, Result};
use serde_json::Value;
use std::{
    fs,
    io::Write,
    net::TcpListener,
    path::Path,
    process::Stdio,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    process::{Child, Command},
    task::JoinHandle,
    time::{sleep, timeout},
};

pub(super) struct Trial<'run> {
    pub runner: &'run Runner,
    pub run: &'run Run,
    pub ready: &'run Ready,
    pub root: &'run Path,
    pub job: &'run Job,
}

const GC_LOG: &str = "-Xlog:gc*:file=bench-gc.log:time,uptimenanos,level,tags:filecount=0";

pub(super) fn explain_exit(out: &Path, error: anyhow::Error) -> anyhow::Error {
    use std::io::{Read, Seek, SeekFrom};
    for side in ["server", "client"] {
        let Ok(mut file) = fs::File::open(out.join(format!("{side}.log"))) else {
            continue;
        };
        let offset = file
            .metadata()
            .map_or(0, |meta| meta.len().saturating_sub(65536));
        let mut tail = Vec::new();
        if file.seek(SeekFrom::Start(offset)).is_err() || file.read_to_end(&mut tail).is_err() {
            continue;
        }
        let log = String::from_utf8_lossy(&tail);
        if log.contains("java.lang.OutOfMemoryError") {
            return error.context(format!("The benchmark {side} ran out of JVM memory. Check plan.json for heap sizes; retry with a smaller view distance or a smaller scene"));
        }
        if side == "server" && log.contains("lost connection: This server requires the Adapt mod") {
            return error.context("The server did not receive the Adapt handshake. Close other game instances and retry. If it repeats, check the client and server mod versions in inputs.json");
        }
    }
    if let Ok(message) = phase(out, "server") {
        if message.contains("Timed out:") {
            return error.context(message);
        }
    }
    error
}

fn phase(out: &Path, side: &str) -> Result<String> {
    let stage: Option<Value> = storage::read_optional(&out.join(format!("{side}-stage.json")))?;
    Ok(stage
        .as_ref()
        .and_then(|data| data["phase"].as_str())
        .unwrap_or("Starting")
        .into())
}

fn progress(run: &Run, stage: &str) -> Result<(String, u64)> {
    let Some((position, _)) = stage.split_once('/') else {
        return Ok((stage.into(), 0));
    };
    let Some(index) = position
        .parse::<usize>()
        .ok()
        .and_then(|value| value.checked_sub(1))
        .filter(|index| *index < run.takes.len())
    else {
        return Ok((stage.into(), 0));
    };
    let elapsed = run.takes[..index]
        .iter()
        .map(|take| take.duration_ms / 1000)
        .sum::<u64>();
    let path = run.output.join(format!("take-{}/window.json", index + 1));
    if let Some(window) = storage::read_optional::<super::results::Window>(&path)? {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos() as u64;
        let done = now.min(window.end_ns).saturating_sub(window.start_ns) / 1_000_000_000;
        if now < window.start_ns {
            return Ok((format!("{stage} · Synchronizing clocks"), elapsed));
        }
        let remaining = window.end_ns.saturating_sub(now).div_ceil(1_000_000_000);
        if remaining > 0 {
            return Ok((
                format!("{stage} · {remaining}s left in scene"),
                elapsed + done,
            ));
        }
        return Ok((stage.into(), elapsed + done));
    }
    Ok((stage.into(), elapsed))
}

pub(super) fn timeout_reason(out: &Path) -> String {
    let sides = ["server", "client"]
        .into_iter()
        .filter(|side| out.join(format!("{side}.log")).exists())
        .map(|side| {
            format!(
                "{side}: {}",
                phase(out, side).unwrap_or_else(|error| error.to_string())
            )
        })
        .collect::<Vec<_>>();
    format!("Benchmark timed out ({})", sides.join("; "))
}

#[derive(Default)]
pub(super) struct Children {
    processes: Vec<(&'static str, Child)>,
    logs: Vec<JoinHandle<Result<()>>>,
}

impl Children {
    async fn launch(
        &mut self,
        side: &'static str,
        directory: &Path,
        out: &Path,
        (mut command, input): (Command, Option<Vec<u8>>),
        secrets: Vec<String>,
    ) -> Result<()> {
        let log = Arc::new(Mutex::new(fs::File::create(
            out.join(format!("{side}.log")),
        )?));
        command
            .current_dir(directory)
            .kill_on_drop(true)
            .env("ALSOFT_DRIVERS", "null")
            .stdin(if input.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        command.creation_flags(0x08000000);
        let mut child = command.spawn().with_context(|| format!("Start {side}"))?;
        super::recovery::record_child(out, side, child.id().context("Missing child process ID")?)?;
        java_bridge::feed(&mut child, input).await?;
        let stdout = child.stdout.take().context("Missing stdout")?;
        let stderr = child.stderr.take().context("Missing stderr")?;
        self.logs.push(tokio::spawn(async move {
            tokio::try_join!(
                runtime::copy_log(stdout, log.clone(), &secrets),
                runtime::copy_log(stderr, log, &secrets)
            )?;
            Ok(())
        }));
        self.processes.push((side, child));
        Ok(())
    }

    fn exited(&mut self, out: &Path) -> Result<bool> {
        let mut done = true;
        for (side, child) in &mut self.processes {
            if let Some(status) = child.try_wait()? {
                if !status.success() || !out.join(format!("{side}-done.json")).is_file() {
                    bail!(
                        "{side} exited ({status}) during {}. See {side}.log",
                        phase(out, side)?
                    );
                }
            } else {
                done = false;
            }
        }
        Ok(done)
    }

    pub async fn finish(self) -> Result<()> {
        let exits = futures_util::future::join_all(self.processes.into_iter().map(
            |(_, mut child)| async move {
                match timeout(Duration::from_secs(30), child.wait()).await {
                    Ok(result) => result.map(|_| ()),
                    Err(_) => child.kill().await,
                }
            },
        ))
        .await;
        for exit in exits {
            exit.context("Wait for benchmark child to exit")?;
        }
        for mut log in self.logs {
            match timeout(Duration::from_secs(5), &mut log).await {
                Ok(result) => result??,
                Err(_) => {
                    log.abort();
                    bail!("Timed out flushing benchmark log");
                }
            }
        }
        Ok(())
    }
}

impl Trial<'_> {
    pub async fn start(
        &self,
        children: &mut Children,
        session: Option<&Credentials>,
        client_mib: u64,
        server_mib: u64,
        online: bool,
    ) -> Result<()> {
        let runtime = &self.runner.runtime;
        let host = self.root.join("server");
        let game = self.root.join("client");
        let out = &self.run.output;
        let control = format!("-Daurambench.dir={}", out.display());
        let versions = &self.ready.versions;
        let platform = if cfg!(windows) { "win" } else { "unix" };
        let relative = format!(
            "libraries/net/minecraftforge/forge/{}-{}/{platform}_args.txt",
            versions.minecraft, versions.forge
        );
        let args = fs::read_to_string(host.join(&relative))?;
        fs::copy(
            runtime
                .layout
                .runtime()
                .join("libraries/com/mojang/text2speech/1.17.9/text2speech-1.17.9.jar"),
            host.join("narrator.jar"),
        )?;
        fs::write(
            host.join(&relative),
            args.replace(
                "-DlegacyClassPath=",
                &format!(
                    "-DlegacyClassPath=narrator.jar{}",
                    runtime.platform.separator()
                ),
            ),
        )?;
        let argfile = runtime
            .server_argfile_in(&host, &relative, self.root, self.job)
            .await?;
        let port = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))?
            .local_addr()?
            .port();
        let seed = self.run.seed();
        let options = if self.run.headless {
            String::new()
        } else {
            fs::read_to_string(game.join("options.txt"))?
        };
        let distance = |key: &str, minimum| {
            options
                .lines()
                .find_map(|line| line.strip_prefix(key)?.parse::<u32>().ok())
                .unwrap_or(minimum)
                .clamp(minimum, 32)
        };
        let view = distance("renderDistance:", 6);
        let simulation = distance("simulationDistance:", 4);
        fs::write(host.join("server.properties"),format!("server-ip=127.0.0.1\nserver-port={port}\nonline-mode={online}\nmax-players=1\nallow-flight=true\nlevel-seed={seed}\nview-distance={view}\nsimulation-distance={simulation}\nmax-tick-time=-1\nspawn-protection=0\n"))?;
        let mut server_args = vec![
            GC_LOG.into(),
            "-Xms1G".into(),
            "-XX:+ExitOnOutOfMemoryError".into(),
            format!("-Xmx{server_mib}M"),
            "-Djava.awt.headless=true".into(),
            "-Dterminal.jline=false".into(),
            control.clone(),
            argfile,
            "nogui".into(),
        ];
        if let Some(credentials) = session {
            let profile = credentials
                .profile
                .as_ref()
                .context("No benchmark player profile")?;
            server_args.insert(1, format!("-Daurambench.player={}", profile.name));
        }
        if self.run.terrain.is_some() || self.run.author.is_some() {
            server_args.extend(["--universe".into(), out.to_string_lossy().into_owned()]);
        }
        self.job.phase("bench", "Benchmark", true);
        self.job.progress("bench", "Starting local server", 0, 0);
        children
            .launch(
                "server",
                &host,
                out,
                java_bridge::command(&self.ready.java, &server_args)?,
                vec![],
            )
            .await?;
        let mut last = String::new();
        let mut started = false;
        let mut system = sysinfo::System::new();
        let mut memory = fs::File::create_new(out.join("rss.csv"))?;
        writeln!(memory, "time_ns,side,rss_bytes")?;
        let mut next = std::time::Instant::now();
        while !children.exited(out)? {
            if std::time::Instant::now() >= next {
                for (side, child) in &children.processes {
                    if let Some(pid) = child.id().map(sysinfo::Pid::from_u32) {
                        system.refresh_processes_specifics(
                            sysinfo::ProcessesToUpdate::Some(&[pid]),
                            false,
                            sysinfo::ProcessRefreshKind::nothing().with_memory(),
                        );
                        if let Some(process) = system.process(pid) {
                            let stamp = std::time::SystemTime::now()
                                .duration_since(std::time::UNIX_EPOCH)?
                                .as_nanos();
                            writeln!(memory, "{stamp},{side},{}", process.memory())?;
                        }
                    }
                }
                next = std::time::Instant::now() + Duration::from_secs(1);
            }
            if !started && out.join("listening.json").exists() {
                let server: Value = storage::read_json(&out.join("listening.json"))?;
                ensure!(
                    server["port"] == port,
                    "Unexpected server port: {}",
                    server["port"]
                );
                let session = session.context("Unexpected client request in headless mode")?;
                let command = self.client(&game, session, client_mib, &control, port)?;
                children
                    .launch(
                        "client",
                        &game,
                        out,
                        command,
                        vec![
                            session.minecraft_token.clone(),
                            session.refresh_token.clone(),
                        ],
                    )
                    .await?;
                started = true;
            }
            let mut current = phase(out, "server")?;
            if started {
                let client = phase(out, "client")?;
                if current != client {
                    current.push_str(&format!(" · {client}"));
                }
            }
            if self.run.terrain.is_some() {
                if let Some(data) =
                    storage::read_optional::<Value>(&out.join("terrain-progress.json"))?
                {
                    current = format!("{current}: {}/{} chunks", data["chunks"], data["total"]);
                    if let Some(seconds) = data["etaSeconds"].as_u64() {
                        current.push_str(&format!(", ETA {seconds}s"));
                    }
                }
            }
            let (current, seconds) = progress(self.run, &current)?;
            if last != current {
                self.job.progress(
                    "bench",
                    &current,
                    seconds,
                    if self.run.takes.is_empty() {
                        0
                    } else {
                        self.run.duration.as_secs()
                    },
                );
                last = current;
            }
            sleep(Duration::from_millis(250)).await;
        }
        Ok(())
    }

    fn client(
        &self,
        game: &Path,
        session: &Credentials,
        memory: u64,
        control: &str,
        port: u16,
    ) -> Result<(Command, Option<Vec<u8>>)> {
        let runtime = &self.runner.runtime;
        let mut args = runtime.arguments_for(
            self.ready,
            session,
            &self.runner.settings,
            game,
            self.root.join("natives"),
        )?;
        args.retain(|arg| !arg.starts_with("-Xms") && !arg.starts_with("-Xmx"));
        let main = self.ready.forge["mainClass"]
            .as_str()
            .context("Missing Forge entry point")?;
        let index = args
            .iter()
            .position(|arg| arg == main)
            .context("Missing main class")?;
        let mut game_args = args.split_off(index + 1);
        args.pop();
        args.extend([
            control.into(),
            GC_LOG.into(),
            "-Xms1G".into(),
            format!("-Xmx{memory}M"),
        ]);
        let assets = self.run.assets();
        #[cfg(target_os = "macos")]
        let mut glfw = std::path::PathBuf::new();
        if self.run.hidden {
            #[cfg(target_os = "macos")]
            args.extend([
                "-Dapple.awt.UIElement=true".into(),
                format!("-agentpath:{}", assets.join("background.dylib").display()),
            ]);
            args.extend([
                "--add-exports=java.base/jdk.internal.org.objectweb.asm=ALL-UNNAMED".into(),
                format!("-javaagent:{}", assets.join("hidden.jar").display()),
            ]);
            game_args.extend([
                "--width".into(),
                "854".into(),
                "--height".into(),
                "480".into(),
            ]);
        } else {
            #[cfg(target_os = "macos")]
            {
                glfw = crate::mac_game_helper::prepare_glfw(runtime, self.ready)?;
                args.push(format!("-Dorg.lwjgl.glfw.libname={}", glfw.display()));
            }
        }
        args.push(main.into());
        game_args.extend(["--quickPlayMultiplayer".into(), format!("127.0.0.1:{port}")]);
        #[cfg(unix)]
        if self.run.hidden {
            args.extend(game_args);
            let mut command = Command::new(&self.ready.java);
            command.arg("@/dev/fd/0");
            return Ok((command, Some(runtime::argfile(&args).into_bytes())));
        }
        storage::atomic_write(&game.join("jvm.args"), runtime::argfile(&args).as_bytes())?;
        game_args.insert(0, "@jvm.args".into());
        if self.run.hidden {
            java_bridge::command(&self.ready.java, &game_args)
        } else {
            java_bridge::game_command(
                &self.ready.java,
                &game_args,
                self.root,
                crate::game::GameProfile::Standard,
                #[cfg(target_os = "macos")]
                &glfw,
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disconnect_retains_the_server_reason_without_copying_chat() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let message =
            || explain_exit(dir.path(), anyhow::anyhow!("DisconnectedScreen")).to_string();
        storage::write_json(
            &dir.path().join("server-stage.json"),
            &serde_json::json!({"phase":"Timed out: Waiting for visible meshes"}),
        )?;
        assert!(message().contains("visible meshes"));
        fs::write(
            dir.path().join("server.log"),
            "private lost connection: This server requires the Adapt mod",
        )?;
        assert!(message().contains("Adapt handshake") && !message().contains("private"));
        Ok(())
    }

    #[test]
    fn memory_failure_explains_the_side_without_echoing_private_logs() -> Result<()> {
        let dir = tempfile::tempdir()?;
        fs::write(
            dir.path().join("server.log"),
            "private: java.lang.OutOfMemoryError: Java heap space",
        )?;
        let message = explain_exit(dir.path(), anyhow::anyhow!("exit 3")).to_string();
        assert!(message.contains("server") && !message.contains("private"));
        Ok(())
    }

    #[tokio::test]
    async fn premature_exit_keeps_failure_stage_and_redacts_log() -> Result<()> {
        let out = tempfile::tempdir()?;
        let root = out.path();
        storage::write_json(
            &root.join("client-stage.json"),
            &serde_json::json!({"phase":"Waiting for terrain"}),
        )?;
        let mut children = Children::default();
        let mut command = Command::new(if cfg!(windows) { "cmd" } else { "sh" });
        command.args([
            if cfg!(windows) { "/c" } else { "-c" },
            "echo sentinel-private",
        ]);
        children
            .launch(
                "client",
                root,
                root,
                (command, None),
                vec!["sentinel-private".into()],
            )
            .await?;
        children.processes[0].1.wait().await?;
        assert!(children
            .exited(root)
            .unwrap_err()
            .to_string()
            .contains("Waiting for terrain"));
        assert!(timeout_reason(root).contains("client: Waiting for terrain"));
        children.finish().await?;
        let log = fs::read_to_string(root.join("client.log"))?;
        assert!(!log.trim().is_empty() && !log.contains("sentinel-private"));
        super::super::recovery::children_stopped(root)
    }
}
