(() => {
  const record = payload => window.__TAURI_INTERNALS__.invoke('plugin:event|emit', {event:'bench-qa', payload});
  let step = 'open';
  let last = '';
  const advance = () => {
    const dialog = document.querySelector('.bench-dialog');
    const click = (selector, next) => {
      const button = document.querySelector(`${selector}:not(:disabled)`);
      if (!button) return;
      step = next;
      void record(`click:${button.innerText}`);
      button.click();
    };
    const failure = dialog?.querySelector('[role="alert"]');
    if (failure) {
      step = 'finished';
      observer.disconnect();
      void record(`failed:${failure.innerText}`);
    } else if (step === 'open') click('.benchmark-trigger', 'start');
    else if (step === 'start') click('[data-bench-start]', 'running');
    else if (step === 'running' && dialog?.querySelector('progress')) step = 'measure';
    else if (step === 'measure') {
      const stage = dialog?.querySelector('[role="status"]')?.innerText;
      if (stage && stage !== last) { last = stage; void record(`stage:${stage}`); }
      const results = dialog?.querySelector('[data-bench-results]');
      if (results) {
        void record(`results:${results.innerText}`);
        click('[data-bench-export]', 'export');
      }
    } else if (step === 'export' && dialog?.querySelector('[data-bench-saved]')) {
      observer.disconnect();
      void record(`exported:${dialog.querySelector('[data-bench-saved]').innerText}`);
    }
  };
  const observer = new MutationObserver(advance);
  observer.observe(document.body, {subtree:true,childList:true,attributes:true,characterData:true});
  advance();
})();
