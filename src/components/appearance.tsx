import React from 'react';

const options = ['system', 'light', 'dark'] as const;
type Appearance = typeof options[number];

function currentAppearance(): Appearance {
  const preference = document.documentElement.dataset.appearance;
  return preference === 'light' || preference === 'dark' ? preference : 'system';
}

export function AppearanceControl() {
  const [appearance, setAppearance] = React.useState(currentAppearance);
  function select(preference: Appearance) {
    document.documentElement.dataset.appearance = preference;
    setAppearance(preference);
    try { localStorage.setItem('auram.appearance', preference); } catch {}
  }
  return <fieldset className="appearance-options">
    <legend className="sr-only">Color theme</legend>
    {options.map(option => <label key={option}>
      <input type="radio" name="appearance" value={option} checked={appearance === option} onChange={() => select(option)}/>
      <span>{option}</span>
    </label>)}
  </fieldset>;
}
