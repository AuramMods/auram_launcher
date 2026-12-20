import React from 'react';
import { createRoot } from 'react-dom/client';
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { ArrowDownToLine, ArrowRight, MessageSquarePlus, Check, FolderOpen, Gamepad2, History, LoaderCircle, Play, RefreshCw, Server, Settings2, Terminal, Trash2, X } from 'lucide-react';
import { Button } from '@/components/ui/button';
import { JobProgressPanel } from '@/components/job-progress';
import { Benchmark } from '@/components/benchmark';
import { ForceReinstallDialog } from '@/components/force-reinstall-dialog';
import { SidebarAccount, type AccountChoice, type AccountSettings } from '@/components/sidebar-account';
import { ServerInstances } from '@/components/server-instances';
import { ServerConsole } from '@/components/server-console';
import { GameLog } from '@/components/game-log';
import { DataLocationSettings } from '@/components/data-location';
import { GameMemorySettings } from '@/components/game-memory';
import { PackAtmosphere, PackHeadline } from '@/components/pack-atmosphere';
import { PackVersionPicker } from '@/components/pack-version-picker';
import { AppearanceControl, initializeNativeAppearance } from '@/components/appearance';
import { EdgeGlass, useScrollEdges } from '@/components/scroll-edge';
import type { AutomaticMemory, MemoryPreferences } from '@/lib/game-memory';
import type { LocalServerAction, LocalServerStatus, PackVersion, ServerInstance } from '@/lib/server-instances';
import { isNewerProgress, type JobProgress } from '@/lib/job-progress';
import { createStartupTask, type PackPreparation } from '@/lib/startup';
import { Switch } from '@/components/ui/switch';
import { Input } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import { Notifications, useNotifications } from '@/components/notifications';
import { Dialog, DialogContent, DialogHeader, DialogTitle, DialogDescription, DialogFooter } from '@/components/ui/dialog';
import emblem from '../assets/icon.png';
import './style.css';
import './shell.css';
import './views.css';

type Profile = {name:string;uuid:string;xuid:string};
type AuthSettings = {microsoftClientId:string;browserLogin:boolean};
type Settings = AuthSettings & AccountSettings & {memory:MemoryPreferences;gamePerformance:boolean;packVersion:PackVersion|null};
type Status = {build:string;pack:{name:string;sha:string}|null;account:Profile|null;accountError:string|null;settings:Settings;memory:AutomaticMemory;packUpdate:PackPreparation;busy:boolean;progress:JobProgress|null;game:{running:boolean;pid:number|null;lastExit:string|null};servers:ServerInstance[];localServers:LocalServerStatus[];dataPath:string;clientPath:string};
type Operation = 'install'|'forceReinstall'|'repair'|'launch'|'signIn'|'signOut'|'buildServer';
type ServerEulaPrompt = {id:string; command:'start'|'restart'; directory:string};
type LocalServerOutcome = {status:'done'} | {status:'eulaRequired'; directory:string};
const ReportDialog = React.lazy(() => import('@/components/report/dialog'));

