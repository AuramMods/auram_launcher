import assert from 'node:assert/strict';
import { mkdir, readFile, writeFile } from 'node:fs/promises';
import { createRequire } from 'node:module';
import { resolve } from 'node:path';
import { createServer } from 'vite';

const require = createRequire(import.meta.url);
const playwright = require(process.env.AURAM_PLAYWRIGHT || 'playwright');
const output = resolve('.qa', process.argv[2] || 'ui-current');
await mkdir(output, { recursive: true });
const traceOnly = process.env.AURAM_TRACE_ONLY === '1';
const recordMotion = process.env.AURAM_RECORD_MOTION === '1';
const scenario = process.env.AURAM_UI_SCENARIO || 'all';
assert(['all', 'play', 'servers', 'settings', 'edges', 'reports', 'benchmark'].includes(scenario), `Unknown UI scenario: ${scenario}`);
const root = resolve(process.env.AURAM_UI_ROOT || '.');
const server = await createServer({ root, cacheDir: resolve(output, 'vite-cache'), server: { port: 0, hmr: false, fs: { allow: [root, resolve('node_modules')] } } });
await server.listen();
try {
  const engineName = process.env.AURAM_BROWSER || 'chromium';
  const engine = playwright[engineName];
  const browser = await engine.launch(engineName === 'chromium' ? { ignoreDefaultArgs: ['--hide-scrollbars'] } : {});
  try {
    const pack = { name: 'v2.8.0', sha: 'fixture' };
    const version = { version: pack.name, commit: pack.sha, minecraft: '1.20.1', forge: '47.4.0' };
    const servers = Array.from({ length: 24 }, (_, index) => ({
      id: `fixture-${index}`, name: ['Meadow', 'Workshop', 'Remote archive'][index] ?? `Test world ${index}`,
      target: index === 2
        ? { kind: 'sftp', connection: { schema: 1, username: 'fixture', host: 'example.invalid', port: 22, directory: '/srv/auram', authentication: 'password', keyPath: '', fingerprint: '' } }
        : { kind: 'local', directory: `/fixtures/auram/servers/world-${index}` },
      memoryGib: 8, packVersion: null, knownVersion: index === 2 ? null : version, checkedAt: null,
      lastError: index === 2 ? 'Connection unavailable' : null,
    }));
    const status = {
      build: '42', pack, account: { name: 'FixturePlayer', uuid: 'fixture', xuid: 'fixture' }, accountError: null,
      settings: { microsoftClientId: 'fixture', browserLogin: false, offlineName: 'Player', useOffline: false, gamePerformance: true, memory: { automatic: true, manualHeapGib: null }, packVersion: null },
      memory: { systemMemoryMib: 32768, maximumMib: 9216, initialMib: 2048, profile: 'Low memory' },
      packUpdate: { state: 'ready', version: pack.name, message: null, detail: null },
      busy: false, progress: null, game: { running: false, pid: null, lastExit: null },
      servers, localServers: servers.slice(0, 2).map(({ id }) => ({ id, state: 'running', exit: null })),
      dataPath: '/fixtures/auram', clientPath: '/fixtures/auram/client',
    };
    const mockSource = await readFile(new URL(import.meta.resolve('@tauri-apps/api/mocks')), 'utf8');
    const mockScript = mockSource.slice(0, mockSource.lastIndexOf('export {'));
    const widths = scenario === 'all' ? process.env.AURAM_WIDTHS?.split(',').map(Number) ?? [1100, 390] : [];
    for (const width of widths) {
      const page = await browser.newPage({
        viewport: { width, height: width < 640 ? 500 : 760 },
        colorScheme: process.env.AURAM_THEME || 'dark',
        recordVideo: recordMotion ? { dir: output } : undefined,
      });
      page.setDefaultTimeout(6000);
      const errors = [];
      page.on('pageerror', error => errors.push(String(error)));
      await page.addInitScript({ content: `${mockScript}\n(${installFixture})(${JSON.stringify(status)});` });
      await page.goto(server.resolvedUrls.local[0], { waitUntil: 'domcontentloaded', timeout: 20000 });
      const button = name => page.getByRole('button', { name, exact: true });
      const capture = async name => {
        await page.screenshot({ path: resolve(output, `${width}-${name}.png`), animations: 'disabled' });
        assert.equal(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), true, `horizontal overflow: ${width}-${name}`);
      };
      const navigate = name => button(name).click();
      await button('Launch Auram').waitFor();
      await capture('play');
      if (traceOnly) {
        await navigate(/^(Server|Servers)$/);
        await page.getByRole('list', { name: 'Saved servers' }).waitFor();
        const list = await page.evaluateHandle(() => document.querySelector('.view-scroll') ?? document.scrollingElement);
        if (recordMotion) await recordScrollInteraction(page, list, engineName, width);
        const listTrace = await measureScroll(list);
        await button('Open console · Meadow').click();
        const log = page.getByRole('log', { name: 'Server output' });
        await log.locator('.server-console-line').nth(74).waitFor();
        const streamingLog = await measureScroll(log);
        await writeFile(resolve(output, `${width}-scroll-trace.json`), JSON.stringify({ list: listTrace, streamingLog }, null, 2));
        assert.deepEqual(errors, []);
        await page.close();
        continue;
      }
      await button(/Change version/).click();
      await page.getByRole('dialog', { name: 'Change client version' }).waitFor();
      await page.getByRole('button', { name: /Auram v2\.7\.0/ }).waitFor();
      await capture('version');
      await page.keyboard.press('Escape');
      await button('Change version').and(page.locator(':focus')).waitFor();
      await button(/Force reinstall/).click();
      await page.getByRole('dialog', { name: /Force reinstall/ }).waitFor();
      await capture('reinstall');
      await page.mouse.click(4, 4);
      await page.getByRole('dialog').waitFor({ state: 'hidden' });
      await button('Force reinstall').and(page.locator(':focus')).waitFor();
      assert(!await page.evaluate(() => window.auramFixture.calls.some(({ cmd, args }) => cmd === 'run_operation' && args.operation === 'forceReinstall')));
      if (width < 640) {
        await button(/Force reinstall/).click();
        await swipeDialog(page);
        await page.getByRole('dialog').waitFor({ state: 'hidden' });
        await button('Force reinstall').and(page.locator(':focus')).waitFor();
        assert(!await page.evaluate(() => window.auramFixture.calls.some(({ cmd, args }) => cmd === 'run_operation' && args.operation === 'forceReinstall')));
      }
      await navigate(/^(Server|Servers)$/);
      await page.getByRole('list', { name: 'Saved servers' }).waitFor();
      if (width === 390 || width === 1100) await inspectScrolling(page, capture, output, width, engineName);
      await capture('servers');
      await button('Open Remote archive').click();
      await page.getByRole('dialog').getByText('Trust key & connect').waitFor();
      await capture('server-editor');
      await page.mouse.click(4, 4);
      if (width < 640) await swipeDialog(page);
      assert(await page.getByRole('dialog').isVisible());
      await page.getByRole('dialog').getByRole('button', { name: 'Close', exact: true }).first().click();
      await button('Open Remote archive').and(page.locator(':focus')).waitFor();
      await button('Open console · Meadow').click();
      await page.getByLabel('Server output').getByText(/Auram fixture output/).first().waitFor();
      await page.getByLabel('Server command').fill('list');
      await button('Send').click();
      const log = page.getByRole('log', { name: 'Server output' });
      const consoleHeader = page.getByRole('heading', { name: 'Meadow' });
      const [{y: headerY}, {height: logHeight}] = await Promise.all([consoleHeader.boundingBox(), log.boundingBox()]);
      assert(headerY >= 0 && logHeight > 100, 'console header and scroll area must fit inside the workspace');
      assert(await log.evaluate(node => node.scrollHeight - node.clientHeight > 100));
      await capture('console');
      await log.evaluate(node => { node.scrollTop = 90; });
      const lineCount = await log.locator('.server-console-line').count();
      await log.locator('.server-console-line').nth(lineCount).waitFor();
      assert.equal(await log.evaluate(node => node.scrollTop), 90, 'stream must not pull scrollback to the tail');
      await log.press('End');
      await page.waitForFunction(() => {
        const node = document.querySelector('[role=log]');
        return node.scrollHeight - node.clientHeight - node.scrollTop < 3;
      });
      await page.getByRole('navigation', { name: 'Running servers' }).getByRole('button', { name: 'Workshop', exact: true }).click();
      await page.getByRole('heading', { name: 'Workshop' }).waitFor();
      await page.getByRole('navigation', { name: 'Running servers' }).getByRole('button', { name: 'Meadow', exact: true }).click();
      await page.getByRole('heading', { name: 'Meadow' }).waitFor();
      await navigate('Settings');
      await page.getByText('/fixtures/auram', { exact: true }).first().waitFor();
      await page.mouse.move(4, 4);
      await capture('settings');
      await page.getByLabel('Manage memory automatically').uncheck();
      await page.getByRole('slider', { name: 'Maximum game heap' }).press('ArrowRight');
      await button('Save memory settings').click();
      await button('Choose directory').click();
      const move = page.getByRole('dialog', { name: 'Move launcher data?' });
      await move.getByText('/fixtures/another-drive/AuramLauncher', { exact: true }).waitFor();
      await capture('storage-move');
      await page.keyboard.press('Escape');
      await move.waitFor({ state: 'hidden' });
      await button('Open data folder').click();
      await button('Open logs').click();
      await button('Check for launcher updates').click();
      await page.getByText(/Build 42/).waitFor();
      await button('Show options').click();
      await page.getByLabel('Microsoft application ID').fill('fixture-app');
      await page.getByRole('switch', { name: 'Use a configured browser callback' }).click();
      await button('Save authentication settings').click();
      const calls = await page.evaluate(() => window.auramFixture.calls);
      assert(calls.some(({ cmd, args }) => cmd === 'send_server_command' && args.command === 'list' && args.id === 'fixture-0'));
      assert(!calls.some(({ cmd }) => cmd === 'run_operation' || cmd === 'manage_local_server'));
      assert(!calls.some(({ cmd }) => cmd === 'change_data_location'));
      assert(calls.some(({ cmd, args }) => cmd === 'save_memory_preferences' && args.preferences.manualHeapGib === 10));
      assert(calls.some(({ cmd, args }) => cmd === 'save_settings' && args.settings.microsoftClientId === 'fixture-app' && args.settings.browserLogin));
      for (const folder of ['data', 'logs']) assert(calls.some(({ cmd, args }) => cmd === 'open_folder' && args.folder === folder));
      await writeFile(resolve(output, `${width}-calls.json`), JSON.stringify(calls, null, 2));
      if (width === 390 || width === 1100) {
        await verifyAppearance(page, process.env.AURAM_THEME || 'dark');
        await verifyActivity(page, capture);
      }
      assert.deepEqual(errors, []);
      await page.close();
    }
    if (!traceOnly) {
      const url = server.resolvedUrls.local[0];
      if (scenario === 'all' || scenario === 'reports') await verifyReports(browser, url, mockScript, status);
      if (scenario === 'all' || scenario === 'play') await verifyPlay(browser, url, mockScript, status, pack);
      if (scenario === 'all' || scenario === 'benchmark') await verifyBenchmark(browser, url, mockScript, status);
      if (scenario === 'all' || scenario === 'servers') await verifyServerLifecycle(browser, url, mockScript, status);
      if (scenario === 'all' || scenario === 'settings') await verifySettings(browser, url, mockScript, status);
      if (scenario === 'all' || scenario === 'edges') {
        await verifyStartupAppearance(browser, url);
        await verifyReducedMotion(browser, url, mockScript, status);
        await verifyEdges(browser, url, mockScript, status, engineName);
      }
    }
  } finally {
    await browser.close();
  }
} finally {
  await server.close();
}
console.log(`Launcher fixture captures: ${output}`);

