# Auram Launcher

Native Tauri 2 launcher for the Auram Minecraft 1.20.1 Forge pack. Supports Apple Silicon macOS and Windows x64. React, TypeScript, shadcn/ui, Rust, and pnpm; no Flutter/Dart installation is needed.

The launcher icon uses the purple Auram mark on an OLED-black background. The game uses the pack's purple unicorn and its own native application identity. `pnpm icons` regenerates both icon sets. See [native game branding](docs/GAME_BRANDING.md).

Choose **Benchmark** beside **Play** to run the three-minute suite. See [AuramBench](docs/BENCHMARK.md) for repeatable agent runs, QA exports and custom factory tours.

## Development

Install Node 24, pnpm 11.15.1, Rust 1.93 or newer, and the native Tauri prerequisites: Xcode Command Line Tools on macOS; Microsoft C++ build tools and WebView2 on Windows.

```sh
pnpm install --frozen-lockfile
pnpm dev
```

`pnpm dev` opens the native application with Vite hot reload. `pnpm frontend:dev` is the internal frontend server. Development stores data in `AuramLauncherDev` under the platform's local application-data directory, uses a separate credential namespace, and never installs production launcher updates. Set `AURAM_DATA_DIR` to override development storage.

```sh
pnpm check
pnpm test
cargo fmt --manifest-path src-tauri/Cargo.toml -- --check
cargo clippy --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings
cargo test --manifest-path src-tauri/Cargo.toml --lib
pnpm build --no-bundle
```

Bundled production builds require `TAURI_SIGNING_PRIVATE_KEY` and its optional `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`. The public key is embedded in the Tauri configuration. Private keys must remain outside Git. Xcode 27 requires release build-tool stripping to stay disabled; the Cargo release profile accounts for this.

## Playing and managing files

Play shows the installed pack, its status, and the next action. Use the sidebar to switch between Play, Servers, and Settings. In a narrow window, use the tabs at the bottom. **Settings → Appearance** follows the system by default, or you can choose Light or Dark for the launcher and its native window.

Type `/bug` in Minecraft chat to bring the launcher forward with **Bug report** selected and the cursor in **Title**. It works in singleplayer and multiplayer. An unfinished feature request stays separate. You can also start the launcher with `--report-bug`. If the launcher was closed, startup updates wait until you close the dialog.

Use **Report an issue** above the account switcher to file a bug or feature request in the public Auram pack tracker. Format the description in the editor and select game screenshots, attach files, drop images, or paste them. **Submit Issue** uses your GitHub CLI login (`gh auth login`). Selected images go into an unlisted Gist on your account and appear in the issue. Image reports require Gist access (`gh auth refresh -h github.com -s gist`). Text-only reports skip the upload. Auram saves the draft locally until submission succeeds.

With no signed-in account, Auram starts as **Player** with a warning triangle and **Offline** in the account switcher. Open the switcher and choose **Edit offline username** to change it. Use 3–16 letters (A–Z), numbers or underscores. The name determines your offline player ID, so changing it can give you a different inventory on a server.

For servers that verify accounts, open the switcher, choose **Sign in to Microsoft**, then click **Copy Code**. That click copies the displayed code and opens Microsoft in your browser. Complete sign-in to select your Microsoft profile. **Switch to offline mode** lets you play locally without signing out. Select your saved Microsoft name to switch back, or **Sign out** from the Microsoft profile to remove it. Auram remembers the offline name between sessions.

Refresh credentials are stored in macOS Keychain or Windows Credential Manager. Windows stores large sessions as bounded binary credential entries with an atomic commit pointer, avoiding the 2,560-byte per-entry limit and UTF-16 password expansion. Interrupted saves preserve the previous session, existing single-entry sessions migrate on their next save, and sign-out removes active and staged credentials. Microsoft can require reauthentication after revocation or policy changes.

On startup, Auram checks launcher updates, then automatically checks and updates an already installed client pack. The Play button stays disabled until the real pack update finishes. An offline account skips Microsoft authentication, not downloads or update checks. If the update service is unreachable, you can launch the installed version with the selected account. A failed Microsoft refresh won’t silently switch you offline. Cancellation, invalid metadata, integrity failures and local installation errors keep launch blocked and show **Retry pack update** on the Play button. A fresh installation still starts with **Install Auram**. Startup preparation runs once per launcher process; explicit retries start a new attempt.

Pack updates verify bundled shaders and managed configuration on disk. Minecraft options, shader presets, Oculus, JEI and Embeddium settings receive new defaults without replacing player overrides. Repair checks the full pack, including unchanged mods.

