# Launcher redesign verification

## Benchmark

Use `AURAM_UI_SCENARIO=benchmark node scripts/ui-smoke.mjs bench-benchmark` with the Playwright setup described here. This checks the dialog, focus, cancellation, failure, retry, results and export routing on fixture IPC. Run the Play scenario too. It does not run Minecraft.

For actual macOS IPC and rendering in a background-only test, use a clean disposable data root, never a player directory. The following is for a tester who accepts the Minecraft EULA. It launches the real frontend against a QA-only identity and private loopback server, not a Microsoft session or a visible display. Allow time for initial pack downloads and both JVMs. No build with `qa` should ship.

```sh
pnpm frontend:build && node scripts/package-game-helper.mjs
export TAURI_CONFIG='{"identifier":"art.arcane.auram.benchmarkQA","app":{"windows":[{"label":"main","title":"Auram Bench QA","visible":false,"focus":false,"width":1100,"height":760,"dragDropEnabled":false}]}}'
cargo build --manifest-path src-tauri/Cargo.toml --features qa,tauri/custom-protocol --bin auram-launcher
unset TAURI_CONFIG
export AURAM_QA_DATA_DIR="$(mktemp -d)"
AURAM_QA_UPDATE_URL=http://127.0.0.1:1/fixture AURAM_BENCH_QA=1 AURAM_QA_BENCH_EULA=true src-tauri/target/debug/auram-launcher
```

Check `qa.log` for `benchmark_ui` stages and `exported:`, then `benchmarks/run-*/summary.json` for all three scenes and the local QA ZIP for just the reviewed report. Confirm both child JVMs exited. For manual platform verification use the production build, sign in, choose Benchmark beside Play and start a foreground run. Check resolution, shader, focus, frame/tick results, export and a comparable rerun. Cancel a subsequent run and check that **Play** still starts normally with unchanged settings.

## General launcher checks

Baseline: `8f0d8d8`, with browser fixtures introduced in `0646d08`. The fixture serves the real frontend with a disposable Tauri IPC mock. A recorded command checks routing, not the command's native outcome. The native appearance change updates Tauri configuration and permissions without changing Rust source.

## Where actions moved

