import React from 'react';
import {invoke} from '@tauri-apps/api/core';
import {FolderOpen,RefreshCw,Undo2} from 'lucide-react';
import {Button} from './ui/button';
import {Dialog,DialogContent,DialogDescription,DialogFooter,DialogHeader,DialogTitle} from './ui/dialog';

type Location={currentPath:string;defaultPath:string;folderName:string;isDefault:boolean;pendingPath:string|null;cleanupPending:boolean;unavailable:string|null;notice:string|null;applicationPath:string;platform:'windows'|'macos'};
type Change={kind:'move';parentDirectory:string}|{kind:'reset'|'retry'|'cancel'|'resetUnavailable'};
type Choice={parentDirectory:string;dataDirectory:string};
type Props={disabled:boolean;beforeInstall?:boolean;allowPickerWhileBusy?:boolean;onBusyChange:(busy:boolean)=>void;onError:(message:string)=>void;onNotice:(message:string)=>void};
export function DataLocationSettings({disabled,beforeInstall=false,allowPickerWhileBusy=false,onBusyChange,onError,onNotice}:Props) {
  const [location,setLocation]=React.useState<Location|null>(null);
  const [failure,setFailure]=React.useState<string|null>(null);
  const [choosing,setChoosing]=React.useState(false);
  const [confirmation,setConfirmation]=React.useState<{change:Change;destination:string}|null>(null);
  const confirmationTrigger=React.useRef<HTMLButtonElement>(null);
  const refresh=React.useCallback(async()=>{try {setLocation(await invoke<Location>('get_data_location'));setFailure(null);}catch(error){setFailure(String(error));}},[]);
  React.useEffect(()=>{void refresh();},[refresh]);
  function requestConfirmation(trigger:HTMLButtonElement,change:Change,destination:string) {
    confirmationTrigger.current=trigger;
    setConfirmation({change,destination});
  }
  async function choose(trigger:HTMLButtonElement) {
    setChoosing(true);
    try {const selected=await invoke<Choice|null>('choose_data_directory');if(selected)requestConfirmation(trigger,{kind:'move',parentDirectory:selected.parentDirectory},selected.dataDirectory);}
    catch(error){onError(String(error));}finally{setChoosing(false);}
  }
  async function apply(change:Change) {
    setConfirmation(null);onBusyChange(true);
    try {const message=await invoke<string|null>('change_data_location',{change});if(message)onNotice(message);await refresh();}
    catch(error){onError(String(error));await refresh();}finally{onBusyChange(false);}
  }
  const locked=disabled||choosing||!location;
  const pickerLocked=choosing||!location||(disabled&&!allowPickerWhileBusy);
  let title = 'Move launcher data?';
  let description = 'Close any Minecraft servers or other programs using these files. Auram will copy and verify your data, remove unchanged originals, and restart.';
  let confirmLabel = 'Move & restart';
  if (confirmation?.change.kind === 'resetUnavailable') {
    title = 'Use the default data folder?';
    description = 'The unavailable drive’s files will be left in place. Auram will restart using the default folder.';
    confirmLabel = 'Reset & restart';
  } else if (location?.cleanupPending) {
    title = 'Finish moving data?';
    description = 'Finish removing unchanged original copies. Changed files stay in their old location.';
    confirmLabel = 'Finish move';
  } else if (beforeInstall && confirmation?.change.kind === 'move') {
    title = 'Use this installation location?';
    description = 'Auram will move any existing launcher files and restart. The pack will install here when you click Install Auram.';
    confirmLabel = 'Use folder & restart';
  }
  const folder = <div className="min-w-0">
    <p className="text-xs text-muted-foreground">
      {beforeInstall ? 'Installation location' : `Data folder${location?.isDefault ? ' · Default' : ''}`}
    </p>
    <code className="mt-1 block break-all text-xs">{location?.currentPath ?? 'Loading location…'}</code>
  </div>;
  const actions = <div className="flex flex-wrap gap-2">
    <Button
      variant="outline"
      size={beforeInstall ? 'sm' : 'default'}
      disabled={pickerLocked || !!location?.unavailable || !!location?.pendingPath}
      onClick={event => void choose(event.currentTarget)}
    ><FolderOpen/>{choosing ? 'Choosing…' : 'Choose directory'}</Button>
    {(!beforeInstall || (location && !location.isDefault)) &&
      <Button
        variant="ghost"
        size={beforeInstall ? 'sm' : 'default'}
        disabled={locked || !!location?.isDefault || !!location?.pendingPath}
        onClick={event => location && requestConfirmation(event.currentTarget,{kind:location.unavailable?'resetUnavailable':'reset'},location.defaultPath)}
      ><Undo2/>Reset to default</Button>}
  </div>;
  const pendingPath = location?.pendingPath;
  const feedback = <>
    {failure && <p className="text-xs text-destructive" role="alert">
      {failure} <button className="underline" onClick={() => void refresh()}>Retry</button>
    </p>}
    {location?.unavailable && <p className="text-xs text-muted-foreground" role="alert">{location.unavailable}</p>}
    {location?.notice && <p className="text-xs text-muted-foreground" role="status">{location.notice}</p>}
    {pendingPath && <div className="space-y-2 pt-3">
      <p className="text-xs text-muted-foreground">
        {location?.cleanupPending ? 'The new location is active. Finish removing the verified original copies.' : 'An interrupted data move is ready to retry.'}
      </p>
      <code className="block break-all text-xs">{pendingPath}</code>
      <div className="flex flex-wrap gap-2">
        <Button variant="outline" disabled={locked} onClick={event => requestConfirmation(event.currentTarget,{kind:'retry'},pendingPath)}>
          <RefreshCw/>{location?.cleanupPending ? 'Finish move' : 'Retry move'}
        </Button>
        {!location?.cleanupPending && <Button variant="ghost" disabled={locked} onClick={() => void apply({kind:'cancel'})}>
          Cancel unfinished move
        </Button>}
      </div>
    </div>}
  </>;
  return <>
    {beforeInstall ? <div className="space-y-3 py-3">
      <div className="flex flex-wrap items-center justify-between gap-3">
        {folder}
        {actions}
      </div>
      {feedback}
    </div> : <section className="settings-section" aria-labelledby="storage-title">
      <h2 id="storage-title">Storage</h2>
      <div className="space-y-3">
        {folder}
        <p className="text-xs text-muted-foreground">
          Auram stores client files, worlds, server files, settings, and logs in <code>{location?.folderName ?? 'AuramLauncher'}</code> inside the directory you choose.
        </p>
        {actions}
        {feedback}
        <div className="pt-3">
          <p className="text-xs text-muted-foreground">Application folder</p>
          <code className="mt-1 block break-all text-xs">{location?.applicationPath ?? '…'}</code>
          <p className="mt-2 text-xs text-muted-foreground">
            {location?.platform === 'windows' ? 'Choose where the app lives in the Windows installer.' : 'Move Auram.app to another folder in Finder.'} The app and its data can be on different drives.
          </p>
        </div>
      </div>
    </section>}
    <Dialog open={confirmation !== null} onOpenChange={open => { if (!open) setConfirmation(null); }}>
      <DialogContent className="sm:max-w-lg" returnFocusRef={confirmationTrigger}>
        <DialogHeader>
          <DialogTitle>{title}</DialogTitle>
          <DialogDescription>{description}</DialogDescription>
        </DialogHeader>
        <div className="space-y-3 text-xs">
          <div>
            <p className="text-muted-foreground">From</p>
            <code className="block break-all mt-1">{location?.currentPath}</code>
          </div>
          <div>
            <p className="text-muted-foreground">To</p>
            <code className="block break-all mt-1">{confirmation?.destination}</code>
          </div>
        </div>
        {disabled && allowPickerWhileBusy && <p className="text-xs text-muted-foreground" role="status">
          Wait for startup checks to finish before applying the change.
        </p>}
        <DialogFooter>
          <Button variant="ghost" onClick={() => setConfirmation(null)}>Cancel</Button>
          <Button disabled={disabled} onClick={() => { if (confirmation) void apply(confirmation.change); }}>
            {confirmLabel}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  </>;
}
