(() => {
  let preference;
  try { preference = localStorage.getItem('auram.appearance'); } catch {}
  const root = document.documentElement;
  const os = matchMedia('(prefers-color-scheme: dark)');
  function sync() {
    root.classList.toggle('dark', root.dataset.appearance === 'dark' || (root.dataset.appearance !== 'light' && os.matches));
  }
  root.dataset.appearance = preference === 'dark' || preference === 'light' ? preference : 'system';
  sync();
  os.addEventListener('change', sync);
  new MutationObserver(sync).observe(root, { attributes: true, attributeFilter: ['data-appearance'] });
})();