async function verifyReports(browser, url, mockScript, status) {
  for (const width of [1100, 390]) {
    const page = await browser.newPage({ viewport: { width, height: width === 390 ? 500 : 760 }, colorScheme: width === 390 ? 'light' : 'dark' });
    const errors = [];
    page.on('pageerror', e => errors.push(String(e)));
    page.setDefaultTimeout(10000);
    await page.addInitScript({ content: mockScript + '\n(' + installFixture + ')(' + JSON.stringify(status) + ');' });
    await page.goto(url);
    const button = name => page.getByRole('button', { name, exact: true });
    await button('Report an issue').click();
    await page.getByRole('textbox', { name: 'Title', exact: true }).fill('The sky flickers');
    const editor = page.getByRole('textbox', { name: 'Description' });
    await button('Feature request').click();
    await editor.click();
    await button('Bold').click();
    await page.keyboard.type('After sunset');
    await button('Bold').click();
    await button('2026-12-01.png').click();
    await button('2026-12-02.png').click();
    await button('2026-12-01.png').click();
    const png = await readFile('src-tauri/icons/32x32.png');
    await page.locator('input[type=file]').setInputFiles({ name: 'custom.png', mimeType: 'image/png', buffer: png });
    await editor.evaluate((el, png) => {
      const bytes = Uint8Array.from(atob(png), c => c.charCodeAt(0));
      for (const type of ['drop', 'paste']) {
        const data = new DataTransfer();
        data.items.add(new File([bytes], type + '.png', { type: 'image/png' }));
        const event = new Event(type, { bubbles: true, cancelable: true });
        Object.defineProperty(event, type === 'drop' ? 'dataTransfer' : 'clipboardData', { value: data });
        el.dispatchEvent(event);
      }
    }, png.toString('base64'));
    await page.getByText('(4 selected)').waitFor();
    const dialog = page.getByRole('dialog');
    const box = await dialog.boundingBox();
    assert(box.x >= 8 && box.x <= 16 && box.y >= 8 && box.y <= 16);
    assert(Math.abs(width - box.width - 2 * box.x) <= 1);
    assert.equal(await dialog.evaluate(el => el.scrollWidth <= el.clientWidth), true);
    await page.screenshot({ path: resolve(output, width + '-report.png'), animations: 'disabled' });
    await button('Close').click();
    await dialog.waitFor({ state: 'hidden' });
    await page.evaluate(() => sessionStorage.setItem('pendingBugReport', 'true'));
    await page.reload();
    const title = page.getByRole('textbox', { name: 'Title', exact: true });
    const waitForBug = async () => {
      await page.waitForSelector('#report-title:focus');
      assert.equal(await button('Bug report').getAttribute('aria-pressed'), 'true');
      assert.equal(await dialog.count(), 1);
    };
    await waitForBug();
    assert.equal(await title.inputValue(), '');
    assert.equal(await editor.textContent(), '');
    assert.equal(await page.evaluate(() => window.auramFixture.calls.some(call => call.cmd === 'update_launcher')), false);
    await page.keyboard.type('Game bug');
    await editor.fill('Bug details');
    await page.evaluate(() => window.auramFixture.requestBug());
    await waitForBug();
    assert.equal(await title.inputValue(), 'Game bug');
    await button('Close').click();
    await dialog.waitFor({ state: 'hidden' });
    await page.waitForFunction(() => window.auramFixture.calls.some(call => call.cmd === 'prepare_pack_update'));
    await button('Report an issue').click();
    await page.getByText('(4 selected)').waitFor();
    assert.equal(await button('Feature request').getAttribute('aria-pressed'), 'true');
    assert.equal(await editor.locator('strong').textContent(), 'After sunset');
    await button('Submit Issue').click();
    await page.getByRole('alert').filter({ hasText: 'Connection lost' }).waitFor();
    await button('Submit Issue').click();
    await button('View on GitHub').click();
    const calls = await page.evaluate(() => window.auramFixture.calls);
    const uploads = calls.filter(c => c.cmd === 'upload_report_images');
    assert.equal(uploads.length, 1);
    assert.deepEqual(uploads[0].args.attachments[0], { kind: 'game', name: '2026-12-02.png' });
    assert(uploads[0].args.attachments.slice(1).every(a => a.kind === 'custom' && a.data === png.toString('base64')));
    const issues = calls.filter(c => c.cmd === 'create_pack_issue');
    assert.equal(issues.length, 1);
    assert.equal(issues[0].args.kind, 'feature');
    assert.equal(issues[0].args.title, 'The sky flickers');
    assert(issues[0].args.description.startsWith('**After sunset**'));
    assert(issues[0].args.description.includes('![Screenshot 4](https://example.invalid/3.png)'));
    assert(calls.some(c => c.cmd === 'open_pack_issue' && c.args.number === 42));
    await page.evaluate(() => window.auramFixture.requestBug());
    await waitForBug();
    assert.equal(await title.inputValue(), 'Game bug');
    assert.equal(await editor.textContent(), 'Bug details');
    await page.getByRole('textbox', { name: 'Title', exact: true }).fill('Text only');
    await editor.fill('No screenshot needed');
    await button('Submit Issue').click();
    await button('View on GitHub').waitFor();
    assert.equal(await page.evaluate(() => window.auramFixture.calls.filter(c => c.cmd === 'upload_report_images').length), 1);
    await button('Close').click();
    await dialog.waitFor({ state: 'hidden' });
    await page.reload();
    await page.waitForFunction(() => window.auramFixture.calls.some(call => call.cmd === 'prepare_pack_update'));
    await page.evaluate(() => window.auramFixture.requestBug());
    await waitForBug();
    assert.equal(await title.inputValue(), '');
    assert.equal(await page.evaluate(() => window.auramFixture.calls.some(call => call.cmd === 'create_pack_issue')), false);
    assert.deepEqual(errors, []);
    await page.close();
  }
}

async function verifyBenchmark(browser, url, mockScript, status) {
  for (const [width, height, colorScheme] of [[390, 500, 'dark'], [1100, 760, 'light']]) {
    const page = await browser.newPage({ viewport: { width, height }, colorScheme });
    const errors = [];
    page.on('pageerror', error => errors.push(String(error)));
    page.setDefaultTimeout(8000);
    const initial = width < 640 ? { ...status, account: null } : status;
    await page.addInitScript({ content: `${mockScript}\n(${installFixture})(${JSON.stringify(initial)});` });
    await page.goto(url, { waitUntil: 'domcontentloaded', timeout: 20000 });
    const button = name => page.getByRole('button', { name, exact: true });
    const dialog = page.getByRole('dialog');
    const capture = async state => {
      await page.screenshot({ path: resolve(output, `${width}-benchmark-${state}.png`), animations: 'disabled' });
      assert(await dialog.evaluate(node => node.scrollWidth <= node.clientWidth && node.clientHeight <= innerHeight));
    };
    await button('Launch Auram').waitFor();
    await button('Benchmark').press('Enter');
    await button('Start benchmark').waitFor();
    await capture('start');
    await button('Start benchmark').click();
    await dialog.getByRole('progressbar').waitFor();
    await page.keyboard.press('Escape');
    await button('Cancel benchmark').click();
    await dialog.getByText('Benchmark cancelled').waitFor();
    await button('Retry').click();
    await dialog.getByText('The local server stopped unexpectedly').waitFor();
    await capture('failure');
    await button('Retry').click();
    await button('Run again').waitFor();
    assert.equal(await dialog.getByText(/Previous:/).count(), 3);
    await capture('results');
    await button('Export QA').click();
    await dialog.getByText(/Saved Auram-QA-test.zip/).waitFor();
    await button('Open folder').click();
    await page.keyboard.press('Escape');
    await dialog.waitFor({ state: 'hidden' });
    await page.waitForFunction(() => document.activeElement?.textContent?.trim() === 'Benchmark');
    assert(await button('Launch Auram').isEnabled());
    const calls = await page.evaluate(() => window.auramFixture.calls);
    assert.deepEqual(calls.filter(call => call.cmd === 'benchmark_files').map(call => call.args.export), [true, false]);
    assert.equal(calls.filter(call => call.cmd === 'run_benchmark' && call.args.agree).length, 3);
    assert.deepEqual(errors, []);
    await page.close();
  }
}