| Action | Before | Now | Evidence |
| --- | --- | --- | --- |
| Install, sign in, launch, see running or last exit, retry preparation | Play card and sidebar running badge | Play hero | Fixture: install, sign-in, launch, running and last exit. A startup failure keeps Retry after its notice expires; retry sends initialization before pack preparation. Native: isolated startup only. |
| Choose a folder before installation | Below the Play card | Beside the install decision | Fixture: pending startup allows browsing and destination preview but blocks applying the move. Escape restores chooser focus without a write. |
| Check pack updates, pin an exact version, follow latest, open client folder | Play card and its action tiles | Play → Your installation | Fixture: update and client-folder IPC; keyboard trap, Escape and restored focus in version picker; filtered exact version and Follow latest send distinct arguments. |
| Force reinstall | Play action tiles | Play → Your installation, separate from routine maintenance | Fixture: expected path and worlds warning; backdrop and swipe issue no command; keyboard confirmation issues exactly one reinstall. No files deleted. |
| Select an offline name, switch accounts, sign in or sign out | Sidebar account and sign-in dialog | Account switcher and offline username dialog | Fixture: launch as Player, warning, name validation, edit and cancel, code event, copy/open IPC, sign in, switch back without sign-in, change account and sign out. No live Microsoft account operations. |
| Create, edit or remove local and SFTP instances; choose directory, set heap, edit credentials | Servers tiles and server editor | Servers → Add server or open a named row | Fixture: both target types, chooser result and heap setting, rename and removal, password and key/passphrase save arguments. Outside and swipe leave the form open. No native picker or credential-store writes. |
| Inspect or retry, view and trust host key, choose deployment version, deploy/update | Servers tiles and editor | Servers rows and editor | Fixture: failed inspection and retry, host-key preview without trust on close, explicit trust fingerprint, pin and follow, full deploy, exact switch and update. No SSH connection or real deployment. |
| Start, stop, restart, stop-and-close, open server folder, agree to or cancel EULA | Server tiles, console, sidebar console slots and EULA dialog | Server rows, console, running-server shortcuts and EULA dialog | Fixture: EULA link IPC, Cancel sends no acceptance, Agree resumes for the prompted directory, start/restart/stop/open-folder/stop-and-close target only Workshop and leave Meadow reachable. No real server process. |
| Send commands, read output or errors, follow tail, hold scrollback | Dedicated console | Dedicated console with fixed header and composer | Fixture: command ID/text, live log append during scrollback, End and follow-tail, switching consoles, resizing during a job. No live Minecraft server used. |
| Automatic/manual heap | Settings memory panel | Settings → Game memory | Fixture: keyboard slider, save IPC and return to automatic. Native: saved and read back a manual 20 GiB setting in disposable state. |
| Choose, reset or move data; inspect current/destination and app path | Settings → Installation & data location | Settings → Storage | Fixture: chooser, separate app path, source/destination preview and Escape without write. Confirmed move and reset, recovery from an unavailable drive, and cancel/retry/finish of pending moves reach their distinct mocked paths. No real relocation or restart. |
| Open data/logs, repair installation | Settings panels | Settings → Files & diagnostics | Fixture: data/log folder and repair IPC. No real Finder or repair operation. |
| See build and check launcher updates | Sidebar footer | Settings → Launcher updates | Fixture: manual check, failure and retry. Native: isolated check against an invalid local endpoint, no download. |
| Edit Microsoft application ID and browser-callback mode | Settings advanced form | Settings → Advanced authentication | Fixture: controls and settings save IPC. No live identity provider used. |
| Appearance | Forced dark | Settings → Appearance | Fixture: live System change, explicit override, reload retention and reduced motion. Native: switched to Light. |
| Inspect progress, cancel, dismiss notices | Bottom progress and floating notices | Compact bottom progress, scrollable details and floating notices | Fixture: byte, file and unknown progress, cached counts, keyboard scroll to counts, resize with Cancel visible, cancelling/cancelled states, stacked notices and independent dismiss/expiry. No real transfer cancellation. |

## Evidence and repeatable checks

