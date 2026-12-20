# AuramBench

## Run it from the launcher

Close the game, select **Benchmark** next to **Play**, read the Minecraft EULA link and choose **Start benchmark** if you agree. Keep the game in front. The launcher prepares private copies of the selected pack, starts a loopback dedicated server and joins it with your selected account. For an offline player, only this temporary server runs without account verification. Downloads, terrain setup, JEI, shader preparation, the initial minute of warm-up and scene rehearsals take extra time. The timer advances only during measurement.

`consumer` revision 1 measures 72 seconds of Overworld flight, 60 seconds around a working factory and 48 seconds of high-FOV turns and hand swings. Both processes close automatically. Cancel from the launcher. If a run fails, check the stage and error, address the cause and choose **Retry**. An incomplete attempt never replaces a completed result.

**Rendered/s** measures game output. **FPS** counts real plus generated presentations, excluding repeated holds. Neither proves monitor scanout. Lower p99 frame times and p95 server tick times mean shorter delays. **Run again** repeats the suite. The dialog shows the previous matching run when available. **Open folder** opens the private result under `benchmarks/run-…` in launcher data. **Export QA** writes a local ZIP there with an allowlisted JSON report. Share only that ZIP. Raw runs can contain account names, paths, logs and images. No automatic submission.

The runner uses the selected release, falling back to the installed release and then the current release. A matching installation contributes graphics options, shader settings, Embeddium, Voxy and AuramFlow config. It does not contribute saves, servers or arbitrary mod jars. The benchmark disables unfocused throttling and audio, and omits two incompatible multiplayer mods (Portalix and Touch N Motion) in its temporary copies. It does not change Play, the selected release, or installed settings.

## Agent quick start

Build once in the launcher checkout. Use the executable in `src-tauri/target/release` on your PATH. No pack checkout is needed. Use a new output directory for each run. `--accept-eula` is the caller's agreement to the Minecraft server EULA. Client runs use the selected launcher account, including offline mode. `--data DIR` selects a separate launcher data root, not a path to a personal game instance.

```sh
cargo build --release --manifest-path src-tauri/Cargo.toml --no-default-features --features bench-cli --bin auram
auram bench list --json
auram bench provision --json
auram bench run overworld.flyby:120s portals.recursion:60s --hidden --accept-eula --output fly --json
auram bench run factory.megabase:90s --headless --accept-eula --output ticks --json
```

`provision` is optional. It verifies and caches pack and runtime inputs, not a writable instance. Without `--snapshot` the runner prepares just the route. Use `reference` for the four-scene traversal or `endurance` for the longer mixed suite. `--hidden` uses a real GPU in an invisible window, not a display pacing test. `--headless` runs the dedicated simulation alone. Don't compare these modes. Do not run unrelated workloads alongside a serious comparison.

### Compare builds and isolate a regression

```sh
auram bench prepare --radius 16 --accept-eula --output terrain --json
auram bench run factory.megabase:90s --snapshot terrain --hidden --repeat 3 --accept-eula --output baseline --json
manifest=baseline/condition-1-r1/manifest.json
auram bench replay "$manifest" --snapshot terrain --candidate replacements --repeat 3 --accept-eula --output candidate --json
auram bench compare baseline candidate --max-frame-ms-regression 1 --max-tick-ms-regression 0.5 --json
auram bench replay "$manifest" --snapshot terrain --profile both --accept-eula --output cpu --json
auram bench replay "$manifest" --snapshot terrain --profile alloc --jfr --accept-eula --output alloc --json
auram bench replay "$manifest" --snapshot terrain --profile clean --screenshots --accept-eula --output evidence --json
auram bench run flow.whiplash:48s --settings flow-off,flow-on --repeat 3 --hidden --snapshot terrain --accept-eula --output matrix --json
auram bench compare matrix matrix --baseline-condition 1 --candidate-condition 2 --json
```