async function verifyPlay(browser, url, mockScript, status, latestPack) {
  const page = await browser.newPage({ viewport: { width: 390, height: 500 }, colorScheme: process.env.AURAM_THEME || 'dark' });
  const failedPreparation = { state: 'failed', version: null, message: 'Fixture pack preparation failed.', detail: null };
  const initial = { ...status, pack: null, account: null, servers: [], localServers: [], packUpdate: failedPreparation };
  const errors = [];
  page.on('pageerror', error => errors.push(String(error)));
  page.setDefaultTimeout(7000);
  await page.addInitScript({ content: `${mockScript}\n(${installFixture})(${JSON.stringify(initial)}, ${JSON.stringify({ latestPack, holdPreparation: true })});` });
  await page.addInitScript(() => {
    const original = HTMLCanvasElement.prototype.getContext;
    HTMLCanvasElement.prototype.getContext = function (kind, ...options) {
      if (kind.startsWith('webgl')) {
        window.auramWebGLAttempts = (window.auramWebGLAttempts ?? 0) + 1;
        return null;
      }
      return original.call(this, kind, ...options);
    };
  });
  await page.goto(url, { waitUntil: 'domcontentloaded', timeout: 20000 });
  const button = name => page.getByRole('button', { name, exact: true });
  const dialog = page.getByRole('dialog');
  const waitForFocus = label => page.waitForFunction(name => document.activeElement?.textContent?.trim() === name, label);
  const operation = name => page.evaluate(value => window.auramFixture.calls.filter(({ cmd, args }) => cmd === 'run_operation' && args.operation === value).length, name);
  const capture = name => page.screenshot({ path: resolve(output, `390-${name}.png`), animations: 'disabled' });
  await page.waitForFunction(() => window.auramFixture.releasePreparation);
  assert(await button('Preparing Auram…').isDisabled());
  await button('Choose directory').click();
  await dialog.getByText('/fixtures/another-drive/AuramLauncher', { exact: true }).waitFor();
  assert(await button('Use folder & restart').isDisabled());
  await page.keyboard.press('Escape');
  await dialog.waitFor({ state: 'hidden' });
  await waitForFocus('Choose directory');
  await page.evaluate(() => window.auramFixture.releasePreparation());
  const retry = button('Retry startup');
  const failureNotice = button(`Dismiss: ${failedPreparation.message}`);
  await failureNotice.waitFor();
  await failureNotice.waitFor({ state: 'detached' });
  assert(await retry.isEnabled());
  await retry.click();
  const install = button('Install Auram');
  await install.waitFor();
  await page.waitForFunction(() => window.auramWebGLAttempts > 0);
  const sky = page.locator('.pack-atmosphere');
  const backdrop = await sky.evaluate(node => {
    const style = getComputedStyle(node);
    return { background: style.backgroundImage, mask: style.maskImage };
  });
  assert.match(backdrop.background, /radial-gradient/);
  assert.match(backdrop.mask, /linear-gradient.*(?:transparent|rgba\(0, 0, 0, 0\)) 0px/);
  await sky.locator('canvas').waitFor({ state: 'detached' });
  assert(await page.getByRole('heading', { name: 'Auram', exact: true }).isVisible());
  const offline = name => button(`Account menu for ${name} (offline)`);
  const menu = name => page.getByRole('menuitem', { name, exact: true });
  await offline('Player').locator('.offline-warning').waitFor();
  await capture('fresh');
  await install.click();
  const launch = button('Launch Auram');
  await launch.click();
  await button('Live log').waitFor();
  assert.equal(await operation('signIn'), 0);
  await page.evaluate(() => Object.assign(window.auramFixture.status.game, { running: false, pid: null, lastExit: 'Offline test finished.' }));
  await launch.waitFor();
  await offline('Player').click();
  await menu('Edit offline username').click();
  const username = dialog.getByRole('textbox', { name: 'Username' });
  await username.waitFor();
  await page.waitForFunction(() => document.activeElement?.id === 'offline-name');
  assert.equal(await username.inputValue(), 'Player');
  await username.fill('bad name');
  assert(await button('Save username').isDisabled());
  await username.fill('Test_123');
  await capture('offline-name');
  await username.press('Enter');
  await dialog.waitFor({ state: 'hidden' });
  await offline('Test_123').click();
  await menu('Sign in to Microsoft').click();
  await dialog.getByText('ABCD-EFGH', { exact: true }).waitFor();
  await capture('device-code');
  await button('Copy Code').click();
  await button('Copy Code again').waitFor();
  await button('Cancel').click();
  await dialog.waitFor({ state: 'hidden' });
  await offline('Test_123').click();
  await menu('Sign in to Microsoft').click();
  await dialog.getByText('ABCD-EFGH', { exact: true }).waitFor();
  await page.evaluate(() => window.auramFixture.finishSignIn());
  await button('Account menu for FixturePlayer').waitFor();
  assert.equal(await page.locator('.offline-warning').count(), 0);
  await launch.waitFor();
  const liveLog = button('Live log');
  assert.equal(await liveLog.count(), 0);
  await page.locator('.notification').first().waitFor({ state: 'detached' });
  await launch.click();
  const gameLog = page.getByRole('log', { name: 'Game output' });
  await gameLog.getByText('Waiting for latest.log…').waitFor();
  assert.equal(await liveLog.getAttribute('aria-current'), 'page');
  const append = async text => {
    await page.evaluate(line => { window.auramFixture.log += line + '\n'; }, text);
    await gameLog.getByText(text.split('\n').at(-1)).waitFor();
  };
  const atBottom = () => gameLog.evaluate(node => Math.abs(node.scrollHeight - node.scrollTop - node.clientHeight) <= 1);
  await append(Array.from({ length: 100 }, (_, index) => `[Render thread/INFO] [Auram]: Loading texture ${index} ${'texture/'.repeat(24)}`).join('\n'));
  assert(await atBottom());
  assert(await gameLog.evaluate(node => node.scrollWidth > node.clientWidth && getComputedStyle(node).whiteSpace === 'pre' && parseFloat(getComputedStyle(node).fontSize) <= 12));
  await capture('live-log');
  const hold = await gameLog.evaluate(node => { node.scrollTop -= 160; node.scrollLeft = 30; return node.scrollTop; });
  await append('Arrived while reading');
  assert.deepEqual(await gameLog.evaluate(node => [node.scrollTop, node.scrollLeft]), [hold, 30]);
  await button('Play').click();
  await button('Game running').waitFor();
  await liveLog.click();
  await append('Arrived after switching tabs');
  assert.deepEqual(await gameLog.evaluate(node => [node.scrollTop, node.scrollLeft]), [hold, 30]);
  await button('Bottom').click();
  await append('Following after button');
  assert(await atBottom());
  await gameLog.focus();
  await page.keyboard.press('Home');
  await page.waitForFunction(() => document.querySelector('[aria-label="Game output"]').scrollTop === 0);
  await append('Still at the top');
  assert.equal(await gameLog.evaluate(node => node.scrollTop), 0);
  await gameLog.evaluate(node => { node.scrollTop = node.scrollHeight; });
  await append('Following after scroll');
  assert(await atBottom());
  await page.setViewportSize({ width: 1100, height: 760 });
  await append('Following after resize');
  assert(await atBottom());
  await page.screenshot({ path: resolve(output, '1100-live-log.png'), animations: 'disabled' });
  await button('Play').click();
  await button('Game running').waitFor();
  assert(await button('Game running').isDisabled());
  assert(await button('Force reinstall').isDisabled());
  await liveLog.click();
  await page.setViewportSize({ width: 390, height: 500 });
  await page.evaluate(() => Object.assign(window.auramFixture.status.game, { running: false, pid: null, lastExit: 'Minecraft exited with code 0.' }));
  await page.getByText('Minecraft exited with code 0.', { exact: true }).waitFor();
  assert.equal(await liveLog.count(), 0);
  assert.equal(await gameLog.count(), 0);
  await button('Check pack updates').click();
  await launch.waitFor();
  const versionButton = button('Change version');
  await versionButton.focus();
  await page.keyboard.press('Enter');
  await dialog.waitFor();
  for (const key of ['Tab', 'Tab', 'Tab', 'Shift+Tab', 'Shift+Tab', 'Shift+Tab']) {
    await page.keyboard.press(key);
    assert(await dialog.evaluate(node => node.contains(document.activeElement)));
  }
  await page.keyboard.press('Escape');
  await dialog.waitFor({ state: 'hidden' });
  await waitForFocus('Change version');
  await versionButton.click();
  await page.getByRole('textbox', { name: 'Find a pack version' }).fill('2.7');
  await button('Auram v2.7.0').press('Enter');
  await page.getByText('Pinned to v2.7.0', { exact: true }).waitFor();
  assert.equal(await button('Check pack updates').count(), 0);
  await versionButton.click();
  await button('Follow latest').click();
  await page.getByText('Following latest', { exact: true }).waitFor();
  await button('Open game folder').click();
  await button('Force reinstall').click();
  await dialog.getByText(status.clientPath, { exact: true }).waitFor();
  assert.match(await dialog.innerText(), /including worlds/);
  assert.equal(await operation('forceReinstall'), 0);
  await button('Delete pack & reinstall').press('Enter');
  await dialog.waitFor({ state: 'hidden' });
  await page.setViewportSize({ width: 1100, height: 760 });
  await button('Account menu for FixturePlayer').click();
  await menu('Switch to offline mode').click();
  assert.equal(await username.inputValue(), 'Test_123');
  await username.fill('DiscardMe');
  await page.keyboard.press('Escape');
  await dialog.waitFor({ state: 'hidden' });
  await button('Account menu for FixturePlayer').click();
  await menu('Switch to offline mode').click();
  assert.equal(await username.inputValue(), 'Test_123');
  await username.fill('OtherTester');
  await button('Use offline account').click();
  await offline('OtherTester').click();
  await menu('Switch to FixturePlayer').waitFor();
  await page.screenshot({ path: resolve(output, '1100-offline-menu.png'), animations: 'disabled' });
  await menu('Switch to FixturePlayer').click();
  await button('Account menu for FixturePlayer').click();
  await page.getByRole('menuitem', { name: 'Change account' }).click();
  await dialog.getByText('ABCD-EFGH', { exact: true }).waitFor();
  await page.evaluate(() => window.auramFixture.finishSignIn('AnotherFixture'));
  await button('Account menu for AnotherFixture').click();
  await page.getByRole('menuitem', { name: 'Sign out' }).click();
  await offline('OtherTester').waitFor();
  const calls = await page.evaluate(() => window.auramFixture.calls);
  assert.deepEqual(calls.filter(({ cmd }) => cmd === 'select_account').map(({ args }) => args.choice),
    [{ kind: 'offline', name: 'Test_123' }, { kind: 'offline', name: 'OtherTester' }, { kind: 'microsoft' }]);
  assert.deepEqual(calls.filter(({ cmd }) => cmd === 'run_operation').map(({ args }) => args.operation),
    ['install', 'launch', 'signIn', 'signIn', 'launch', 'install', 'forceReinstall', 'signIn', 'signOut']);
  assert.deepEqual(calls.filter(({ cmd }) => cmd === 'switch_client_version').map(({ args }) => args.version), ['v2.7.0', null]);
  assert.deepEqual(calls.filter(({ cmd }) => ['retry_initialize', 'prepare_pack_update'].includes(cmd)), [
    { cmd: 'prepare_pack_update', args: { retry: false } }, { cmd: 'retry_initialize', args: {} }, { cmd: 'prepare_pack_update', args: { retry: true } },
  ]);
  assert.equal(calls.filter(({ cmd }) => cmd === 'cancel_operation').length, 1);
  assert(calls.some(({ cmd }) => cmd === 'copy_code_and_open'));
  assert(calls.some(({ cmd, args }) => cmd === 'open_folder' && args.folder === 'client'));
  assert(!calls.some(({ cmd }) => cmd === 'change_data_location'));
  assert.deepEqual(errors, []);
  await writeFile(resolve(output, 'play-calls.json'), JSON.stringify(calls, null, 2));
  await page.close();
}