- Chromium fixtures passed in Dark and Light at widths 390, 639, 640, 800 and 1100. Evidence is in `.qa/ui-before`, `.qa/ui-after`, `.qa/ui-after-light` and `.qa/motion-captures`. The 390-pixel captures show the feathered Play artwork, sticky header, content blurred through the tab bar, and the final action clearing the tab bar. Wide captures show the native browser thumb before hover, on hover and after a pointer drag.
- The expanded fixture suite passed at the same five widths in both themes in Chromium and headless WebKit. The interaction reruns are in `.qa/ui-focus-dark`, `.qa/ui-focus-light`, `.qa/ui-final-webkit-dark`, and `.qa/ui-final-webkit-light`. In the headless WebKit captures, text under the bottom bar still looked sharp. Judge the macOS blur from the native Tauri capture below, not from those WebKit captures.
- The final interaction pass fixed two bugs. Dismissing the Play, storage, and server editor dialogs restores the control that opened them, including after a macOS WebKit mouse click or the asynchronous folder selection. A control that gets focus during entry becomes visible without jumping out from under the pointer. The fixture holds the Game memory entrance at its starting offset and clicks the checkbox before releasing the animation.
- The fixture checked the stagger with two and 24 rows, the 400 ms cap, immediate focus visibility and reduced motion. It used Chromium wheel input and scrollbar drag, and checked log scrollback and keyboard End. The phone-width swipe used synthetic touch events, not physical hardware.
- At 390×500 in both themes, the Chromium and WebKit fixtures confirmed that Reduce Motion leaves a static Play sky, opens the version flyout without motion, restores focus on Escape, dismisses a notice immediately, and shows indeterminate work without pulsing or spinning. With ordinary motion on, the glint and headline still animate and the Settings entrance does not replay on theme or progress changes. Chromium also verified stacked notices and their normal expiry. See `.qa/reduced-motion-*` for captures.
- The `edges` fixture blocks the React entry and reads the launch canvas at 390×500. Chromium and WebKit both show the system colors with no saved preference and honor saved Light on a dark system and saved Dark on a light system. A separate run against the production frontend with its entry blocked verified that the loaded stylesheet matches the launch canvas and legible text colors in all four cases. See `.qa/startup-appearance*/startup-appearance.json`. This checks the web content before React mounts, not the native title bar before the webview loads.
- Matched motion clips in `.qa/review-motion.yCPvCJ` show the 24-row list entering, wheeling to the end and back at 390×500 and 1100×760, then dragging the thumb at 1100×760. The baseline runs in its only theme, Dark; the redesign runs in Dark and Light. All runs reached the end and the wide thumb drag moved the list by over 100 px. The redesign's narrow clips show the two glass edges extending and retracting as the rows pass underneath. These are Chromium recordings, not WebView2 evidence.
- The Play fixture forced WebGL context creation to fail. The CSS sky and its top-edge mask remained, the canvas was removed, and the install and launch controls still worked. `.qa/ui-play-parity` contains the 390×500 fallback and device-code captures plus the recorded IPC calls.
- A native macOS Play comparison at 390×500 and 1100×760 showed a visible band where the original feather reached full opacity, especially with the live aurora in Light. The longer, eased mask starts on the canvas and reaches full strength after 56 px at the narrow size and 88 px at the wide size. In both themes, the new mask cut the color difference at the old endpoint while leaving the fully revealed sky and the Install button interior unchanged. Matched static-sky frames and separate live aurora captures are in `.qa/native-hero.hb0VrF` (before) and `.qa/native-hero.Z9MKsk` (after).
- `.qa/ui-server-parity-light` contains the phone-width EULA capture and recorded calls for lifecycle, both editor types and deployment selection. The arguments carry synthetic paths and credentials only.
- `.qa/ui-settings-parity-light` contains file progress and stacked notices at 390×500 plus recorded Settings calls. The move fixture changes its returned status without moving anything on disk or relaunching.
- `.qa/ui-edge-parity` and `.qa/ui-edge-parity-light` cover a long server name and storage path, keyboard access to the separate console action, and log space below the long title. A 33-version picker scrolls to the top before the sheet follows the drag, then dismisses without switching versions and restores focus. A simulated visual viewport resize confirms bottom anchoring, not real keyboard behavior. A notice and Cancel are visible together; status polling, progress changes and a live System theme change leave the Settings entrance at rest.
- Before/after frame samples in `.qa/trace-before` and `.qa/trace-after` use a 24-row list and a log that appends during the test. At 390 and 1100 pixels, each 60-frame run had a 16.7–16.8 ms 95th-percentile interval and no interval over 25 ms. Disabling the new backdrop filters made no material difference in this short headless sample. This is not a native frame-rate benchmark.
- The isolated macOS app at 390×500 showed the native title bar switching with Light and Dark, and System restoring the host's appearance. It also opened with the previously saved Light setting. Accessibility scrolling moved the content under both feathered edges, and the native app saved a manual 20 GiB heap in the disposable data directory. Captures are in `.qa/native-final.uqDbYn/final-light.png`, `final-dark.png`, `final-system.png` and `final-light-scroll.png`. The fixture separately checked that selecting System sends the native system-default value and that an explicit choice is applied after reload.
- The controlled comparison in `.qa/native-glass.4RWkqq` uses the real macOS Tauri window at 390×500. At the same Settings scroll offset, the `middle-on` and `middle-off` frames hold the tint, mask and layout constant and change only the backdrop filters. With filters off, the memory labels and storage buttons remain sharp behind the bars. With filters on, they soften while the Settings heading and tab labels stay crisp. The top and end frames show the extensions retract at their respective scroll limits. Both themes have matching captures and scroll measurements. A separate headless probe in `.qa/glass-engine-probe` found identical lower-bar pixels with and without the filters in Playwright WebKit; that result does not match the native renderer.
- The long SFTP editor passed at 390×500 in Chromium and headless WebKit in both themes. The fixture checked pinned controls and independently extending feathers at the start, middle, and end, a focused field still reachable above the glass, and unpinning at 640 px or with very little height. Native macOS captures in `.qa/native-flyout-glass.EKzxNL` hold the form at the same scroll offset with filters on and off. Both themes show form text softening behind the bars while the heading and action controls stay crisp. The native run opened and closed a blank editor without connecting or saving.
- The local Windows 11 VM is invalid and no linked Windows host was available, so Windows/WebView2 remains unverified. A wheel event posted to the background macOS process did not visibly scroll; only accessibility scrolling was verified there. Physical trackpad and touch, a real on-screen keyboard, and long-running load were not tested. The isolated debug app does not replace a signed release smoke test.
- A separate background Tauri run opened Force reinstall and dismissed it with Cancel through accessibility actions. The inactive window did not report a focused element, so focus restoration is confirmed by the browser fixtures, not that native run. The accessibility trees and action output are in `.qa/native-focus.gs2rIQ`.
- `pnpm check`, `pnpm test` (21 tests), `pnpm frontend:build` and `cargo test --manifest-path src-tauri/Cargo.toml` (170 passed, one ignored) passed. No release or deployment was run.