Pack updates use signed partial archives when the installed baseline can reach the target in up to eight required archives. Fresh installs and larger updates use one persistent sparse Git cache. A scoped replacement resets four payload folders and retains their originals in a backup. Shared Java, Mojang assets, libraries, and Forge runtime files carry across pack updates. Interrupted transactions recover on the next start. See the [pack update and backup rules](docs/PACK_UPDATES.md).

Use **Change version** on Play to search released builds and pin an exact version. Switching restores the selected build's managed mods, configuration, shaders, scripts, and KubeJS files. **Follow latest** installs the latest release and resumes automatic pack updates.

Operation progress shows completed, skipped, active and upcoming segmented steps and one aggregate batch bar with ready/total file counts. Completed steps keep their checkmarks while active and upcoming steps retain their step numbers. Counted directory preparation, destination validation, file replacement/removal and recovery show their own progress before or after transfers. Download batches use a fixed byte total when all sizes are known, otherwise a fixed file count. The displayed percentage measures verified, ready content. Reused cache files count as ready without adding network traffic. Metadata, extraction, and installer steps remain indeterminate instead of claiming an invented percentage. Individual task cards and task-list controls are not displayed. Cancellation remains available while work is running.

Local managed-file inspection, Java/Forge snapshot checks, mod metadata reads, runtime-cache preparation and private staging copies use a dedicated worker pool sized to the available CPU cores (up to 32). These blocking operations run off the async executor. File counts advance on completed work; the journaled activation/rollback stays ordered. For profiling, `AURAM_FILE_WORKERS=1` forces a serial run; normal use detects the worker count automatically. Checksum dependencies are optimized in development too, so `pnpm dev` does not spend excessive time in debug hash routines.

Notifications float in the top-right corner and blur the content behind them. Each has its own three-second lifetime, slides in, and fades out. Click a notification to dismiss it early. Concurrent notifications stack without moving the page. Startup failures remain retryable from the Play button after their notification disappears.

**Force reinstall** in **Your installation** permanently deletes the entire client instance, including local worlds and custom files, before installing a fresh pack. Back up anything you want to keep before confirming. It retains your sign-in, settings, server instances, and shared download caches. A failed or cancelled reinstall does not restore deleted client files; use **Install Auram** to retry. Regular updates and repair continue preserving user data.

Production data lives at `~/Library/Application Support/AuramLauncher` on macOS and `%LOCALAPPDATA%\AuramLauncher` on Windows. In **Settings → Storage**, choose a parent directory to place an `AuramLauncher` folder inside it, or use **Reset to default**. Existing client/server workspace files, worlds, shared caches, settings and partial downloads are copied and checksum-verified before the active location switches. Auram then removes only matching originals and restarts. The app and data can live on different drives; choose the Windows app folder in the installer, or move Auram.app in Finder. See [data-location behavior and recovery](docs/DATA_LOCATION.md). Use **Settings → Files & diagnostics** to open the data and log folders or repair the installation. Open the client folder from Play or a local server folder from its console. The managed Java distribution is checksum-pinned.

Launching Minecraft opens **Live log**, which shows the client's `logs/latest.log` while the game runs. Scroll up to read earlier lines, or sideways to see long lines. Select **Bottom** or scroll back to the end to follow new lines again. If the game closes while you're viewing the log, the launcher returns to **Play**.

Minecraft stays running when its launcher window closes. The launcher remains in the background while collecting redacted logs; reopening the application shows the existing window. Java failures and early game exits are reported with a log location.

**Settings → Game performance mode** is on by default and applies the next time you press **Play**. On Mac, Auram asks to stay active and identifies itself as a game. macOS decides whether to enable Game Mode in full screen. On Windows, the game requests Above Normal priority and HighQoS. The game can still run if Windows declines. The launcher, servers, installers, benchmarks and routine headless tests keep their normal scheduling.

When the installed pack version changes, the launcher copies the release's `minecraft/defaultconfigs/` files into `serverconfig/` in every existing single-player save. It overwrites matching config files and leaves other files in the save alone. First installs and same-version repairs do not reapply the templates.

Game memory is automatic by default. Auram picks a **12 GB** heap with low-memory JVM flags on systems above **23 GB** and up to **35 GB** of RAM. Systems above **35 GB** use **20 GB** with high-memory flags. Systems with up to **23 GB** use **9 GB** with low-memory flags, as does the fallback when RAM detection fails. Clear **Manage memory automatically** in Settings to save a custom heap from **4 to 32 GB**. Manual heaps of **12 GB** or more use high-memory flags. Changes take effect on the next game launch.

The memory card estimates total usage at about **2 GB above the heap** for Distant Horizons off-heap memory. It flags out-of-memory risk under **9 GB**, recommends disabling Distant Horizons rendering under **12 GB**, and warns about instability during demanding workloads above **20 GB**. Automatic mode shows the same guidance for its selected heap.