async function verifyServerLifecycle(browser, url, mockScript, status) {
  const page = await browser.newPage({ viewport: { width: 390, height: 500 }, colorScheme: process.env.AURAM_THEME || 'dark' });
  page.setDefaultTimeout(7000);
  const errors = [];
  page.on('pageerror', error => errors.push(String(error)));
  const initial = { ...status, localServers: status.localServers.slice(0, 1) };
  await page.addInitScript({ content: `${mockScript}\n(${installFixture})(${JSON.stringify(initial)}, { requireServerEula: true });` });
  await page.goto(url, { waitUntil: 'domcontentloaded', timeout: 20000 });
  const button = name => page.getByRole('button', { name, exact: true });
  const calls = () => page.evaluate(() => window.auramFixture.calls);
  const lifecycle = async () => (await calls()).filter(({ cmd }) => cmd === 'manage_local_server')
    .map(({ args: { id, action, acceptEulaFor } }) => [id, action, acceptEulaFor ?? null]);
  const eula = page.getByRole('dialog', { name: 'Accept the Minecraft EULA?' });
  const workshop = 'fixture-1';
  const directory = initial.servers[1].target.directory;
  await button('Launch Auram').waitFor();
  await button('Servers').click();
  await button('Start server · Workshop').click();
  await eula.getByText(/for Workshop and continue startup/).waitFor();
  await page.screenshot({ path: resolve(output, '390-server-eula.png'), animations: 'disabled' });
  await eula.getByRole('link', { name: 'Minecraft EULA', exact: true }).click();
  await eula.getByRole('button', { name: 'Cancel', exact: true }).click();
  await eula.waitFor({ state: 'hidden' });
  await button('Start server · Workshop').waitFor();
  assert.deepEqual(await lifecycle(), [[workshop, 'start', null]]);
  await button('Start server · Workshop').click();
  await eula.getByRole('button', { name: 'Agree', exact: true }).click();
  const console = page.getByRole('region', { name: 'Dedicated server console' });
  await console.getByText('Running · Auram v2.8.0', { exact: true }).waitFor();
  await button('Open folder').click();
  await button('Restart').click();
  await button('Stop').click();
  await console.getByText(/Stopped · Auram v2\.8\.0 · Fixture server stopped/).waitFor();
  assert(await page.getByLabel('Server command').isDisabled());
  await button('Start').click();
  await console.getByText('Running · Auram v2.8.0', { exact: true }).waitFor();
  await button('Stop and close Workshop').click();
  await page.getByRole('heading', { name: 'Servers', exact: true }).waitFor();
  await button('Start server · Workshop').waitFor();
  assert(await button('Open console · Meadow').isVisible());
  assert.deepEqual(await lifecycle(), [
    [workshop, 'start', null], [workshop, 'start', null], [workshop, 'start', directory],
    [workshop, 'restart', null], [workshop, 'stop', null], [workshop, 'start', null], [workshop, 'close', null],
  ]);
  const recorded = await calls();
  assert.equal(recorded.filter(({ cmd }) => cmd === 'open_minecraft_eula').length, 1);
  assert(recorded.some(({ cmd, args }) => cmd === 'open_server_instance' && args.id === workshop));
  await verifyServerEditor(page);
  assert.deepEqual(errors, []);
  await writeFile(resolve(output, 'server-calls.json'), JSON.stringify(await calls(), null, 2));
  await page.close();
}

async function verifyServerEditor(page) {
  const dialog = page.getByRole('dialog');
  const button = name => dialog.getByRole('button', { name, exact: true });
  const add = () => page.getByRole('button', { name: 'Add server', exact: true }).click();
  const row = name => page.getByRole('button', { name: `Open ${name}`, exact: true });
  const close = async () => {
    await button('Close').last().click();
    await dialog.waitFor({ state: 'hidden' });
  };
  await add();
  await button('Choose').click();
  await dialog.getByLabel('Name', { exact: true }).fill('Fixture local');
  await dialog.getByRole('slider', { name: 'Maximum JVM heap' }).press('ArrowRight');
  await button('Add server').click();
  await dialog.getByRole('heading', { name: 'Fixture local' }).waitFor();
  await button('Full Deploy').click();
  await dialog.waitFor({ state: 'hidden' });
  await row('Fixture local').click();
  await button('Change version').click();
  await dialog.getByRole('button', { name: /^Auram v2\.7\.0/ }).click();
  await dialog.getByText('Target: Auram v2.7.0 · Pinned', { exact: true }).waitFor();
  await button('Switch to v2.7.0').click();
  await dialog.waitFor({ state: 'hidden' });
  await row('Fixture local').click();
  await button('Change version').click();
  await button('Follow client version').click();
  await button('Deploy Update v2.8.0').click();
  await dialog.waitFor({ state: 'hidden' });
  await row('Fixture local').click();
  await dialog.getByText('Server settings', { exact: true }).click();
  await dialog.getByLabel('Name', { exact: true }).fill('Renamed fixture local');
  await button('Save changes').click();
  await dialog.getByRole('heading', { name: 'Renamed fixture local' }).waitFor();
  await button('Remove from list').click();
  await dialog.waitFor({ state: 'hidden' });
  await row('Renamed fixture local').waitFor({ state: 'detached' });

  await add();
  await button('SFTP').click();
  await dialog.evaluate(panel => panel.scrollTop = 0);
  await page.waitForFunction(() => {
    const panel = document.querySelector('[data-pin-edges]');
    return panel?.hasAttribute('data-scroll-ahead') && !panel.hasAttribute('data-scrolled');
  });
  const sampleEdges = () => dialog.evaluate(panel => {
    const header = panel.querySelector('.dialog-pinned-header');
    const footer = panel.querySelector('.dialog-pinned-footer');
    const box = panel.getBoundingClientRect();
    return {
      headerPinned: Math.abs(header.getBoundingClientRect().top - box.top) < 2,
      footerPinned: Math.abs(footer.getBoundingClientRect().bottom - box.bottom) < 2,
      headerFeather: getComputedStyle(header.querySelector('.edge-glass')).bottom === '-18px',
      footerFeather: getComputedStyle(footer.querySelector('.edge-glass')).top === '-18px',
    };
  });
  assert.deepEqual(await sampleEdges(), { headerPinned: true, footerPinned: true, headerFeather: false, footerFeather: true });
  await dialog.evaluate(panel => panel.scrollTop = (panel.scrollHeight - panel.clientHeight) / 2);
  await page.waitForFunction(() => document.querySelector('[data-pin-edges][data-scrolled][data-scroll-ahead]'));
  assert.deepEqual(await sampleEdges(), { headerPinned: true, footerPinned: true, headerFeather: true, footerFeather: true });
  await page.screenshot({ path: resolve(output, '390-server-flyout-middle.png'), animations: 'disabled' });
  await dialog.evaluate(panel => panel.scrollTop = panel.scrollHeight);
  await page.waitForFunction(() => document.querySelector('[data-pin-edges][data-scrolled]:not([data-scroll-ahead])'));
  assert.deepEqual(await sampleEdges(), { headerPinned: true, footerPinned: true, headerFeather: true, footerFeather: false });
  await dialog.getByLabel('Name', { exact: true }).focus();
  assert(await dialog.getByLabel('Name', { exact: true }).evaluate(field => {
    const value = field.getBoundingClientRect();
    return document.elementFromPoint(value.x + value.width / 2, value.y + value.height / 2) === field;
  }));
  await page.setViewportSize({ width: 640, height: 500 });
  await page.waitForFunction(() => document.querySelector('[data-pinned-layout]:not([data-pin-edges])'));
  await page.setViewportSize({ width: 390, height: 188 });
  await page.waitForFunction(() => document.querySelector('[data-pinned-layout]:not([data-pin-edges])'));
  await page.setViewportSize({ width: 390, height: 500 });
  await page.waitForFunction(() => document.querySelector('[data-pin-edges]'));
  await dialog.getByLabel('Name', { exact: true }).fill('Fixture remote');
  await dialog.getByLabel('Host', { exact: true }).fill('fixture.invalid');
  await dialog.getByLabel('Port', { exact: true }).fill('2222');
  await dialog.getByLabel('Username', { exact: true }).fill('fixture-user');
  await dialog.getByLabel('Server root directory', { exact: true }).fill('/pack-server');
  await dialog.getByLabel('Password', { exact: true }).fill('fixture-password');
  await button('Add server').click();
  await dialog.getByText(/Fixture server unavailable/).waitFor();
  await button('Retry connection').click();
  await dialog.getByText('SHA256:fixture', { exact: true }).waitFor();
  assert(await button('Full Deploy').isDisabled());
  await close();
  const calls = () => page.evaluate(() => window.auramFixture.calls);
  assert(!(await calls()).some(({ cmd, args }) => cmd === 'inspect_server_instance' && args.trustFingerprint));
  await row('Fixture remote').click();
  await button('Trust key & connect').click();
  await button('Check version').click();
  await dialog.getByText('Server settings', { exact: true }).click();
  await dialog.getByLabel('Authentication', { exact: true }).selectOption('key');
  await dialog.getByLabel('Private key path', { exact: true }).fill('/fixtures/ssh/test-key');
  await dialog.getByLabel('Key passphrase', { exact: true }).fill('fixture-passphrase');
  await button('Save changes').click();
  await button('Full Deploy').click();
  await dialog.waitFor({ state: 'hidden' });
  await row('Fixture remote').click();
  await button('Remove from list').click();
  await dialog.waitFor({ state: 'hidden' });
  const recorded = await calls();
  const argsFor = name => recorded.filter(({ cmd }) => cmd === name).map(({ args }) => args);
  const [local, renamed, remote, key] = argsFor('save_server_instance');
  assert.deepEqual(local.input.target, { kind: 'local', directory: '/fixtures/auram/servers/new' });
  assert.equal(local.input.memoryGib, 13);
  assert.equal(renamed.input.name, 'Renamed fixture local');
  assert.deepEqual(remote.input.target.connection, {
    schema: 1, host: 'fixture.invalid', port: 2222, username: 'fixture-user', directory: '/pack-server',
    authentication: 'password', keyPath: '', fingerprint: '',
  });
  assert.deepEqual(remote.secret, { password: 'fixture-password', passphrase: '' });
  assert.equal(key.input.target.connection.authentication, 'key');
  assert.equal(key.input.target.connection.keyPath, '/fixtures/ssh/test-key');
  assert.deepEqual(key.secret, { password: '', passphrase: 'fixture-passphrase' });
  assert.deepEqual(argsFor('select_server_pack_version').map(({ id, version }) => [id, version]), [
    [renamed.input.id, 'v2.7.0'], [renamed.input.id, null],
  ]);
  const trust = argsFor('inspect_server_instance').filter(({ trustFingerprint }) => trustFingerprint);
  assert.deepEqual(trust.map(({ id, trustFingerprint }) => [id, trustFingerprint]), [[key.input.id, 'SHA256:fixture']]);
  assert.deepEqual(argsFor('deploy_server_instance').map(({ id, recoverOnly }) => [id, recoverOnly]), [
    [renamed.input.id, false], [renamed.input.id, false], [renamed.input.id, false], [key.input.id, false],
  ]);
  assert.deepEqual(argsFor('remove_server_instance').map(({ id }) => id), [renamed.input.id, key.input.id]);
}

