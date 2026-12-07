'use strict';
// Mise à jour de Guitab depuis l'application : au démarrage, le serveur demande à GitHub la dernière version
// publiée ; s'il y en a une plus récente, un bouton apparaît dans la barre du haut. La fenêtre télécharge et
// installe la version, puis redémarre Guitab. Les tablatures et les réglages ne sont pas touchés.

const updateState = { status: null, phase: 'idle', error: null };

function updateRender() {
  const s = updateState.status || {}, phase = updateState.phase, idle = phase === 'idle';
  const pending = !!(s.available || s.installed);
  const manual = !!s.available && !s.can_install && !s.installed;
  put($('updateText'), phase === 'checking' ? M('update.checking')
    : phase === 'installing' ? M('update.installing')
    : phase === 'restarting' ? M('update.restarting')
    : s.installed ? M('update.installed', { latest: s.installed })
    : s.available ? M('update.available', { latest: s.latest, current: s.current })
    : s.latest ? M('update.none', { version: s.current })
    : M('update.offline'));
  $('updateManual').hidden = !idle || !manual;
  $('updateError').hidden = !updateState.error;
  if (updateState.error) put($('updateError'), updateState.error);
  $('updateInstall').hidden = !idle || !s.available || manual || !!s.installed;
  $('updateRestart').hidden = !idle || !s.installed;
  const page = $('updatePage');
  page.hidden = !idle || !pending;
  page.href = s.page || '#';
  page.classList.toggle('primary', manual);
  put(page, M(manual ? 'update.download' : 'update.notes'));
  $('updateLater').disabled = phase === 'installing' || phase === 'restarting';
  put($('updateLater'), M(pending ? 'update.later' : 'common.close'));
  $('updateBadge').hidden = !pending;
}

// Sans bruit au démarrage (hors ligne, on ne dit rien) ; à la demande, la réponse s'affiche dans la fenêtre.
async function updateCheck(fresh) {
  try { updateState.status = await call('/api/update' + (fresh ? '?fresh=1' : '')); }
  catch (e) { if (fresh) updateState.error = reason(e); }
  updateRender();
}
function updateShow() {
  updateState.error = null;
  updateRender();
  if ($('helpDialog').open) $('helpDialog').close();
  if (!$('updateDialog').open) $('updateDialog').showModal();
}
async function updateAsk() {
  updateState.phase = 'checking';
  updateShow();
  await updateCheck(true);
  updateState.phase = 'idle';
  updateRender();
}
async function updateInstall() {
  updateState.error = null; updateState.phase = 'installing'; updateRender();
  try {
    const done = await call('/api/update/install', { method: 'POST' });
    updateState.status = { ...updateState.status, installed: done.installed };
  } catch (e) { updateState.error = reason(e); }
  updateState.phase = 'idle'; updateRender();
}
// Le nouveau programme reprend le port de l'ancien : la page attend qu'il réponde, puis se recharge.
async function updateRestart() {
  const wanted = updateState.status.installed;
  updateState.error = null; updateState.phase = 'restarting'; updateRender();
  try { await call('/api/update/restart', { method: 'POST' }); }
  catch (e) { updateState.error = reason(e); updateState.phase = 'idle'; updateRender(); return; }
  const until = Date.now() + 60000;
  const poll = async () => {
    try {
      const info = await (await fetch('/api/info', { cache: 'no-store' })).json();
      if (info.version === wanted) { location.reload(); return; }
    } catch (e) {}
    if (Date.now() < until) { setTimeout(poll, 500); return; }
    updateState.phase = 'idle'; updateState.error = M('error.update_failed'); updateRender();
  };
  setTimeout(poll, 800);
}

$('updateBadge').addEventListener('click', updateShow);
$('openUpdate').addEventListener('click', updateAsk);
$('updateInstall').addEventListener('click', updateInstall);
$('updateRestart').addEventListener('click', updateRestart);
$('updateLater').addEventListener('click', () => $('updateDialog').close());
// pas de fermeture au clavier pendant qu'on remplace les fichiers
$('updateDialog').addEventListener('cancel', ev => { if ($('updateLater').disabled) ev.preventDefault(); });
