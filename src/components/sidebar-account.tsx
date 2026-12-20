import React from 'react';
import { ChevronsUpDown, LogIn, LogOut, Pencil, RefreshCw, TriangleAlert, UserRound, WifiOff } from 'lucide-react';
import { DropdownMenu } from 'radix-ui';
import { Button } from '@/components/ui/button';
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog';
import { Input } from '@/components/ui/input';
import { Label } from '@/components/ui/label';

export type AccountChoice = {kind:'offline'; name:string} | {kind:'microsoft'};
export type AccountSettings = {offlineName:string; useOffline:boolean};

type SidebarAccountProps = {
  status:{account:{name:string}|null; accountError:string|null; settings:AccountSettings};
  disabled:boolean;
  onSelect:(choice:AccountChoice)=>Promise<boolean>;
  onSignIn:()=>void;
  onSignOut:()=>void;
};

export function SidebarAccount({status,disabled,onSelect,onSignIn,onSignOut}:SidebarAccountProps) {
  const {account, accountError, settings} = status;
  const offline = settings.useOffline || (!account && !accountError);
  const name = offline ? settings.offlineName : account?.name ?? 'Account unavailable';
  const trigger = React.useRef<HTMLButtonElement>(null);
  const [editing, setEditing] = React.useState(false);
  const [draft, setDraft] = React.useState('');
  const valid = /^[A-Za-z0-9_]{3,16}$/.test(draft.trim());

  function editOffline() {
    setDraft(settings.offlineName);
    setEditing(true);
  }

  async function save(event:React.FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (valid && !disabled && await onSelect({kind:'offline', name:draft.trim()})) setEditing(false);
  }

  return <div className="sidebar-account-area">
    <DropdownMenu.Root>
      <DropdownMenu.Trigger asChild>
        <Button ref={trigger} variant="ghost" className="sidebar-account" disabled={disabled}
          aria-label={`Account menu for ${name}${offline ? ' (offline)' : ''}`} title={offline ? `${name} · Offline mode` : name}>
          <span className="account-avatar" aria-hidden="true">{offline ? <TriangleAlert className="offline-warning"/> : <UserRound/>}</span>
          <span className="sidebar-account-label">
            <span className="sidebar-account-name">{name}</span>
            {offline && <span className="sidebar-account-mode">Offline</span>}
          </span>
          <ChevronsUpDown size={14} className="sidebar-account-chevron"/>
        </Button>
      </DropdownMenu.Trigger>
      <DropdownMenu.Portal>
        <DropdownMenu.Content className="account-menu" side="top" align="start" sideOffset={8} collisionPadding={12} aria-label="Account actions"
          onCloseAutoFocus={event => { if (editing) event.preventDefault(); }}>
          {offline && account && <DropdownMenu.Item className="account-menu-item" disabled={disabled} onSelect={()=>void onSelect({kind:'microsoft'})}>
            <UserRound size={15}/>Switch to {account.name}
          </DropdownMenu.Item>}
          {!account && <DropdownMenu.Item className="account-menu-item" disabled={disabled} onSelect={onSignIn}>
            <LogIn size={15}/>Sign in to Microsoft
          </DropdownMenu.Item>}
          <DropdownMenu.Item className="account-menu-item" disabled={disabled} onSelect={editOffline}>
            {offline ? <><Pencil size={15}/>Edit offline username</> : <><WifiOff size={15}/>Switch to offline mode</>}
          </DropdownMenu.Item>
          {!offline && account && <>
            <DropdownMenu.Item className="account-menu-item" disabled={disabled} onSelect={onSignIn}><RefreshCw size={15}/>Change account</DropdownMenu.Item>
            <DropdownMenu.Item className="account-menu-item" disabled={disabled} onSelect={onSignOut}><LogOut size={15}/>Sign out</DropdownMenu.Item>
          </>}
        </DropdownMenu.Content>
      </DropdownMenu.Portal>
    </DropdownMenu.Root>
    <Dialog open={editing} onOpenChange={setEditing}>
      <DialogContent returnFocusRef={trigger}>
        <DialogHeader>
          <DialogTitle>Offline account</DialogTitle>
          <DialogDescription>Play without signing in. Servers that verify Microsoft accounts won’t let you join.</DialogDescription>
        </DialogHeader>
        <form className="grid gap-5" onSubmit={save}>
          <div className="grid gap-2">
            <Label htmlFor="offline-name">Username</Label>
            <Input id="offline-name" value={draft} onChange={event=>setDraft(event.target.value)} autoComplete="off" spellCheck={false}
              autoCapitalize="none" aria-invalid={!valid} aria-describedby="offline-name-hint"/>
            <p id="offline-name-hint" className={`text-xs ${valid ? 'text-muted-foreground' : 'text-destructive'}`}>Use 3–16 letters (A–Z), numbers or underscores.</p>
          </div>
          <DialogFooter>
            <Button type="button" variant="outline" onClick={()=>setEditing(false)}>Cancel</Button>
            <Button type="submit" disabled={disabled || !valid}>{offline ? 'Save username' : 'Use offline account'}</Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  </div>;
}