async function verifySettings(browser, url, mockScript, status) {
  const page = await browser.newPage({ viewport: { width: 390, height: 500 }, colorScheme: process.env.AURAM_THEME || 'dark' });
  page.setDefaultTimeout(7000);
  const errors = [];
  page.on('pageerror', error => errors.push(String(error)));
  await page.addInitScript({ content: `${mockScript}\n(${installFixture})(${JSON.stringify(status)});` });
  await page.goto(url, { waitUntil: 'domcontentloaded', timeout: 20000 });
  const button = name => page.getByRole('button', { name, exact: true });
  const dialog = page.getByRole('dialog');
  const storage = page.getByRole('region', { name: 'Storage' });
  const capture = name => page.screenshot({ path: resolve(output, `390-${name}.png`), animations: 'disabled' });
  const switchTo = async name => {
    const nav = page.getByRole('navigation', { name: 'Main navigation' });
    await nav.getByRole('button', { name, exact: true }).click();
  };
  await button('Launch Auram').waitFor();
  const pauseMemoryEntrance = await page.addStyleTag({ content: '[aria-labelledby="memory-title"] { animation-play-state: paused !important; }' });
  await switchTo('Settings');
  await storage.getByText('/Applications/Auram.app', { exact: true }).waitFor();
  const memory = page.getByLabel('Manage memory automatically');
  const memorySection = page.getByRole('region', { name: 'Game memory' });
  assert.notEqual(await memorySection.evaluate(node => getComputedStyle(node).transform), 'none');
  await memory.uncheck();
  await pauseMemoryEntrance.evaluate(node => node.remove());
  await button('Save memory settings').click();
  await memory.check();
  await button('Save memory settings').click();

  const performanceMode = page.getByRole('switch', { name: 'Game performance mode' });
  assert(await performanceMode.isChecked());
  await performanceMode.click();
  await page.locator('#game-performance[aria-checked="false"]').waitFor();
  await capture('performance-mode');
  await switchTo('Play');
  await switchTo('Settings');
  assert(!(await performanceMode.isChecked()));
  await performanceMode.click();
  await page.locator('#game-performance[aria-checked="true"]').waitFor();

  await button('Choose directory').click();
  await dialog.getByText(status.dataPath, { exact: true }).waitFor();
  const chosen = '/fixtures/another-drive/AuramLauncher';
  await dialog.getByText(chosen, { exact: true }).waitFor();
  await button('Move & restart').click();
  await storage.getByText(chosen, { exact: true }).waitFor();
  await button('Reset to default').click();
  await dialog.getByText(status.dataPath, { exact: true }).waitFor();
  await button('Move & restart').click();
  await storage.getByText(status.dataPath, { exact: true }).waitFor();
  assert(await button('Reset to default').isDisabled());

  await page.evaluate(chosenPath => {
    const location = window.auramFixture.location;
    location.currentPath = chosenPath;
    location.isDefault = false;
    location.unavailable = 'Fixture drive unavailable.';
  }, chosen);
  await switchTo('Play');
  await switchTo('Settings');
  await storage.getByText('Fixture drive unavailable.').waitFor();
  assert(await button('Choose directory').isDisabled());
  await button('Reset to default').click();
  await dialog.getByText(/files will be left in place/).waitFor();
  await button('Reset & restart').click();
  await storage.getByText(status.dataPath, { exact: true }).waitFor();

  await page.evaluate(chosenPath => { window.auramFixture.location.pendingPath = chosenPath; }, chosen);
  await switchTo('Play');
  await switchTo('Settings');
  await button('Cancel unfinished move').click();
  await button('Cancel unfinished move').waitFor({ state: 'detached' });
  await page.evaluate(chosenPath => { window.auramFixture.location.pendingPath = chosenPath; }, chosen);
  await switchTo('Play');
  await switchTo('Settings');
  await button('Retry move').click();
  await dialog.getByText(chosen, { exact: true }).waitFor();
  await button('Move & restart').click();
  await storage.getByText(chosen, { exact: true }).waitFor();
  await page.evaluate(chosenPath => Object.assign(window.auramFixture.location, { pendingPath: chosenPath, cleanupPending: true }), chosen);
  await switchTo('Play');
  await switchTo('Settings');
  await storage.getByRole('button', { name: 'Finish move', exact: true }).click();
  await dialog.getByRole('button', { name: 'Finish move', exact: true }).click();
  await button('Finish move').waitFor({ state: 'detached' });

  await page.evaluate(() => { window.auramFixture.updaterError = 'Fixture updater offline.'; });
  await button('Check for launcher updates').click();
  const offline = button(/Dismiss: .*Fixture updater offline/);
  await offline.waitFor();
  await button('Check for launcher updates').click();
  const updated = button('Dismiss: Launcher is up to date.');
  await updated.waitFor();
  await button('Repair installation').click();
  const repaired = button('Dismiss: All set.');
  await repaired.waitFor();
  assert(await offline.isVisible());
  assert(await updated.isVisible());
  await capture('stacked-notices');
  await updated.click();
  await updated.waitFor({ state: 'detached' });
  assert(await repaired.isVisible());
  await repaired.waitFor({ state: 'detached' });

  await page.evaluate(() => {
    const { status } = window.auramFixture;
    status.busy = true;
    status.progress = { jobId: 2, revision: 1, state: 'running', title: 'Verifying Auram', activePhase: 0, phases: [
      { id: 'files', label: 'Pack files', state: 'running', completed: 0, total: 0, percent: null, detail: 'Discovering files.', batch: null },
    ] };
  });
  const activity = page.getByRole('region', { name: 'Operation progress' });
  const phase = activity.getByRole('progressbar', { name: 'Pack files', exact: true });
  await phase.waitFor();
  assert.equal(await phase.getAttribute('aria-valuetext'), 'Working');
  assert.equal(await phase.getAttribute('aria-valuenow'), null);
  assert(await button('Choose directory').isDisabled());
  await page.evaluate(() => {
    const progress = window.auramFixture.status.progress;
    progress.revision++;
    progress.phases[0].batch = { label: 'Verify files', basis: 'files', completed: 5, total: 10, cached: 2, readyBytes: 0, totalBytes: null, percent: 50 };
  });
  const counts = activity.getByText('5 / 10 files ready · 2 reused', { exact: true });
  await counts.waitFor();
  const details = activity.getByRole('region', { name: 'Progress details' });
  await details.focus();
  await page.keyboard.press('End');
  await counts.evaluate(node => {
    const scroller = node.closest('.activity-scroll');
    if (!scroller) throw Error('File counts must be inside the progress scroll region');
  });
  await page.waitForFunction(() => {
    const details = document.querySelector('.activity-scroll');
    return details && details.scrollHeight - details.clientHeight - details.scrollTop <= 1;
  });
  assert.match(await activity.innerText(), /50%\s+of files verified/);
  await capture('file-progress');
  await button('Cancel').click();
  await button('Stopping').waitFor();
  await page.evaluate(() => {
    const { status } = window.auramFixture;
    status.busy = false;
    status.progress.state = 'cancelled';
    status.progress.revision++;
  });
  await activity.waitFor({ state: 'hidden' });
  const calls = await page.evaluate(() => window.auramFixture.calls);
  assert.deepEqual(calls.filter(({ cmd }) => cmd === 'change_data_location').map(({ args }) => args.change), [
    { kind: 'move', parentDirectory: '/fixtures/another-drive' }, { kind: 'reset' }, { kind: 'resetUnavailable' },
    { kind: 'cancel' }, { kind: 'retry' }, { kind: 'retry' },
  ]);
  assert.deepEqual(calls.filter(({ cmd }) => cmd === 'save_memory_preferences').map(({ args }) => args.preferences.automatic), [false, true]);
  assert.deepEqual(calls.filter(({ cmd }) => cmd === 'save_game_performance').map(({ args }) => args.enabled), [false, true]);
  assert.equal(calls.filter(({ cmd, args }) => cmd === 'update_launcher' && args.manual).length, 2);
  assert.equal(calls.filter(({ cmd, args }) => cmd === 'run_operation' && args.operation === 'repair').length, 1);
  assert.equal(calls.filter(({ cmd }) => cmd === 'cancel_operation').length, 1);
  assert.deepEqual(errors, []);
  await writeFile(resolve(output, 'settings-calls.json'), JSON.stringify(calls, null, 2));
  await page.close();
}

