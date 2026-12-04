import { useSyncExternalStore } from 'react';

const preference = '(prefers-reduced-motion: reduce)';

function subscribe(notify: () => void) {
  const media = window.matchMedia(preference);
  media.addEventListener('change', notify);
  return () => media.removeEventListener('change', notify);
}

function currentPreference() {
  return window.matchMedia(preference).matches;
}

export function useReducedMotion() {
  return useSyncExternalStore(subscribe, currentPreference);
}