Put trusted local replacement files in `replacements/mods`, `replacements/config` or `replacements/shaderpacks` with the **original relative filenames**. Use `inputs.json` to identify staged names. Replacements apply only to matching copies. Compare reports list changed files, conditions, medians, sample counts, ranges and candidate minus baseline deltas. Check `matched`, `mismatches`, `notes` and metric `evidence` before drawing conclusions. The matrix alternates condition order across repetitions. The default is one exploratory run. Use at least three independent repeats per condition and the same verified snapshot for a decision. A CPU or visual replay is for diagnosis, not a clean score.

`--json` emits one document on stdout and progress events on stderr. Check the schema and status. Exit 0 means the operation completed, not necessarily an improvement. Exit 2 means invalid CLI syntax, 3 incomplete or inconclusive against thresholds, 4 a supported regression over a threshold, and 130 cancellation. Use Ctrl-C once to cancel and wait for cleanup. `status RUN` shows current ownership and stages. `recover RUN` reclaims stopped, abandoned scratch data using the same data root. Target an individual repetition. `replay RUN/manifest.json --only 2` retries take two with the recorded route, a fresh output, the original snapshot and any required replacements.

Open `report.html` offline. `analyze RUN --json` recomputes `analysis.json` and the report from raw files without overwriting the original verdict. `export RUN --output qa.zip` exports one run. Each `take-N` has its own time window, traces and evidence. For Spark use the Auram checkout's `performance/perf inventory`, `ingest` and `report take-N` with `--root RUN`, then `info` and `top` for the corresponding source. Normalize the Render thread per frame and Server thread per tick. CPU samples use 4 ms, allocation samples use bytes. The stop marker precedes profile serialization.

Check `tps` and `maxTickGapMs` alongside `tickMs` in comparisons. Tick duration measures execution. The longest gap measures time with no recorded tick executing, including either edge of the measured window and normal waits between ticks. It does not count the work of a slow tick twice. The offline timeline marks the start of the gap. Use the traces to investigate its cause.

### Prepare terrain or record a base

`prepare` defaults to a 128-chunk radius. Expand to 256 or add `--dimension minecraft:the_nether --radius 64` by supplying the previous stopped preparation as `--snapshot` with a fresh output. This also resumes interrupted generation. `overworld.frontier` deliberately starts without a snapshot. `overworld.lod` separately verifies client LOD coverage. `package terrain --output terrain.abworld --compare-gzip` creates a portable Zstandard archive. `import ARCHIVE --sha256 HASH --output DIR` or `fetch HTTPS_URL --bytes SIZE --sha256 HASH --output DIR` requires independently trusted metadata. Don't send personal saves.

```sh
auram bench author my.base --snapshot terrain --output base --accept-eula
auram bench list --recipes base/recipes --json
auram bench run my.base --recipes base/recipes --snapshot base --hidden --accept-eula --output tour --json
```

During `author`, build in the disposable world, enter `/bench pose 0` and `/bench capture exterior`, move to the next view and enter `/bench pose 5000`, then `/bench action sparks`. Finish with `/bench pose 10000` and `/bench finish`. Wait for shutdown. Edit `base/recipes/scenes/my.base.json` and increment its revision. Keep the stopped snapshot immutable. A recorded route is not proof of production. Add a workload counter before claiming a production rate.

## Build the embedded bridge

The desktop and CLI both embed `assets/aurambench.zip`. No player needs a JDK, Python or development tree. Set `PACK` to a clean Auram source checkout. Its `tools/aurambench/runtime` directory holds the verified [AuramBench release](https://github.com/AuramMods/AuramBench/releases): one versioned Forge mod and the two hidden-window helpers. Do not put these in the normal game or server distribution.

```sh
python3 scripts/package-benchmark.py "$PACK"
cargo test --manifest-path src-tauri/Cargo.toml --features bench-cli --lib bench::
```

Commit the matching bundle when changing the bridge or catalog. Its index hashes the reobfuscated mod, hidden agent, macOS helper and recipes. Windows ignores the macOS helper. Production uses verified pack downloads, not a local source directory. For development only, `--pack "$PACK"` on `list`, `prepare`, `run`, `author` or `replay` uses a built pack tree with its matching Forge server libraries. See `tools/aurambench/README.md` in Auram for recipe fields and measurement boundaries. See [native QA](UI_VERIFICATION.md#benchmark) for the isolated test path.