async function verifyStartupAppearance(browser, url) {
  const snapshots = [];
  for (const colorScheme of ['light', 'dark']) {
    const opposite = colorScheme === 'dark' ? 'light' : 'dark';
    for (const preference of [null, opposite]) {
      const page = await browser.newPage({ viewport: { width: 390, height: 500 }, colorScheme });
      try {
        if (preference) await page.addInitScript(value => localStorage.setItem('auram.appearance', value), preference);
        await page.route(/\/src\/main\.tsx(?:\?.*)?$/, route => route.abort());
        await page.goto(url, { waitUntil: 'load' });
        const canvas = await page.evaluate(() => {
          const root = document.documentElement;
          const { backgroundColor, colorScheme } = getComputedStyle(root);
          return {
            preference: root.dataset.appearance,
            dark: root.classList.contains('dark'),
            backgroundColor,
            colorScheme,
            mounted: document.querySelector('#root').hasChildNodes(),
          };
        });
        const expected = preference ?? colorScheme;
        assert.deepEqual(canvas, {
          preference: preference ?? 'system',
          dark: expected === 'dark',
          backgroundColor: expected === 'dark' ? 'rgb(0, 0, 0)' : 'rgb(248, 247, 250)',
          colorScheme: preference ?? 'light dark',
          mounted: false,
        }, `launch canvas with ${preference ?? 'System'} on ${colorScheme}`);
        snapshots.push({ systemAppearance: colorScheme, ...canvas });
      } finally {
        await page.close();
      }
    }
  }
  await writeFile(resolve(output, 'startup-appearance.json'), JSON.stringify(snapshots, null, 2));
}

async function verifyReducedMotion(browser, url, mockScript, status) {
  const page = await browser.newPage({ viewport: { width: 390, height: 500 }, reducedMotion: 'reduce', colorScheme: process.env.AURAM_THEME || 'dark' });
  await page.addInitScript({ content: `${mockScript}\n(${installFixture})(${JSON.stringify(status)});` });
  await page.goto(url, { waitUntil: 'domcontentloaded' });
  const button = name => page.getByRole('button', { name, exact: true });
  const activeAnimations = locator => locator.evaluate(element => element.getAnimations({ subtree: true }).map(animation => animation.animationName ?? animation.transitionProperty));
  const launch = button('Launch Auram');
  await launch.hover();
  assert.equal(await launch.evaluate(node => getComputedStyle(node, '::after').animationName), 'none', 'the hovered launch action must not glint');
  await page.locator('.pack-atmosphere[data-animated=false]').waitFor({ state: 'attached' });
  assert.equal(await page.locator('.pack-atmosphere canvas').count(), 0);
  assert.deepEqual(await activeAnimations(page.locator('.pack-panel')), []);
  const changeVersion = button('Change version');
  await changeVersion.click();
  const dialog = page.getByRole('dialog', { name: 'Change client version' });
  await dialog.waitFor();
  assert.equal(await dialog.evaluate(node => getComputedStyle(node).animationName), 'none');
  await page.keyboard.press('Escape');
  await dialog.waitFor({ state: 'detached' });
  assert(await changeVersion.evaluate(node => node === document.activeElement));

  await button('Settings').click();
  await button('Check for launcher updates').click();
  const notice = button('Dismiss: Launcher is up to date.');
  await notice.waitFor();
  assert.deepEqual(await activeAnimations(page.getByRole('region', { name: 'Notifications' })), []);
  const dismissal = await notice.evaluate(async node => {
    const item = node.closest('.notification');
    node.click();
    await new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
    return item.isConnected;
  });
  assert.equal(dismissal, false, 'reduced-motion dismissal must not wait for an exit animation');

  await page.evaluate(() => {
    const { status } = window.auramFixture;
    status.busy = true;
    status.progress = { jobId: 1, revision: 1, state: 'running', title: 'Verifying Auram', activePhase: 0, phases: [
      { id: 'files', label: 'Pack files', state: 'running', completed: 0, total: 0, percent: null, detail: 'Discovering files.', batch: null },
    ] };
  });
  const activity = page.getByRole('region', { name: 'Operation progress' });
  const phase = activity.getByRole('progressbar', { name: 'Pack files', exact: true });
  await phase.waitFor();
  assert.equal(await phase.getAttribute('aria-valuetext'), 'Working');
  assert.deepEqual(await activeAnimations(activity), [], 'indeterminate progress remains visible without pulsing or spinning');
  await button('Play').click();
  const busyAction = page.locator('.play-button');
  await busyAction.waitFor();
  assert(await busyAction.isDisabled());
  assert.deepEqual(await activeAnimations(busyAction), []);
  await page.close();
}

async function verifyEdges(browser, url, mockScript, status, engineName) {
  const page = await browser.newPage({ viewport: { width: 390, height: 500 }, colorScheme: process.env.AURAM_THEME || 'dark' });
  page.setDefaultTimeout(7000);
  const errors = [];
  page.on('pageerror', error => errors.push(String(error)));
  const longName = `Workshop – ${'MapRecovery'.repeat(9)}`;
  const longPath = `/fixtures/${'MountedStorage'.repeat(10)}/AuramLauncher`;
  const initial = structuredClone(status);
  initial.servers[0].name = longName;
  initial.servers[0].target.directory = `${longPath}/server`;
  initial.servers = initial.servers.slice(0, 2);
  initial.dataPath = longPath;
  const versions = ['v2.8.0', ...Array.from({ length: 32 }, (_, index) => `v2.7.${31 - index}`)];
  await page.addInitScript({ content: `${mockScript}\n(${installFixture})(${JSON.stringify(initial)}, { versions: ${JSON.stringify(versions)} });` });
  await page.goto(url, { waitUntil: 'domcontentloaded', timeout: 20000 });
  const button = name => page.getByRole('button', { name, exact: true });
  const capture = async name => {
    const overflow = await page.evaluate(() => {
      const regions = [document.documentElement, ...document.querySelectorAll('.view-scroll, .server-console-output')];
      return regions.filter(node => node.scrollWidth > node.clientWidth + 1).map(node => ({
        region: node.className, width: node.clientWidth, scrollWidth: node.scrollWidth,
        descendants: [...node.querySelectorAll('*')].filter(child => child.getBoundingClientRect().right > node.getBoundingClientRect().right + 1)
          .slice(0, 10).map(child => String(child.className || child.tagName)),
      }));
    });
    assert.deepEqual(overflow, [], `horizontal overflow: ${name}`);
    await page.screenshot({ path: resolve(output, `390-${name}.png`), animations: 'disabled' });
  };
  const launch = button('Launch Auram');
  await launch.hover();
  assert.equal(await launch.evaluate(node => getComputedStyle(node, '::after').animationName), 'auram-button-glint');
  await page.waitForFunction(() => {
    const words = Array.from(document.querySelectorAll('.pack-signature span[aria-hidden] span')).filter(node => node.children.length === 0);
    return words.length === 3 && words.every(node => getComputedStyle(node).opacity === '1');
  });
  const changeVersion = button('Change version');
  await changeVersion.click();
  const dialog = page.getByRole('dialog', { name: 'Change client version' });
  const list = dialog.getByRole('list', { name: 'Pack versions' });
  await list.getByRole('listitem').last().waitFor();
  const handoff = await list.evaluate(node => {
    const panel = node.closest('[data-slot="dialog-content"]');
    const dispatch = (type, clientY) => {
      const event = new Event(type, { bubbles: true, cancelable: true });
      Object.defineProperty(event, 'touches', { value: type === 'touchend' ? [] : [{ clientX: 150, clientY }] });
      node.dispatchEvent(event);
    };
    const sample = () => ({ list: node.scrollTop, panel: panel.scrollTop, drag: panel.style.getPropertyValue('--dialog-drag') });
    node.scrollTop = 100;
    const start = sample();
    dispatch('touchstart', 180);
    dispatch('touchmove', 230);
    const stillScrolling = sample();
    dispatch('touchmove', 350);
    const dragging = sample();
    dispatch('touchend', 350);
    return { start, stillScrolling, dragging };
  });
  assert.deepEqual(handoff, {
    start: { list: 100, panel: 0, drag: '' }, stillScrolling: { list: 50, panel: 0, drag: '0px' }, dragging: { list: 0, panel: 0, drag: '70px' },
  });
  await dialog.waitFor({ state: 'hidden' });
  await page.waitForFunction(() => document.activeElement?.textContent?.trim() === 'Change version');
  assert(!await page.evaluate(() => window.auramFixture.calls.some(call => call.cmd === 'switch_client_version')));

  await button('Force reinstall').click();
  const reinstall = page.getByRole('dialog', { name: /Force reinstall/ });
  await reinstall.waitFor();
  const keyboardViewport = { height: 330, offsetTop: 12 };
  await page.evaluate(viewport => {
    Object.defineProperties(window.visualViewport, Object.fromEntries(Object.entries(viewport).map(([key, value]) => [key, { value, configurable: true }])));
    window.visualViewport.dispatchEvent(new Event('resize'));
  }, keyboardViewport);
  await page.waitForFunction(bottom => {
    const panel = document.querySelector('[data-slot="dialog-content"]');
    const box = panel?.getBoundingClientRect();
    return box && Math.abs(box.bottom - bottom) < 1 && box.top > 12;
  }, keyboardViewport.height + keyboardViewport.offsetTop);
  await capture('flyout-keyboard-clearance');
  await page.keyboard.press('Escape');
  await reinstall.waitFor({ state: 'hidden' });
  await page.evaluate(() => {
    delete window.visualViewport.height;
    delete window.visualViewport.offsetTop;
  });

  await button('Servers').press('Enter');
  const row = button(`Open ${longName}`);
  await row.waitFor();
  const shortList = await page.locator('.server-row').evaluateAll(nodes => nodes.map(node => getComputedStyle(node).animationDelay));
  assert.deepEqual(shortList, ['0s', '0.035s']);
  await row.focus();
  await page.keyboard.press(engineName === 'webkit' && process.platform === 'darwin' ? 'Alt+Tab' : 'Tab');
  const openConsole = button(`Open console · ${longName}`);
  assert(await openConsole.evaluate(node => node === document.activeElement));
  await capture('long-server-row');
  await page.keyboard.press('Enter');
  const title = page.getByRole('heading', { name: longName, exact: true });
  await title.waitFor();
  const log = page.getByRole('log', { name: 'Server output' });
  await log.locator('.server-console-line.stderr').first().waitFor();
  await page.waitForFunction(() => {
    const output = document.querySelector('.server-console-output');
    const header = document.querySelector('.server-console-header');
    const line = output?.querySelector('.server-console-line');
    return line && output.getBoundingClientRect().bottom - header.getBoundingClientRect().bottom >= line.getBoundingClientRect().height * 4;
  });
  await capture('long-console-title');

  await button('Settings').press('Enter');
  await page.getByText(longPath, { exact: true }).scrollIntoViewIfNeeded();
  await page.waitForFunction(() => [...document.querySelectorAll('.settings-sections > *')]
    .every(node => !node.getAnimations().some(animation => animation.animationName === 'enter-up' && animation.playState !== 'finished')));
  await capture('long-storage-path');

  const expectedTheme = process.env.AURAM_THEME === 'light' ? 'dark' : 'light';
  await page.evaluate(() => {
    const starts = [];
    const section = document.querySelector('.settings-section');
    const track = event => { if (event.animationName === 'enter-up') starts.push(event.target.className); };
    document.addEventListener('animationstart', track);
    window.readEntranceEvents = () => ({ starts, sameSection: section === document.querySelector('.settings-section') });
  });
  await page.emulateMedia({ colorScheme: expectedTheme });
  await page.waitForFunction(theme => document.documentElement.classList.contains('dark') === (theme === 'dark'), expectedTheme);
  await button('Check for launcher updates').click();
  const notice = button('Dismiss: Launcher is up to date.');
  await notice.waitFor();
  await page.evaluate(() => {
    const { status } = window.auramFixture;
    status.busy = true;
    status.progress = { jobId: 3, revision: 1, state: 'running', title: 'Verifying Auram', activePhase: 0, phases: [
      { id: 'files', label: 'Pack files', state: 'running', completed: 0, total: 10, percent: 0 },
    ] };
  });
  const cancel = button('Cancel');
  await cancel.waitFor();
  await cancel.click({ trial: true });
  assert(await notice.isVisible(), 'the activity control remains clickable with a notice on screen');
  await capture('notice-with-activity');
  await page.evaluate(() => {
    const progress = window.auramFixture.status.progress;
    progress.revision++;
    Object.assign(progress.phases[0], { completed: 5, percent: 50 });
  });
  const phase = page.getByRole('progressbar', { name: 'Pack files', exact: true });
  await page.waitForFunction(() => document.querySelector('[role=progressbar][aria-label="Pack files"]')?.getAttribute('aria-valuenow') === '50');
  assert.equal(await phase.getAttribute('aria-valuenow'), '50');
  const motion = await page.evaluate(() => window.readEntranceEvents());
  assert.deepEqual(motion, { starts: [], sameSection: true });
  await cancel.click();
  await button('Stopping').waitFor();
  assert.deepEqual(errors, []);
  await writeFile(resolve(output, 'edges.json'), JSON.stringify({ handoff, keyboardViewport, shortList, motion }, null, 2));
  await page.close();
}