Point `AURAM_PLAYWRIGHT` at an installed Playwright package with Chromium available. Save captures with:

```sh
AURAM_WIDTHS=1100,390,639,640,800 node scripts/ui-smoke.mjs ui-after
AURAM_THEME=light AURAM_WIDTHS=1100,390,639,640,800 node scripts/ui-smoke.mjs ui-after-light
AURAM_UI_SCENARIO=play node scripts/ui-smoke.mjs ui-play-parity
AURAM_UI_SCENARIO=servers node scripts/ui-smoke.mjs ui-server-parity
AURAM_UI_SCENARIO=settings node scripts/ui-smoke.mjs ui-settings-parity
AURAM_UI_SCENARIO=edges node scripts/ui-smoke.mjs ui-edge-parity
AURAM_THEME=light AURAM_UI_SCENARIO=edges node scripts/ui-smoke.mjs ui-edge-parity-light
AURAM_BROWSER=webkit AURAM_UI_SCENARIO=edges node scripts/ui-smoke.mjs ui-webkit-edges
AURAM_RECORD_MOTION=1 node scripts/ui-smoke.mjs motion-captures
AURAM_TRACE_ONLY=1 node scripts/ui-smoke.mjs trace-after
```

For the baseline trace, unpack `git archive 0646d08` into a temporary directory, link the installed `node_modules` into it, and pass its absolute path as `AURAM_UI_ROOT`. Use `AURAM_TRACE_ONLY=1` and the same widths and theme for both revisions. Also set `AURAM_RECORD_MOTION=1` to record the matching wheel and thumb interactions before the trace. Keep generated captures in ignored `.qa` storage.

## Remaining native checks

Use a disposable OS account or VM for the native run so saved webview preferences are isolated too. On Windows, start a QA build from PowerShell with a fresh data path and a loopback updater endpoint:

```powershell
$env:AURAM_QA_DATA_DIR = Join-Path $PWD (".qa\native-" + [guid]::NewGuid() + "\data")
$env:AURAM_QA_UPDATE_URL = 'http://127.0.0.1:1/fixture'
pnpm dev --features qa
```

Leave the launcher signed out. Record the build commit, OS and renderer, and capture the unchanged window before and after each appearance switch. Report skipped checks separately from passes.

- In an isolated Windows/WebView2 run, check native chrome, Light and Dark. At 390×500, scroll Settings beyond the memory section and back to both limits. Check that both glass edges soften content without obscuring their controls. Save and reopen a manual memory setting in the disposable profile.
- On macOS and Windows, change the OS appearance while the app is running with System selected. Check that the app and native title bar update without a relaunch.
- On physical input, scroll with a trackpad and mouse wheel, drag the scrollbar thumb, and reach the last action with the keyboard. On a touch device with a real on-screen keyboard, focus the version search field in the narrow flyout. Check clearance, scrolling while the keyboard is up, and swipe dismissal without selecting a version. Check that a swipe does not dismiss the multi-field server editor.
