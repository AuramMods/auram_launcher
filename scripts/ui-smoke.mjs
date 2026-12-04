import assert from 'node:assert/strict';
import { mkdir, readFile, writeFile } from 'node:fs/promises';
import { createRequire } from 'node:module';
import { resolve } from 'node:path';
import { createServer } from 'vite';

const require = createRequire(import.meta.url);
const playwright = require(process.env.AURAM_PLAYWRIGHT || 'playwright');
const output = resolve('.qa', process.argv[2] || 'ui-current');
await mkdir(output, { recursive: true });
const server = await createServer({ server: { port: 0, hmr: false } });
await server.listen();
try {
  const engine = playwright[process.env.AURAM_BROWSER || 'chromium'];
  const browser = await engine.launch();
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
      settings: { microsoftClientId: 'fixture', browserLogin: false, memory: { automatic: true, manualHeapGib: null }, packVersion: null },
      memory: { systemMemoryMib: 32768, maximumMib: 9216, initialMib: 2048, profile: 'Low memory' },
      packUpdate: { state: 'ready', version: pack.name, message: null, detail: null },
      busy: false, progress: null, game: { running: false, pid: null, lastExit: null },
      servers, localServers: servers.slice(0, 2).map(({ id }) => ({ id, state: 'running', exit: null })),
      dataPath: '/fixtures/auram', clientPath: '/fixtures/auram/client',
    };
    const mockSource = await readFile(new URL(import.meta.resolve('@tauri-apps/api/mocks')), 'utf8');
    const mockScript = mockSource.slice(0, mockSource.lastIndexOf('export {'));
    const widths = process.env.AURAM_WIDTHS?.split(',').map(Number) ?? [1100, 390];
    for (const width of widths) {
      const page = await browser.newPage({ viewport: { width, height: width < 640 ? 500 : 760 }, colorScheme: process.env.AURAM_THEME || 'dark' });
      page.setDefaultTimeout(6000);
      const errors = [];
      page.on('pageerror', error => errors.push(String(error)));
      await page.addInitScript({ content: `${mockScript}\n(${installFixture})(${JSON.stringify(status)});` });
      await page.goto(server.resolvedUrls.local[0]);
      const button = name => page.getByRole('button', { name, exact: true });
      const capture = async name => {
        await page.screenshot({ path: resolve(output, `${width}-${name}.png`), animations: 'disabled' });
        assert.equal(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), true, `horizontal overflow: ${width}-${name}`);
      };
      const navigate = name => button(name).click();
      await button('Launch Auram').waitFor();
      await capture('play');
      await button(/Change version/).click();
      await page.getByRole('dialog', { name: 'Change client version' }).waitFor();
      await page.getByRole('button', { name: /Auram v2\.7\.0/ }).waitFor();
      await capture('version');
      await page.keyboard.press('Escape');
      await button(/Force reinstall/).click();
      await page.getByRole('dialog', { name: /Force reinstall/ }).waitFor();
      await capture('reinstall');
      await page.mouse.click(4, 4);
      await page.getByRole('dialog').waitFor({ state: 'hidden' });
      assert(await button(/Force reinstall/).evaluate(node => node === document.activeElement));
      if (width < 640) {
        await button(/Force reinstall/).click();
        await swipeDialog(page);
        await page.getByRole('dialog').waitFor({ state: 'hidden' });
      }
      await navigate(/^(Server|Servers)$/);
      await page.getByRole('list', { name: 'Saved servers' }).waitFor();
      await capture('servers');
      await button('Open Remote archive').click();
      await page.getByRole('dialog').getByText('Trust key & connect').waitFor();
      await capture('server-editor');
      await page.mouse.click(4, 4);
      if (width < 640) await swipeDialog(page);
      assert(await page.getByRole('dialog').isVisible());
      await page.getByRole('dialog').getByRole('button', { name: 'Close', exact: true }).first().click();
      await button('Open console · Meadow').click();
      await page.getByLabel('Server output').getByText(/Auram fixture output/).first().waitFor();
      await page.getByLabel('Server command').fill('list');
      await button('Send').click();
      await capture('console');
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
      assert.deepEqual(errors, []);
      await page.close();
    }
    const fresh = await browser.newPage({ viewport: { width: 390, height: 500 } });
    const freshStatus = { ...status, pack: null, account: null, servers: [], localServers: [], packUpdate: { state: 'notInstalled', version: null, message: null, detail: null } };
    await fresh.addInitScript({ content: `${mockScript}\n(${installFixture})(${JSON.stringify(freshStatus)});` });
    await fresh.goto(server.resolvedUrls.local[0]);
    await fresh.getByRole('button', { name: 'Install Auram' }).waitFor();
    await fresh.screenshot({ path: resolve(output, '390-fresh.png'), animations: 'disabled' });
  } finally {
    await browser.close();
  }
} finally {
  await server.close();
}
console.log(`Launcher fixture captures: ${output}`);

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

function installFixture(status) {
  const calls = [];
  window.auramFixture = { calls, status };
  mockIPC((cmd, args) => {
    calls.push({ cmd, args });
    switch (cmd) {
      case 'get_status': return status;
      case 'update_launcher': return 'Launcher is up to date.';
      case 'prepare_pack_update': return status.packUpdate;
      case 'get_data_location': return {
        currentPath: status.dataPath, defaultPath: status.dataPath, folderName: 'AuramLauncher', isDefault: true,
        pendingPath: null, cleanupPending: false, unavailable: null, notice: null, applicationPath: '/Applications/Auram.app', platform: 'macos',
      };
      case 'choose_data_directory': return { parentDirectory: '/fixtures/another-drive', dataDirectory: '/fixtures/another-drive/AuramLauncher' };
      case 'save_memory_preferences': status.settings.memory = args.preferences; return null;
      case 'save_settings': Object.assign(status.settings, args.settings); return null;
      case 'open_folder': return null;
      case 'cancel_server_inspection': return null;
      case 'list_pack_versions': return ['v2.8.0', 'v2.7.0', 'v2.6.0'];
      case 'inspect_server_instance': return { version: null, hostKey: { fingerprint: 'SHA256:fixture', changed: false }, recoveryRequired: false };
      case 'local_server_console': return Array.from({ length: args.after ? 1 : 75 }, (_, index) => ({
        id: args.after + index + 1, source: index === 3 ? 'stderr' : 'stdout', text: `[Server thread/INFO] Auram fixture output ${args.after + index + 1}`,
      }));
      case 'send_server_command': return null;
      default: throw Error(`Unimplemented isolated command: ${cmd}`);
    }
  }, { shouldMockEvents: true });
}