async function swipeDialog(page) {
  await page.getByRole('dialog').getByRole('heading').first().evaluate(target => {
    const dispatch = (type, clientY) => {
      const event = new Event(type, { bubbles: true, cancelable: true });
      Object.defineProperty(event, 'touches', { value: type === 'touchend' ? [] : [{ clientX: 150, clientY }] });
      target.dispatchEvent(event);
    };
    dispatch('touchstart', 220);
    dispatch('touchmove', 335);
    dispatch('touchend', 335);
  });
}

async function verifyAppearance(page, original) {
  const other = original === 'dark' ? 'light' : 'dark';
  const assertTheme = theme => page.waitForFunction(dark => document.documentElement.classList.contains('dark') === dark, theme === 'dark');
  const nativeThemes = () => page.evaluate(() => window.auramFixture.calls
    .filter(call => call.cmd === 'plugin:app|set_app_theme').map(call => call.args.theme));
  const chooseTheme = name => page.getByRole('radio', { name, exact: true }).press('Space');
  assert.deepEqual(await nativeThemes(), [null]);
  await page.emulateMedia({ colorScheme: other });
  await assertTheme(other);
  await chooseTheme(original);
  await assertTheme(original);
  assert.deepEqual(await nativeThemes(), [null, original]);
  await page.reload();
  await assertTheme(original);
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  assert.deepEqual(await nativeThemes(), [original]);
  await chooseTheme('system');
  await assertTheme(other);
  await page.emulateMedia({ colorScheme: original, reducedMotion: 'reduce' });
  await assertTheme(original);
  assert.deepEqual(await nativeThemes(), [original, null]);
  assert.equal(await page.locator('.settings-section').first().evaluate(node => getComputedStyle(node).animationName), 'none');
}

async function verifyActivity(page, capture) {
  const cancel = page.getByRole('button', { name: 'Cancel', exact: true });
  await page.evaluate(() => {
    const { status } = window.auramFixture;
    status.busy = true;
    status.progress = { jobId: 1, revision: 1, state: 'running', title: 'Updating Auram', activePhase: 1, phases: [
      { id: 'manifest', label: 'Read pack', state: 'complete', percent: 100 },
      { id: 'files', label: 'Pack files', state: 'running', percent: null, detail: 'Verifying a disposable fixture download.',
        batch: { label: 'Verify files', basis: 'bytes', completed: 40, total: 185, cached: 14, readyBytes: 1048576, totalBytes: 4194304, percent: 25 } },
    ] };
  });
  await cancel.waitFor();
  const original = page.viewportSize();
  const next = original.width >= 640 ? { width: 390, height: 500 } : { width: 1100, height: 760 };
  await page.getByRole('button', { name: 'Meadow', exact: true }).click();
  await page.setViewportSize(next);
  await page.getByRole('heading', { name: 'Meadow' }).waitFor();
  await page.getByText('25%', { exact: false }).waitFor();
  const box = await cancel.boundingBox();
  assert(box.y >= 0 && box.y + box.height <= next.height - (next.width < 640 ? 62 : 0), 'Cancel must clear the bottom nav');
  await capture(`activity-${next.width}`);
  await cancel.click();
  await page.getByRole('button', { name: 'Stopping', exact: true }).waitFor();
  assert(await page.evaluate(() => window.auramFixture.calls.some(({ cmd }) => cmd === 'cancel_operation')));
  await page.setViewportSize(original);
}

async function inspectScrolling(page, capture, output, width, engineName) {
  const scroller = page.locator('.view-scroll');
  const rows = page.locator('.server-row');
  const timing = await rows.evaluateAll(nodes => nodes.map(node => {
    const style = getComputedStyle(node);
    return { name: style.animationName, delay: style.animationDelay, duration: style.animationDuration };
  }));
  assert.equal(timing[0].delay, '0s');
  assert.equal(timing[1].delay, '0.035s');
  assert.equal(timing.at(-1).delay, '0.4s');
  await rows.last().getByRole('button').first().focus();
  assert.equal(await rows.last().evaluate(node => getComputedStyle(node).opacity), '1');
  await scroller.evaluate(node => { node.scrollTop = 0; });
  await page.keyboard.press('Tab');
  await scroller.evaluate(node => { node.scrollTop = 0; });
  const view = await scroller.boundingBox();
  await page.mouse.move(view.x + view.width / 2, view.y + view.height / 2);
  await page.mouse.wheel(0, 130);
  await page.waitForFunction(() => document.querySelector('.view-scroll').scrollTop > 0);
  const wheel = await scroller.evaluate(node => node.scrollTop);
  await scroller.evaluate(node => { node.scrollTop = 0; });
  const sample = await measureScroll(scroller);
  await page.waitForFunction(() => document.querySelector('.shell').hasAttribute('data-scrolled'));
  if (width === 390) {
    const layering = await page.locator('.sidebar-nav').evaluate(nav => {
      const view = document.querySelector('.view-scroll');
      const glass = nav.querySelector('.edge-glass');
      return { overlap: view.getBoundingClientRect().bottom - nav.getBoundingClientRect().top,
        extension: nav.getBoundingClientRect().top - glass.getBoundingClientRect().top };
    });
    assert(layering.overlap >= 60 && layering.extension >= 16, 'glass extends over actual scrolled content');
  }
  await capture('servers-under-glass');
  await scroller.evaluate(node => { node.scrollTop = node.scrollHeight; });
  await page.waitForFunction(() => !document.querySelector('.shell').hasAttribute('data-scroll-ahead'));
  if (width === 390) {
    const lastAction = rows.last().getByRole('button').last();
    const [action, tabs] = await Promise.all([lastAction.boundingBox(), page.locator('.sidebar-nav').boundingBox()]);
    assert(action.y + action.height <= tabs.y, 'last server action must clear the tab bar');
  }
  await capture('servers-scroll-end');
  if (width === 1100 && engineName === 'chromium') {
    await scroller.evaluate(node => { node.scrollTop = 0; });
    const box = await scroller.boundingBox();
    await capture('servers-thumb-rest');
    await page.mouse.move(box.x + box.width - 6, box.y + 32);
    await capture('servers-thumb-hover');
    await page.mouse.down();
    await page.mouse.move(box.x + box.width - 6, box.y + 112, { steps: 8 });
    await capture('servers-thumb-drag');
    await page.mouse.up();
    assert(await scroller.evaluate(node => node.scrollTop > 100), 'native thumb drag scrolls the page');
  }
  await writeFile(resolve(output, `${width}-motion.json`), JSON.stringify({ timing, wheel, sample }, null, 2));
  await scroller.evaluate(node => { node.scrollTop = 0; });
  await page.mouse.move(4, 4);
}

async function recordScrollInteraction(page, scroller, engineName, width) {
  const box = await scroller.evaluate(node => {
    if (node === document.scrollingElement) return { x: 0, y: 0, width: innerWidth, height: innerHeight };
    const { x, y, width, height } = node.getBoundingClientRect();
    return { x, y, width, height };
  });
  await page.waitForTimeout(650);
  await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
  await page.mouse.wheel(0, 210);
  await page.waitForTimeout(500);
  const wheel = await scroller.evaluate(node => node.scrollTop);
  assert(wheel > 0, 'recorded wheel input scrolls the page');
  await page.mouse.wheel(0, 10000);
  await page.waitForTimeout(500);
  const end = await scroller.evaluate(node => node.scrollHeight - node.clientHeight - node.scrollTop);
  assert(Math.abs(end) <= 1, 'recorded wheel input reaches the end');
  await page.mouse.wheel(0, -10000);
  await page.waitForTimeout(500);
  let drag = null;
  if (engineName === 'chromium' && width === 1100) {
    const thumbX = box.x + box.width - 6;
    await page.mouse.move(thumbX, box.y + 32);
    await page.waitForTimeout(300);
    const start = await scroller.evaluate(node => node.scrollTop);
    await page.mouse.down();
    await page.mouse.move(thumbX, box.y + 112, { steps: 16 });
    await page.waitForTimeout(350);
    drag = (await scroller.evaluate(node => node.scrollTop)) - start;
    await page.mouse.up();
    assert(drag > 100, 'recorded thumb drag scrolls the page');
  }
  await writeFile(resolve(output, `${width}-scroll-interaction.json`), JSON.stringify({ wheel, end, drag }, null, 2));
}