macOS uses native ARM64 Azul Zulu Java 17.0.21, the same vendor/runtime family as the old launcher's 17.0.18, and retains `-XstartOnFirstThread`. Minecraft 1.20.1's JNA 5.12.1 can abort inside `dispatch.c` when macOS produces a long library-loading error ([upstream fix](https://github.com/java-native-access/jna/pull/1456)). On macOS the launcher uses the matched JNA/JNA-platform 5.13.0 libraries and checksums from [Mojang's 1.20.2 metadata](https://piston-meta.mojang.com/v1/packages/2b1c2be7cf1d1137b77716962b71e147b614c50c/1.20.2.json), including Forge's merge-module references. Only those two libraries change; Minecraft remains 1.20.1. Upstream metadata and existing runtime cache files are retained.

## Servers

The Server tab lists your saved instances. A fresh installation has none. Choose **Add server**, then select an existing/new local directory with the native folder picker or enter an SFTP connection. Each instance remembers its own name, destination, last known version and credentials. Existing single SFTP connections are adopted; no default local server is added. Removing a server from the list leaves its files in place.

Click a row to open its details and automatically read `auram.json` from the local folder or SFTP host. The row and dialog both offer **Full Deploy** for an unknown version, **Deploy Update N** for a newer build, **Switch to N** for an older or alternate build, or **Up to date** for a matching version. The list displays the last successfully observed version; connection errors retain that cache and do not pretend the version file is missing. Edit the server settings in the details dialog and save to inspect the new destination. Closing the dialog or leaving the Server tab cancels that dialog’s version check and releases its busy state; it never cancels an unrelated deployment. Dialogs fade in without moving on wide windows and open from the bottom below 640 px. The server editor keeps its heading and actions in view while the form scrolls, unless the available height is too short. Server forms stay open on outside clicks and swipes.

**Change version** in a server's details chooses that server's deployment target. Servers follow the installed client build by default, and each can pin a different build. Local deployments provision the selected build's Forge runtime. SFTP requires matching Forge on the host. On pack version changes, both local and SFTP deployments reapply released default configs to the existing server world without replacing the world or deleting other config files.

Deploy closes the dialog and reports progress in the bottom bar. It automatically prepares server inputs from the installed client pack’s immutable commit and `server_config.conf` rules. No separate local build/update step is required for SFTP. Matching Forge files, Java 17, cached mod metadata and verified downloads are reused. Local destinations receive Forge runtime files, start scripts and defaults as well as the versioned pack payload; author-specific worlds/access lists are omitted.

After deploying a local server, select **Start server** to open its console in the sidebar. Send Minecraft commands there, open the server folder, or start, stop and restart the process. The sidebar’s close button saves and stops the server before closing the console. Closing the launcher window leaves running servers available through the console. Stop a local server before deploying to its folder or restarting the launcher.

Local server settings save a maximum JVM heap from 12 to 30 GB. The launcher starts the dedicated JVM at 12 GB and applies the saved limit on the next start. It retains additional JVM options from `user_jvm_args.txt`.

When a local server has no EULA acceptance recorded, **Start server** opens a dialog with the Minecraft EULA. Choose **Agree** to save `eula=true` in that server’s `eula.txt` and continue starting it. The server folder also contains `run.sh` and `run.bat` for standalone use. Those scripts use the heap flags in `user_jvm_args.txt` and prefer the launcher’s managed Java 17 on the same machine. A copied server requires Java 17 at its destination.

**SFTP instances** store credentials securely, detect the remote `auram.json` version, plan changelist-based updates without recursively scanning or hashing remote files, and start with twenty separate connections and adapt to actual server limits. It understands `.jar.client` names and preserves worlds, properties and runtime files. If no usable version/update route exists, **Full deploy** replaces only `mods`, `scripts`, `config` and `kubejs`, including custom files inside those directories, while retaining their originals as backups. Stop the remote server before deploying. See [SFTP deployment and recovery](docs/SFTP_DEPLOYMENT.md) for scope, credential storage, comparison rules, and verification.

## Microsoft application registration

The default application ID is the existing registration previously used by Auram's `microshaft` package. It supports device sign-in with `XboxLive.signin offline_access` without changing Entra. The code is needed when adding or reauthorizing an account; subsequent launches silently renew the stored refresh credentials.

An optional advanced browser-callback mode implements authorization-code flow with PKCE. Enable it only for an authorized registration with the native redirect `http://localhost/oauth/callback` configured. The existing registration currently rejects that redirect, so it is not the default. An independently registered replacement may require Minecraft service authorization. No client secret belongs in the desktop app. Authentication errors retain credentials on transient failures; real-account login and renewal still require account interaction to exercise live.

## Releases

Commit, integrate, and push the desired source to `main`, then run:

```sh
pnpm release
```

The command fetches remote refs, captures `origin/main`, and normally pushes that SHA to `origin/release`. Git itself rejects divergence; the command never force-pushes or adds a version-bump/merge commit. Repeating it observes or retries the workflow for the same commit.

Build `N` is the full reachable commit count, `git rev-list --count <commit>`. The UI/release title displays Build N, the tag is `build-N`, and Tauri uses `0.0.N`. GitHub checkout uses complete history. Version configuration and metadata are generated during each build.

Run `pnpm release` from any development machine with Git and authenticated GitHub CLI when publication is wanted. GitHub Actions builds the native ARM64 Mac DMG/updater on `macos-15` and the Windows x64 per-user NSIS installer on `windows-2022`, from the same captured commit with frozen dependencies. A single publishing job waits for both platforms, checks artifact hashes and updater signatures against the embedded public key, creates `latest.json`, `build.json` and `SHA256SUMS`, and publishes the completed draft. The command observes the workflow and reports the release URL. Closing the command does not stop the workflow. Published tags/assets remain immutable; retries observe or rerun the same workflow without adding commits. Retrying an older build does not demote a newer latest release.

Both packaging jobs use the persistent `TAURI_SIGNING_PRIVATE_KEY` repository Actions secret and optional `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`; only the public key is committed. Basic compile/lint/test checks run locally before publication. The optional Actions CI is Windows-only and manually dispatched. For optional local Mac packaging, `scripts/local-mac.mjs` still supports `TAURI_SIGNING_PRIVATE_KEY`, `AURAM_UPDATER_PRIVATE_KEY_FILE`, or an ignored `.auram-release.local.json` containing `{ "updaterKeyFile": "/secure/path/updater.key" }`. No production signing credentials are required by `pnpm dev`.

Production checks the latest GitHub release on startup, verifies the update signature, installs a newer build, and restarts. An unavailable endpoint or invalid signature leaves the installed launcher usable. Automatic attempts are recorded to avoid repeated installation loops. Use **Settings → Launcher updates** to see the build number or check again. The Flutter launcher needs a one-time manual upgrade because it never contained a self-updater.

Updater signing is independent of OS distribution signing. The initial pipeline uses macOS ad-hoc signing and unsigned Windows installers unless platform credentials are configured. macOS may require allowing the first installation in Privacy & Security, and Windows may display reputation warnings. Developer ID signing/notarization and Authenticode credentials are separate from the required updater private key.

## Isolated live verification

`cargo run --manifest-path src-tauri/Cargo.toml --no-default-features --example inspect_pack` resolves and verifies real pack metadata.

`cargo run --manifest-path src-tauri/Cargo.toml --no-default-features --example verify_runtime -- --client` provisions and verifies Java, Forge, and Mojang resources under a temporary test directory. Repeating it reports transferred download bytes, allowing cache reuse to be verified.

On Apple Silicon, `cargo run --manifest-path src-tauri/Cargo.toml --no-default-features --example verify_macos_compat` runs a headless native regression against the actual managed Java and client libraries: JNA long-error handling, OSHI CPU/memory queries, Unicode/space paths, and both JVM tuning profiles at 4, 9, 11, 12, and 20 GiB. It uses isolated temporary runtime data, requires no account, and does not launch Minecraft or exercise gameplay. Set `AURAM_VERIFY_RUNTIME_DIR` to select a separate verification cache.

`cargo run --manifest-path src-tauri/Cargo.toml --no-default-features --example verify_server` builds the real pack server in that same isolated directory. It does not accept the EULA or start a server automatically.

`cargo run --manifest-path src-tauri/Cargo.toml --no-default-features --example verify_auto_memory -- /path/to/isolated/data` starts managed Java headlessly with this computer's automatic preset and checks the actual maximum and initial heap values.

The optional Rust `qa` feature requires `AURAM_QA_DATA_DIR`, uses separate credentials, and allows a fixture update endpoint through `AURAM_QA_UPDATE_URL`. It is excluded from published release builds. QA sessions and artifacts stay in ignored `.qa/` storage.

`cargo run --manifest-path src-tauri/Cargo.toml --no-default-features --example bench_local_files -- /absolute/path/to/server` compares serial and parallel checksum inspection of the same warm-cache files, read-only. The optional second argument limits bytes (default 256 MiB). Existing mutable server files may differ from their recorded hashes; both benchmark modes must produce identical results. `verify_server` reuses the selected installed pack if its isolated data directory already has an installation, allowing repeat-build measurements without changing pack versions.
