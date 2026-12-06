'use strict';
// Installing the analysis engine from inside the application: what is missing, a button to
// install it, live progress, and what to do when a step fails.

const setupState = { timer: null, last: null, finished: false };

function setupShow(visible) {
  $('setup').hidden = !visible;
  if (visible) { $('result').hidden = true; $('progress').hidden = true; }
  refresh();
}

function setupRender(s) {
  setupState.last = s;
  const running = s.state === 'running', needs = s.needs || {};
  const list = $('setupNeeds'); list.textContent = '';
  if (!running && s.state !== 'done') {
    ['python', 'ffmpeg', 'engine', 'soundfonts'].filter(k => needs[k]).forEach(k => {
      const li = document.createElement('li'); li.textContent = t('setup.need.' + k); list.append(li);
    });
  }
  const nothing = !running && s.state !== 'failed' && !Object.values(needs).some(Boolean);
  $('setupConsentField').hidden = running || nothing || !/Win/i.test(navigator.platform) || !(needs.python || needs.ffmpeg);
  $('setupBar').hidden = !running;
  $('setupFill').style.transform = `scaleX(${Math.min(1, Math.max(0.02, s.fraction || 0))})`;
  // percentage, then what has been downloaded out of the whole
  const measured = running && s.bytes_total > 0, bytes = $('setupBytes');
  bytes.hidden = !measured;
  if (measured) {
    const size = n => n >= 1e9 ? t('unit.gb', { n: I18N.number(Math.round(n / 1e8) / 10) }) : t('unit.mb', { n: I18N.number(Math.round(n / 1e6)) });
    const detail = document.createElement('span');
    detail.textContent = t('setup.bytes', { done: size(s.bytes_done), total: size(s.bytes_total) });
    bytes.replaceChildren(I18N.percent(Math.floor(s.fraction * 100) / 100), detail);
  }
  $('setupStep').textContent = running ? t('setup.step.' + s.step)
    : s.state === 'done' ? t('setup.done') : nothing ? t('setup.upToDate') : '';
  const torch = s.chosen_torch === 'cuda' ? t('setup.torch.cuda') : s.chosen_torch === 'cpu' ? t('setup.torch.cpu') : '';
  $('setupDetail').textContent = running ? (s.detail || '') : (s.state === 'done' ? torch : '');
  const warn = $('setupWarnings'); warn.textContent = '';
  const warnings = (s.warnings || []).map(w => typeof w === 'string' ? { code: w, params: {} } : w);
  warnings.forEach(w => {
    const p = document.createElement('p');
    p.textContent = t('warning.' + w.code, { ...w.params, step: w.params && w.params.step ? t('setup.step.' + w.params.step).replace(/…$/, '') : '' });
    warn.append(p);
  });
  warn.hidden = !warnings.length;
  const err = $('setupError');
  err.hidden = s.state !== 'failed' || !s.error;
  if (!err.hidden) {
    const params = { ...(s.error.params || {}) };
    if (params.step) params.step = t('setup.step.' + params.step).replace(/…$/, '');
    err.textContent = t('error.' + s.error.code, params);
  }
  $('setupStart').hidden = running || nothing || s.state === 'done';
  $('setupStart').textContent = t(s.state === 'failed' ? 'setup.retry' : 'setup.start');
  $('setupCancel').hidden = !running;
  $('setupLater').hidden = running;
  $('setupLater').textContent = t(s.state === 'done' || nothing ? 'setup.close' : 'setup.later');
}

async function setupPoll() {
  clearTimeout(setupState.timer);
  let s;
  try { s = await call('/api/setup'); } catch (e) { setupShow(false); return; }
  setupRender(s);
  if (s.state === 'running') { setupState.timer = setTimeout(setupPoll, 1000); return; }
  if (s.state === 'done' && !setupState.finished) {
    setupState.finished = true;
    try { state.info = await call('/api/info'); } catch (e) {}
    $('systemError').hidden = !!(state.info && state.info.ffmpeg);
    refresh();
  }
}

async function openSetup() {
  setupState.finished = false;
  setupShow(true);
  await setupPoll();
}

$('setupStart').addEventListener('click', async () => {
  $('setupStart').disabled = true;
  try {
    await call('/api/setup', { method: 'POST', headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ consent_winget: !$('setupConsentField').hidden && $('setupConsent').checked, torch: 'auto' }) });
  } catch (e) { if (e.status !== 409) { $('setupError').hidden = false; put($('setupError'), reason(e)); return; } }
  finally { $('setupStart').disabled = false; }
  setupState.finished = false;
  setupPoll();
});
$('setupCancel').addEventListener('click', async () => {
  try { await call('/api/setup/cancel', { method: 'POST' }); } catch (e) {}
  setupPoll();
});
$('setupLater').addEventListener('click', () => { clearTimeout(setupState.timer); setupShow(false); });
$('openSetup').addEventListener('click', () => { $('helpDialog').close(); openSetup(); });
I18N.onChange(() => { if (setupState.last && !$('setup').hidden) setupRender(setupState.last); });