async function measureScroll(scroller) {
  return scroller.evaluate(async node => {
    const measure = hideGlass => new Promise(resolve => {
      const flag = document.createElement('style');
      flag.textContent = hideGlass ? '.edge-glass i { backdrop-filter:none!important; -webkit-backdrop-filter:none!important; }' : '';
      document.head.append(flag);
      const frames = [];
      const initialLines = node.querySelectorAll('.server-console-line').length;
      const distance = Math.max(0, Math.min(539, node.scrollHeight - node.clientHeight));
      let previous;
      const step = now => {
        if (previous !== undefined) frames.push(now - previous);
        previous = now;
        node.scrollTop = (frames.length % 50) * (distance / 49);
        if (frames.length < 60) requestAnimationFrame(step);
        else {
          flag.remove();
          resolve({ frames, distance, appendedLines: node.querySelectorAll('.server-console-line').length - initialLines });
        }
      };
      requestAnimationFrame(step);
    });
    return { on: await measure(false), off: await measure(true) };
  });
}

function installFixture(status, { latestPack, holdPreparation, requireServerEula, versions = ['v2.8.0', 'v2.7.0', 'v2.6.0'] } = {}) {
  const calls = [];
  const location = {
    currentPath: status.dataPath, defaultPath: status.dataPath, folderName: 'AuramLauncher', isDefault: true,
    pendingPath: null, cleanupPending: false, unavailable: null, notice: null, applicationPath: '/Applications/Auram.app', platform: 'macos',
  };
  window.auramFixture = { calls, status, location, log: '', requestBug() {
    sessionStorage.setItem('pendingBugReport', 'true');
    return window.__TAURI_INTERNALS__.invoke('plugin:event|emit', { event: 'bug-report-requested', payload: null });
  } };
  let completeSignIn;
  let cancelBenchmark;
  let attempts = 0;
  let nextServerId = 0;
  let failedInspection = false;
  const acceptedServerDirectories = new Set();
  mockIPC((cmd, args) => {
    calls.push({ cmd, args: structuredClone(args) });
    switch (cmd) {
      case 'plugin:app|set_app_theme': return null;
      case 'take_bug_report_request': {
        const pending = sessionStorage.getItem('pendingBugReport') === 'true';
        sessionStorage.removeItem('pendingBugReport');
        return pending;
      }
      case 'get_status': return structuredClone(status);
      case 'benchmark_history': return {latest: null, previous: null};
      case 'run_benchmark': {
        attempts += 1;
        if (attempts === 1) return new Promise((resolve, reject) => { cancelBenchmark = () => reject('Benchmark cancelled'); });
        if (attempts === 2) throw 'The local server stopped unexpectedly';
        const latest = {
          id: 'fixture', pack: '2083', width: 1920, height: 1080, hidden: false,
          display: {renderer: 'NVIDIA GeForce RTX 5090', shader: 'AuramBliss', shaderActive: true},
          scenes: ['Overworld flyby', 'Working factory', 'Fast camera turns'].map(title => ({
            title, native: 48, real: 47, generated: 70, presented: 117, tick: 10, tps: 20, p99: 54,
          })),
        };
        return {latest, previous: {...latest, id: 'prior'}};
      }
      case 'benchmark_files': return args.export ? 'Auram-QA-test.zip' : '';
      case 'game_log': {
        const log = window.auramFixture.log;
        return { offset: log.length, reset: args.after === null, text: log.slice(args.after ?? 0) };
      }
      case 'cancel_operation':
        cancelBenchmark?.();
        cancelBenchmark = undefined;
        if (status.progress) {
          status.progress.state = 'cancelling';
          status.progress.revision += 1;
        }
        completeSignIn?.(undefined, Error('Sign-in cancelled'));
        return null;
      case 'update_launcher': {
        const error = window.auramFixture.updaterError;
        if (error) {
          window.auramFixture.updaterError = null;
          throw Error(error);
        }
        return 'Launcher is up to date.';
      }
      case 'prepare_pack_update':
        if (args.retry) status.packUpdate = { state: 'notInstalled', version: null, message: null, detail: null };
        if (holdPreparation && !args.retry) return new Promise(resolve => {
          window.auramFixture.releasePreparation = () => resolve(structuredClone(status.packUpdate));
        });
        return structuredClone(status.packUpdate);
      case 'retry_initialize': return null;
      case 'switch_client_version':
        status.pack = args.version ? { name: args.version, sha: 'fixture-pin' } : latestPack;
        status.settings.packVersion = args.version ? status.pack : null;
        status.packUpdate = { state: 'ready', version: status.pack.name, message: null, detail: null };
        return structuredClone(status.packUpdate);
      case 'copy_code_and_open': return null;
      case 'select_account':
        status.settings.useOffline = args.choice.kind === 'offline';
        if (status.settings.useOffline) status.settings.offlineName = args.choice.name;
        return null;
      case 'run_operation':
        switch (args.operation) {
          case 'install':
          case 'forceReinstall':
            status.pack = latestPack;
            status.packUpdate = { state: 'ready', version: latestPack.name, message: null, detail: null };
            return null;
          case 'signIn': return new Promise((resolve, reject) => {
            completeSignIn = (name, error) => {
              completeSignIn = undefined;
              if (error) reject(error);
              else {
                status.account = { name, uuid: 'fixture', xuid: 'fixture' };
                status.settings.useOffline = false;
                resolve(null);
              }
            };
            window.auramFixture.finishSignIn = (name = 'FixturePlayer') => completeSignIn(name);
            void window.__TAURI_INTERNALS__.invoke('plugin:event|emit', {
              event: 'device-challenge', payload: { code: 'ABCD-EFGH', verificationUri: 'https://example.invalid', expiresAt: Date.now() + 600000 },
            });
          });
          case 'signOut': status.account = null; return null;
          case 'launch': status.game = { running: true, pid: 42, lastExit: null }; return null;
          case 'repair': return null;
          default: throw Error(`Unimplemented isolated operation: ${args.operation}`);
        }
      case 'report_screenshots': return ['2026-12-02.png', '2026-12-01.png'];
      case 'report_thumbnail': return Uint8Array.from(atob('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jWZkAAAAASUVORK5CYII='), c => c.charCodeAt(0)).buffer;
      case 'upload_report_images': return args.attachments.map((_, i) => 'https://example.invalid/' + i + '.png');
      case 'create_pack_issue':
        if (args.title === 'The sky flickers') throw Error('Connection lost after issue creation');
        return 43;
      case 'recover_pack_issue': return 42;
      case 'open_pack_issue': return null;
      case 'get_data_location': return structuredClone(location);
      case 'choose_data_directory': return { parentDirectory: '/fixtures/another-drive', dataDirectory: '/fixtures/another-drive/AuramLauncher' };
      case 'change_data_location': {
        const change = args.change;
        const destination = change.kind === 'move' ? `${change.parentDirectory}/${location.folderName}`
          : change.kind === 'retry' ? location.pendingPath
          : change.kind === 'reset' || change.kind === 'resetUnavailable' ? location.defaultPath : location.currentPath;
        Object.assign(location, { currentPath: destination, isDefault: destination === location.defaultPath,
          pendingPath: null, cleanupPending: false, unavailable: null });
        return null;
      }
      case 'save_memory_preferences': status.settings.memory = args.preferences; return null;
      case 'save_game_performance': status.settings.gamePerformance = args.enabled; return null;
      case 'save_settings': Object.assign(status.settings, args.settings); return null;
      case 'open_folder': return null;
      case 'cancel_server_inspection': return null;
      case 'list_pack_versions': return versions;
      case 'choose_server_directory': return '/fixtures/auram/servers/new';
      case 'save_server_instance': {
        const previous = status.servers.find(server => server.id === args.input.id);
        const instance = { packVersion: null, knownVersion: null, checkedAt: null, lastError: null, ...previous, ...structuredClone(args.input),
          id: previous?.id ?? `fixture-new-${++nextServerId}` };
        status.servers = [...status.servers.filter(server => server.id !== instance.id), instance];
        return structuredClone(instance);
      }
      case 'remove_server_instance':
        status.servers = status.servers.filter(server => server.id !== args.id);
        return null;
      case 'select_server_pack_version':
        status.servers.find(server => server.id === args.id).packVersion = args.version ? { name: args.version, sha: 'fixture-pin' } : null;
        return null;
      case 'deploy_server_instance': {
        const instance = status.servers.find(server => server.id === args.id);
        const target = instance.packVersion ?? status.pack;
        instance.knownVersion = { version: target.name, commit: target.sha, minecraft: '1.20.1', forge: '47.4.0' };
        return 'Fixture deployment complete.';
      }
      case 'inspect_server_instance': {
        const instance = status.servers.find(server => server.id === args.id);
        if (instance.target.kind === 'sftp') {
          const connection = instance.target.connection;
          if (connection.host === 'fixture.invalid' && !failedInspection) {
            failedInspection = true;
            throw Error('Fixture server unavailable');
          }
          if (args.trustFingerprint === 'SHA256:fixture') connection.fingerprint = args.trustFingerprint;
          if (!connection.fingerprint) return { version: null, hostKey: { fingerprint: 'SHA256:fixture', changed: false }, recoveryRequired: false };
        }
        return { version: instance.knownVersion, hostKey: null, recoveryRequired: false };
      }
      case 'open_minecraft_eula':
      case 'open_server_instance': return null;
      case 'manage_local_server': {
        const directory = status.servers.find(server => server.id === args.id).target.directory;
        if (requireServerEula && ['start', 'restart'].includes(args.action) && !acceptedServerDirectories.has(directory)) {
          if (args.acceptEulaFor !== directory) return { status: 'eulaRequired', directory };
          acceptedServerDirectories.add(directory);
        }
        status.localServers = status.localServers.filter(server => server.id !== args.id);
        if (args.action !== 'close') status.localServers.push(args.action === 'stop'
          ? { id: args.id, state: 'stopped', exit: 'Fixture server stopped' }
          : { id: args.id, state: 'running', exit: null });
        return { status: 'done' };
      }
      case 'local_server_console': return Array.from({ length: args.after ? 1 : 75 }, (_, index) => ({
        id: args.after + index + 1, source: index === 3 ? 'stderr' : 'stdout', text: `[Server thread/INFO] Auram fixture output ${args.after + index + 1}`,
      }));
      case 'send_server_command': return null;
      default: throw Error(`Unimplemented isolated command: ${cmd}`);
    }
  }, { shouldMockEvents: true });
  const invoke = window.__TAURI_INTERNALS__.invoke;
  window.__TAURI_INTERNALS__.invoke = (cmd, args, options) => invoke(cmd,
    cmd === 'plugin:event|unlisten' ? { ...args, id: args.eventId } : args, options);
}