function App() {
  React.useEffect(() => {
    // HTML file drops are enabled for reports. Keep unhandled drops from navigating the launcher.
    const stayInLauncher = (event: DragEvent) => {
      if (event.dataTransfer?.types.includes('Files')) event.preventDefault();
    };
    window.addEventListener('dragover', stayInLauncher);
    window.addEventListener('drop', stayInLauncher);
    return () => { window.removeEventListener('dragover', stayInLauncher); window.removeEventListener('drop', stayInLauncher); };
  }, []);
  const [report, setReport] = React.useState<'closed' | 'manual' | { kind: 'bug' } | null>(null);
  const [startupReady, setStartupReady] = React.useState(false);
  const reportTrigger = React.useRef<HTMLButtonElement>(null);
  const [tab,setTab]=React.useState<'play'|'log'|'server'|'settings'|{serverId:string}>('play');
  const shell=React.useRef<HTMLDivElement>(null);
  const bindScrollEdges=useScrollEdges(shell);
  const [status,setStatus]=React.useState<Status|null>(null);
  const {notifications,notify,remove}=useNotifications();
  const showError=React.useCallback((message:string)=>notify(message,'error'),[notify]);
  React.useEffect(() => {
    let disposed = false;
    const receive = async () => {
      if (disposed) return;
      const requested = await invoke<boolean>('take_bug_report_request');
      if (requested) setReport({ kind: 'bug' });
      return requested;
    };
    const subscription = listen('bug-report-requested', () => void receive().catch(error => showError(String(error))));
    void subscription.then(receive).then(requested => {
      if (!disposed && !requested) setStartupReady(true);
    }).catch(error => {
      if (!disposed) { setStartupReady(true); showError(String(error)); }
    });
    return () => { disposed = true; void subscription.then(unlisten => unlisten(), () => {}); };
  }, [showError]);
  const showNotice=React.useCallback((message:string)=>notify(message,'success'),[notify]);
  const [active,setActive]=React.useState(false);
  const [benchmarking,setBenchmarking]=React.useState(false);
  const [serverActions,setServerActions]=React.useState<Partial<Record<string,LocalServerAction>>>({});
  const [serverErrors,setServerErrors]=React.useState<Partial<Record<string,string>>>({});
  const [serverEula,setServerEula]=React.useState<ServerEulaPrompt|null>(null);
  const [confirmReinstall,setConfirmReinstall]=React.useState(false);
  const [choosePackVersion,setChoosePackVersion]=React.useState(false);
  const reinstallTrigger=React.useRef<HTMLButtonElement>(null);
  const packVersionTrigger=React.useRef<HTMLButtonElement>(null);
  const [progress,setProgress]=React.useState<JobProgress|null>(null);
  const [settings,setSettings]=React.useState<AuthSettings|null>(null);
  const [savingPerformance,setSavingPerformance]=React.useState(false);
  const [challenge,setChallenge]=React.useState<{code:string;verificationUri:string;expiresAt:number}|null>(null);
  const [codeCopied,setCodeCopied]=React.useState(false);
  const [advanced,setAdvanced]=React.useState(false);
  const [updateStatus,setUpdateStatus]=React.useState('');
  const [packPreparation,setPackPreparation]=React.useState<PackPreparation>({state:'pending',version:null,message:null,detail:null});
  const lastProgress=React.useRef<Pick<JobProgress,'jobId'|'revision'>|null>(null);
  const receiveProgress=React.useCallback((next:JobProgress)=>{if(isNewerProgress(next,lastProgress.current)){lastProgress.current=next;setProgress(next);}},[]);
  const refresh = React.useCallback(async () => {
    const next = await invoke<Status>('get_status');
    setStatus(next);
    setSettings(previous => previous ?? {
      microsoftClientId: next.settings.microsoftClientId,
      browserLogin: next.settings.browserLogin,
    });
    if (next.progress) receiveProgress(next.progress);
    return next;
  }, [receiveProgress]);
  const acceptPreparation=React.useCallback((next:PackPreparation)=>{
    setPackPreparation(next);
    if(next.state==='failed')showError(next.message??'Pack preparation failed. Retry the update.');
    else if(next.state==='offline')notify(next.message??'Pack updates unavailable. The installed version can be launched.','info');
  },[notify,showError]);
  const startSession=React.useMemo(()=>createStartupTask({
    initialize:refresh,
    updateLauncher:()=>invoke<string>('update_launcher',{manual:false}),
    preparePack:()=>invoke<PackPreparation>('prepare_pack_update',{retry:false}),
    launcherStatus:setUpdateStatus,
  }),[refresh]);
  React.useEffect(()=>{
    if (!startupReady) return;
    let disposed=false;
    const subscription=listen<JobProgress>('progress',event=>{if(!disposed)receiveProgress(event.payload);});
    const challengeSubscription=listen<{code:string;verificationUri:string;expiresAt:number}>('device-challenge',event=>{if(!disposed){setCodeCopied(false);setChallenge(event.payload);}});
    startSession().then(async prepared=>{
      if(disposed)return;
      await refresh();if(!disposed)acceptPreparation(prepared);
    }).catch(error=>{if(!disposed){const message=String(error);showError(message);setPackPreparation({state:'failed',version:null,message,detail:null});}});
    const interval=setInterval(()=>{refresh().catch(()=>{});},1500);
    return ()=>{disposed=true;clearInterval(interval);void subscription.then(unlisten=>unlisten());void challengeSubscription.then(unlisten=>unlisten());};
  },[startupReady,refresh,receiveProgress,startSession,acceptPreparation,showError]);
  const accountError=status?.accountError??null;
  const reportedAccountError=React.useRef<string|null>(null);
  React.useEffect(()=>{
    if(accountError&&accountError!==reportedAccountError.current)showError(`Credential storage unavailable: ${accountError}`);
    reportedAccountError.current=accountError;
  },[accountError,showError]);
  const preparingPack=packPreparation.state==='pending'||packPreparation.state==='running';
  const packUpdateFailed=packPreparation.state==='failed';
  const busy=active||preparingPack||!!status?.busy||progress?.state==='running'||progress?.state==='cancelling';
  async function retryPackUpdate() {
    setProgress(null);
    setPackPreparation(previous=>({...previous,state:'running',message:null}));
    try {
      await invoke('retry_initialize');await refresh();
      const prepared=await invoke<PackPreparation>('prepare_pack_update',{retry:true});
      await refresh();acceptPreparation(prepared);
    } catch(error) {const message=String(error);showError(message);setPackPreparation({state:'failed',version:null,message,detail:null});}
  }
  async function run(operation:Operation) {
    setActive(true);setProgress(null);
    try {await invoke('run_operation',{operation});const next=await refresh();if((operation==='install'||operation==='forceReinstall')&&next.packUpdate.state==='offline')notify(next.packUpdate.message??'Pack updates unavailable. The installed version can be launched.','info');else if(operation!=='launch')showNotice(operation==='buildServer'?'Server files are ready. Open the server folder to start it.':operation==='signIn'?'Signed in. Your session will refresh automatically.':operation==='forceReinstall'?'Auram was freshly reinstalled.':'All set.');}
    catch(e){showError(String(e));}
    finally {setActive(false);setChallenge(null);const next=await refresh().catch(()=>null);if(next&&(operation==='install'||operation==='forceReinstall'))setPackPreparation(next.packUpdate);}
  }
  async function switchPackVersion(version:string|null) {
    setChoosePackVersion(false);
    setActive(true);
    setProgress(null);
    try {
      const prepared=await invoke<PackPreparation>('switch_client_version',{version});
      await refresh();
      acceptPreparation(prepared);
      showNotice(version?`Auram ${version} is installed and pinned.`:'Auram is following the latest pack version.');
    } catch(error) {
      showError(String(error));
      await refresh().catch(()=>{});
    } finally {
      setActive(false);
    }
  }
  async function action(name:string,args?:Record<string,unknown>) {try {await invoke(name,args);await refresh();return true;}catch(e){showError(String(e));return false;}}
  async function selectAccount(choice:AccountChoice) {
    setActive(true);
    try {return await action('select_account',{choice});}
    finally {setActive(false);}
  }
  async function save() {if(settings&&await action('save_settings',{settings}))showNotice('Settings saved.');}
  async function savePerformance(enabled:boolean) {
    setSavingPerformance(true);
    try {await action('save_game_performance',{enabled});}
    finally {setSavingPerformance(false);}
  }
  async function updateLauncher() {setUpdateStatus('Checking for launcher updates…');try {const message=await invoke<string>('update_launcher',{manual:true});setUpdateStatus(message);notify(message);}catch(e){setUpdateStatus(String(e));showError(String(e));}}
  const localServers=new Map(status?.localServers.map(server=>[server.id,server])??[]);
  const servers=status?.servers??[];
  const consoles=servers.filter(server=>server.target.kind==='local'&&(localServers.has(server.id)||serverActions[server.id]||serverErrors[server.id]||serverEula?.id===server.id));
  const consoleId=typeof tab==='object'?tab.serverId:null;
  const consoleServer=consoles.find(server=>server.id===consoleId);
  async function controlServer(id:string,command:LocalServerAction,acceptEulaFor?:string) {
    if(serverActions[id])return;
    if(command==='start'||command==='restart')setTab({serverId:id});
    setServerActions(previous=>({...previous,[id]:command}));
    setServerErrors(previous=>({...previous,[id]:undefined}));
    let eulaPrompt:ServerEulaPrompt|null=null;
    try {
      const result=await invoke<LocalServerOutcome>('manage_local_server',{id,action:command,acceptEulaFor});
      if(result?.status==='eulaRequired'&&(command==='start'||command==='restart')) {
        eulaPrompt={id,command,directory:result.directory};
      }
      if(command==='close')setTab(previous=>typeof previous==='object'&&previous.serverId===id?'server':previous);
    } catch(error) {
      const message=String(error);
      setServerErrors(previous=>({...previous,[id]:message}));
      if(command==='close'||command==='stop')showError(message);
    } finally {
      await refresh().catch(()=>{});
      setServerActions(previous=>({...previous,[id]:undefined}));
      if(eulaPrompt)setServerEula(eulaPrompt);
    }
  }
  function dismissServerEula() {
    if(!serverEula)return;
    const id=serverEula.id;
    if(!localServers.has(id))setTab(previous=>typeof previous==='object'&&previous.serverId===id?'server':previous);
    setServerEula(null);
  }
  function agreeToServerEula() {
    if(!serverEula)return;
    setServerEula(null);
    void controlServer(serverEula.id,serverEula.command,serverEula.directory);
  }
  const installed=!!status?.pack;
  const pinnedPack=status?.settings.packVersion;
  const running=!!status?.game.running;
  React.useLayoutEffect(()=>{
    if(running)setTab('log');
    else setTab(current=>current==='log'?'play':current);
  },[running]);
  const beforeInstall=status!==null&&!installed;
  const browseDuringStartup=beforeInstall&&preparingPack&&!active&&!running;
  function onLocationBusyChange(inProgress:boolean) {
    if(inProgress)setProgress(null);
    setActive(inProgress);
  }
  const memory=status?.memory;
  const playLabel = running ? 'Game running'
    : preparingPack ? 'Preparing Auram…'
    : packUpdateFailed ? (installed ? 'Retry pack update' : 'Retry startup')
    : !installed ? 'Install Auram' : 'Launch Auram';
  const playStatus = running ? 'Minecraft is running'
    : preparingPack ? (installed ? 'Checking for pack updates' : 'Checking installation')
    : packUpdateFailed ? (installed ? 'Pack update failed' : 'Startup failed')
    : installed ? (pinnedPack ? `Pinned to ${pinnedPack.name}` : 'Following latest') : 'Not installed';
  return <div className="shell" ref={shell}>
    <aside className="sidebar">
      <div className="brand"><img src={emblem} alt=""/><span>AURAM<span className="brand-label">LAUNCHER</span></span></div>
      <nav className="sidebar-nav" aria-label="Main navigation"><EdgeGlass direction="up"/>{([{id:'play',label:'Play',icon:Gamepad2},{id:'log',label:'Live log',icon:Terminal},{id:'server',label:'Servers',icon:Server},{id:'settings',label:'Settings',icon:Settings2}] as const).map(item=>{
        if(item.id==='log'&&!running)return null;
        const selected=tab===item.id||(item.id==='server'&&consoleId!==null);
        return <button key={item.id} className={`nav-item ${selected?'selected':''}`} aria-current={selected?'page':undefined} onClick={()=>setTab(item.id)}><item.icon size={17}/>{item.label}</button>;
      })}</nav>
      {consoles.length>0&&<nav className="sidebar-consoles" aria-label="Running servers">
        {consoles.map(server=><div key={server.id} className={`nav-console ${consoleId===server.id?'selected':''}`}>
          <button className="nav-console-open" aria-current={consoleId===server.id?'page':undefined} onClick={()=>setTab({serverId:server.id})} title={server.name}>
            <Terminal size={15}/><span>{server.name}</span>
          </button>
          <button className="nav-console-close" aria-label={`Stop and close ${server.name}`} title="Stop and close"
            disabled={!!serverActions[server.id]} onClick={()=>void controlServer(server.id,'close')}><X size={13}/></button>
        </div>)}
      </nav>}
      <div className="sidebar-bottom">
        <Button ref={reportTrigger} variant="ghost" size="sm" className="report-trigger" aria-haspopup="dialog"
          onClick={() => setReport('manual')}><MessageSquarePlus/>Report an issue</Button>
        {status && <SidebarAccount status={status} disabled={busy} onSelect={selectAccount} onSignIn={()=>void run('signIn')} onSignOut={()=>void run('signOut')}/>}</div>
    </aside>
    <div className={`workspace${consoleServer?' console-workspace':''}${busy?' is-working':''}`}>
      {running&&<GameLog key={status?.game.pid} visible={tab==='log'}/>}
      {tab!=='log'&&<main key={typeof tab==='string'?tab:'console'} className={consoleServer?'console-main':'view-scroll'} ref={consoleServer?undefined:bindScrollEdges}>
        <div className="view-content" data-view={typeof tab==='string'?tab:'console'}>
        {tab==='play'&&<>
          <section className="pack-panel" aria-labelledby="pack-title">
            <PackAtmosphere paused={running||benchmarking}/>
            <div className="pack-heading">
              <div className="pack-symbol"><img src={emblem} alt=""/></div>
              <span className="eyebrow">Minecraft 1.20.1 · Forge</span>
              <h1 id="pack-title">Auram</h1>
              <PackHeadline paused={running||benchmarking}/>
            </div>
            <div className="pack-footer">
              <Button size="lg" className="play-button" disabled={busy||running||(!status&&!packUpdateFailed)} onClick={()=>{if(packUpdateFailed)void retryPackUpdate();else void run(installed?'launch':'install');}}>
                {busy?<LoaderCircle className="motion-safe:animate-spin"/>:running?<Check/>:packUpdateFailed?<RefreshCw/>:!installed?<ArrowDownToLine/>:<Play fill="currentColor"/>}
                {playLabel}{!busy&&!running&&!packUpdateFailed&&<ArrowRight className="play-arrow"/>}
              </Button>
              <Benchmark disabled={busy||running||!status} progress={progress} onRunning={setBenchmarking}/>
              <div className="pack-state" role="status" data-error={packUpdateFailed||undefined}>
                {status?.pack&&<strong>{status.pack.name}</strong>}<span>{playStatus}</span>
              </div>
            </div>
            {beforeInstall&&<DataLocationSettings beforeInstall disabled={busy||running} allowPickerWhileBusy={browseDuringStartup}
              onBusyChange={onLocationBusyChange} onError={showError} onNotice={showNotice}/>}
            {status?.game.lastExit&&!running&&<p className="last-exit">{status.game.lastExit}</p>}
          </section>
          <section className="installation enter-section" aria-labelledby="installation-title">
            <h2 id="installation-title">Your installation</h2>
            <p>Pack updates and repair preserve your worlds.</p>
            <div className="installation-list">
              {!pinnedPack&&<Button variant="ghost" disabled={busy||running||!installed} onClick={()=>void run('install')}><RefreshCw/>Check pack updates</Button>}
              <Button ref={packVersionTrigger} variant="ghost" disabled={busy||running||!status} onClick={()=>setChoosePackVersion(true)}><History/>Change version</Button>
              <Button variant="ghost" onClick={()=>void action('open_folder',{folder:'client'})}><FolderOpen/>Open game folder</Button>
            </div>
            <Button ref={reinstallTrigger} className="reinstall-action" variant="ghost" disabled={busy||running} onClick={()=>setConfirmReinstall(true)}><Trash2/>Force reinstall</Button>
          </section>
        </>}
        {tab==='server'&&<ServerInstances servers={servers} targetVersion={status?.pack??null} busy={busy} clientRunning={running}
          localServers={localServers} serverActions={serverActions}
          onStart={id=>void controlServer(id,'start')} onConsole={id=>setTab({serverId:id})}
          refresh={refresh} onBusyChange={setActive} onError={showError} onNotice={showNotice}/>}
        {consoleServer&&<ServerConsole key={consoleServer.id} server={consoleServer} status={localServers.get(consoleServer.id)}
          pending={serverActions[consoleServer.id]} busy={busy} error={serverErrors[consoleServer.id]}
          onControl={command=>void controlServer(consoleServer.id,command)}
          onOpenFolder={()=>void action('open_server_instance',{id:consoleServer.id})}/>}
        {tab==='settings'&&<>
          <header className="page-heading view-header"><EdgeGlass/><h1>Settings</h1></header>
          <div className="settings-sections enter-sequence">
            <section className="settings-section settings-inline" aria-labelledby="appearance-title">
              <h2 id="appearance-title">Appearance</h2><AppearanceControl/>
            </section>
            <GameMemorySettings automaticMemory={memory??null} preferences={status?.settings.memory??null} disabled={busy}
              onSave={preferences=>action('save_memory_preferences',{preferences})}/>
            <section className="settings-section" aria-labelledby="performance-title">
              <div className="flex items-center justify-between gap-4">
                <h2 id="performance-title"><label htmlFor="game-performance">Game performance mode</label></h2>
                <Switch id="game-performance" checked={status?.settings.gamePerformance??true} disabled={!status||busy||savingPerformance}
                  onCheckedChange={enabled=>void savePerformance(enabled)} aria-describedby="performance-note"/>
              </div>
              <p id="performance-note" className="text-sm text-muted-foreground">Request Game Mode in full screen on Mac or higher game priority on Windows. Applies the next time you press Play.</p>
            </section>
            <DataLocationSettings disabled={busy||running} allowPickerWhileBusy={browseDuringStartup}
              onBusyChange={onLocationBusyChange} onError={showError} onNotice={showNotice}/>
            <section className="settings-section" aria-labelledby="diagnostics-title">
              <h2 id="diagnostics-title">Files & diagnostics</h2>
              <p className="text-sm text-muted-foreground">Repair checks managed files and downloads only what is missing or damaged.</p>
              <div className="flex flex-wrap gap-2">
                <Button variant="outline" onClick={()=>void action('open_folder',{folder:'data'})}><FolderOpen/>Open data folder</Button>
                <Button variant="outline" onClick={()=>void action('open_folder',{folder:'logs'})}>Open logs</Button>
                <Button variant="outline" disabled={busy||running||!installed} onClick={()=>void run('repair')}><RefreshCw/>Repair installation</Button>
              </div>
            </section>
            <section className="settings-section" aria-labelledby="updates-title">
              <h2 id="updates-title">Launcher updates</h2>
              <p className="text-sm text-muted-foreground">Build {status?.build??'…'} · Launcher updates install on startup.</p>
              <div><Button variant="outline" disabled={busy} onClick={()=>void updateLauncher()}><RefreshCw/>Check for launcher updates</Button></div>
              {updateStatus&&<p className="text-sm text-muted-foreground" role="status">{updateStatus}</p>}
            </section>
            <section className="settings-section" aria-labelledby="authentication-title">
              <h2 id="authentication-title">Advanced authentication</h2>
              <div><Button variant="outline" aria-expanded={advanced} onClick={()=>setAdvanced(!advanced)}>{advanced?'Hide options':'Show options'}</Button></div>
              {advanced&&<div className="space-y-4">
                <div className="space-y-2">
                  <Label htmlFor="client-id">Microsoft application ID</Label>
                  <Input id="client-id" value={settings?.microsoftClientId??''} onChange={event=>setSettings(current=>current?{...current,microsoftClientId:event.target.value}:current)} aria-describedby="client-id-note"/>
                  <p id="client-id-note" className="text-xs text-muted-foreground">Changing the application ID requires signing in again.</p>
                </div>
                <div className="space-y-2">
                  <div className="flex items-center justify-between gap-4">
                    <Label htmlFor="browser-login">Use a configured browser callback</Label>
                    <Switch id="browser-login" checked={settings?.browserLogin??false} onCheckedChange={browserLogin=>setSettings(current=>current?{...current,browserLogin}:current)} aria-describedby="browser-login-note"/>
                  </div>
                  <p id="browser-login-note" className="text-xs text-muted-foreground">Enable only if your application registration has a desktop callback. The Auram registration uses a sign-in code and renews the session automatically.</p>
                </div>
                <Button disabled={busy||!settings} onClick={()=>void save()}>Save authentication settings</Button>
              </div>}
            </section>
          </div>
        </>}
        </div>
      </main>}
      {busy&&<footer className="activity-bar"><EdgeGlass direction="up"/><JobProgressPanel progress={progress} onCancel={()=>void action('cancel_operation')}/></footer>}
    </div>
    {report && <React.Suspense fallback={null}><ReportDialog open={report !== 'closed'} bugRequest={typeof report === 'object' ? report : null}
      onOpenChange={open => { if (!open) { setReport('closed'); setStartupReady(true); } }} trigger={reportTrigger}/></React.Suspense>}
    <Notifications notifications={notifications} onRemove={remove}/>
    <Dialog open={choosePackVersion} onOpenChange={setChoosePackVersion}>
      <DialogContent className="sm:max-w-lg" returnFocusRef={packVersionTrigger}>
        <DialogHeader>
          <DialogTitle>Change client version</DialogTitle>
          <DialogDescription>Install a specific Auram build or follow the latest release.</DialogDescription>
        </DialogHeader>
        <PackVersionPicker installed={status?.pack?.name} pinned={pinnedPack?.name} followLabel="Follow latest"
          disabled={busy||running} onSelect={version=>void switchPackVersion(version)}/>
      </DialogContent>
    </Dialog>
    <Dialog open={serverEula!==null} onOpenChange={open=>{if(!open)dismissServerEula();}}>
      <DialogContent className="sm:max-w-lg">
        <DialogHeader>
          <DialogTitle>Accept the Minecraft EULA?</DialogTitle>
          <DialogDescription>
            Read the <a href="https://aka.ms/MinecraftEULA" onClick={event=>{
              event.preventDefault();
              void invoke('open_minecraft_eula').catch(error=>showError(String(error)));
            }}>Minecraft EULA</a>. Click Agree to accept it for {servers.find(server=>server.id===serverEula?.id)?.name??'this server'} and continue startup.
          </DialogDescription>
        </DialogHeader>
        <DialogFooter>
          <Button variant="outline" onClick={dismissServerEula}>Cancel</Button>
          <Button onClick={agreeToServerEula}>Agree</Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
    <ForceReinstallDialog open={confirmReinstall} onOpenChange={setConfirmReinstall} returnFocusRef={reinstallTrigger} clientPath={status?.clientPath} busy={busy||running} onConfirm={()=>{setConfirmReinstall(false);void run('forceReinstall');}}/>
    <Dialog open={challenge!==null} onOpenChange={open=>{if(!open){setChallenge(null);void invoke('cancel_operation');}}}>
      <DialogContent className="sm:max-w-md"><DialogHeader><DialogTitle>Sign in with Microsoft</DialogTitle><DialogDescription>Copy your code, then enter it on Microsoft’s sign-in page. Auram will remember your session securely.</DialogDescription></DialogHeader>
      <div className="rounded-lg bg-muted p-6 text-center"><code className="select-all text-3xl font-medium tracking-[.2em]">{challenge?.code}</code></div>
      <p className="text-xs text-muted-foreground">The button copies this code and opens your browser in one action. Complete sign-in there, then return to Auram.</p>
      <DialogFooter><Button variant="ghost" onClick={()=>{setChallenge(null);void invoke('cancel_operation');}}>Cancel</Button><Button onClick={async()=>{try{await invoke('copy_code_and_open');setCodeCopied(true);}catch(e){showError(String(e));}}}>{codeCopied?<Check/>:<ArrowRight/>}{codeCopied?'Copy Code again':'Copy Code'}</Button></DialogFooter>
      </DialogContent>
    </Dialog>
  </div>;
}
initializeNativeAppearance();
createRoot(document.getElementById('root')!).render(<React.StrictMode><App/></React.StrictMode>);
