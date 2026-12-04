import React from 'react';
import { setTheme } from '@tauri-apps/api/app';

const options = ['system', 'light', 'dark'] as const;
type Appearance = typeof options[number];

function currentAppearance(): Appearance {
  const preference = document.documentElement.dataset.appearance;
  return preference === 'light' || preference === 'dark' ? preference : 'system';
}

function syncNativeTheme(preference: Appearance) {
  void setTheme(preference === 'system' ? null : preference).catch(error => {
    console.warn('Could not apply the native window theme.', error);
  });
}

export function initializeNativeAppearance() {
  syncNativeTheme(currentAppearance());
}

export function AppearanceControl() {
  const [appearance, setAppearance] = React.useState(currentAppearance);
  function select(preference: Appearance) {
    document.documentElement.dataset.appearance = preference;
    setAppearance(preference);
    try { localStorage.setItem('auram.appearance', preference); } catch {}
    syncNativeTheme(preference);
  }
  return <fieldset className="appearance-options">
    <legend className="sr-only">Color theme</legend>
    {options.map(option => <label key={option}>
      <input type="radio" name="appearance" value={option} checked={appearance === option} onChange={() => select(option)}/>
      <span>{option}</span>
    </label>)}
  </fieldset>;
}
