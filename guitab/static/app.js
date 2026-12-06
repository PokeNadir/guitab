'use strict';
const $ = id => document.getElementById(id);
const BUILD_KEYS = ['mode', 'level', 'tuning', 'capo', 'meter', 'tempo', 'grid', 'octave', 'separate', 'source', 'tracks', 'percussion'];
const SELECTS = ['tuning', 'capo', 'meter', 'tempo', 'grid', 'octave', 'source'];
const LEVELS = ['debutant', 'intermediaire', 'avance'];
const STORE = 'guitab.reglages', STORE_JOB = 'guitab.transcription';

const state = { jobId: null, result: null, params: null, canReanalyze: false, busy: false,
                info: null, defaults: null, capoTouched: false, pollToken: 0,
                tracks: '' };          // instruments gardés (noms séparés par « | ») ; vide = tous
let api = null;

const fileInput = $('file'), urlInput = $('url'), go = $('go');
const radio = name => document.querySelector(`input[name=${name}]:checked`).value;
const setRadio = (name, value) => {
  const el = document.querySelector(`input[name=${name}][value="${value}"]`);
  if (el) el.checked = true;
};

// ------------------------------------------------------------------ réglages

function getOptions() {
  const o = { mode: radio('mode'), level: radio('level'), separate: $('separate').checked, percussion: $('percussion').checked };
  SELECTS.forEach(k => o[k] = $(k).value);
  o.tracks = state.tracks;
  return o;
}
function setOptions(o) {
  if (!o) return;
  if (o.mode) setRadio('mode', o.mode);
  if (o.level) setRadio('level', o.level);
  SELECTS.forEach(k => { if (o[k] != null && [...$(k).options].some(x => x.value === String(o[k]))) $(k).value = String(o[k]); });
  if (typeof o.separate === 'boolean') $('separate').checked = o.separate;
  if (typeof o.tracks === 'string') state.tracks = o.tracks;
  if (typeof o.percussion === 'boolean') $('percussion').checked = o.percussion;
  refresh();
}
function getParams() {
  return { sensitivity: $('sensitivity').value, start: $('start').value.trim(), end: $('end').value.trim() };
}
function setParams(p) {
  if (!p) return;
  const clock = s => (s == null || s === '') ? '' : `${Math.floor(s / 60)}:${String(Math.round(s % 60)).padStart(2, '0')}`;
  if (p.sensitivity != null) $('sensitivity').value = p.sensitivity;
  $('start').value = typeof p.start === 'number' ? clock(p.start) : (p.start || '');
  $('end').value = typeof p.end === 'number' ? clock(p.end) : (p.end || '');
  $('sensOut').textContent = Math.round($('sensitivity').value * 100) + ' %';
}
function seconds(text) {
  if (!text) return null;
  const parts = text.replace(',', '.').split(':').map(Number);
  if (parts.some(Number.isNaN)) return NaN;
  return parts.reduce((acc, p) => acc * 60 + p, 0);
}
function paramsChanged() {
  if (!state.params) return false;
  const now = getParams(), old = state.params;
  const same = (a, b) => (seconds(a) || 0) === (typeof b === 'number' ? b : (seconds(b) || 0));
  return Math.abs(now.sensitivity - old.sensitivity) > 0.001 || !same(now.start, old.start) || !same(now.end, old.end);
}
function remember() {
  // les choix d'instruments sont propres à un morceau : ils ne sont pas repris pour le suivant
  try { localStorage.setItem(STORE, JSON.stringify({ options: { ...getOptions(), source: 'auto', tracks: '' }, sensitivity: $('sensitivity').value })); } catch (e) {}
}

function refresh() {
  // en mode automatique, les réglages affichés suivent le type réellement choisi pour ce morceau
  const mode = radio('mode') === 'auto' ? (state.result && state.result.mode_used) || 'fingerstyle' : radio('mode');
  const hasSource = !!(fileInput.files[0] || urlInput.value.trim());
  const sep = state.info ? state.info.separation : true;
  $('octaveField').hidden = mode !== 'fingerstyle';
  const res = state.result, ensemble = !res || res.source === 'ensemble';
  $('separateField').hidden = mode !== 'fidele' || !sep || !ensemble || !!state.tracks;
  $('sourceNote').hidden = !res;
  $('percussionField').hidden = !(res && res.source === 'guitare' && res.has_percussion && mode === 'fidele');
  document.querySelectorAll('input[data-ask]').forEach(r => { r.checked = r.value === $('source').value; });
  $('autoNote').textContent = state.result && state.result.options.mode === 'auto'
    ? `Choisi pour ce morceau : ${state.result.mode_used === 'fidele' ? 'notes exactes (guitare seule)' : 'arrangement pour une guitare'}. Vous pouvez imposer l'autre type ci-dessus.`
    : 'Guitab choisit selon le morceau : notes exactes pour une guitare seule, arrangement pour tout le reste.';
  $('tracksField').hidden = !(res && res.source === 'ensemble' && res.instruments && res.instruments.length > 1);
  go.disabled = !hasSource || state.busy;
  $('goHint').hidden = hasSource || state.busy;
  $('goHint').textContent = state.result
    ? 'Pour un autre morceau, ouvrez un fichier ou collez un lien.'
    : 'Choisissez d\'abord un fichier ou collez un lien.';
  $('reanalyze').hidden = !(state.result && state.canReanalyze && !state.busy);
  $('welcome').hidden = state.busy || !$('result').hidden;
  $('scorebar').hidden = $('result').hidden;
  document.body.classList.toggle('has-score', !$('result').hidden);
}

// ------------------------------------------------------------------ choix du morceau

const DROP_TITLE = 'Déposez un morceau ici', DROP_HINT = 'Fichier audio ou vidéo : MP3, WAV, FLAC, M4A, MP4, MKV, MOV…';
function showFile() {
  const f = fileInput.files[0];
  if (!f) { resetDrop(); return refresh(); }
  $('drop').classList.add('chosen');
  $('dropTitle').textContent = f.name;
  $('dropHint').textContent = (f.size / 1048576).toFixed(1) + ' Mo. Cliquez sur « Créer la tablature », ou ici pour changer de fichier.';
  $('fileName').textContent = f.name;
  urlInput.value = '';
  if (state.result) $('source').value = 'auto';      // nouveau morceau : on ne garde pas le choix du précédent
  refresh();
}
function resetDrop() {
  $('drop').classList.remove('chosen');
  $('dropTitle').textContent = DROP_TITLE;
  $('dropHint').textContent = DROP_HINT;
  $('fileName').textContent = 'Ouvrir un fichier';
}
fileInput.addEventListener('change', showFile);
// dépôt d'un fichier (ou d'un lien) n'importe où dans la fenêtre
let dragDepth = 0;
const hasFiles = ev => ev.dataTransfer && [...ev.dataTransfer.types].some(t => t === 'Files' || t === 'text/uri-list' || t === 'text/plain');
window.addEventListener('dragenter', ev => { if (!hasFiles(ev)) return; ev.preventDefault(); dragDepth++; $('dragveil').hidden = false; });
window.addEventListener('dragleave', () => { dragDepth = Math.max(0, dragDepth - 1); if (!dragDepth) $('dragveil').hidden = true; });
window.addEventListener('dragover', ev => ev.preventDefault());   // ne pas ouvrir le fichier à la place de la page
window.addEventListener('drop', ev => {
  ev.preventDefault();
  dragDepth = 0; $('dragveil').hidden = true;
  if (state.busy) return;
  const f = ev.dataTransfer.files[0];
  if (f) { const dt = new DataTransfer(); dt.items.add(f); fileInput.files = dt.files; showFile(); return; }
  const text = ev.dataTransfer.getData('text');           // un lien glissé depuis le navigateur
  if (text) { urlInput.value = text.trim(); urlInput.dispatchEvent(new Event('input')); }
});
urlInput.addEventListener('input', () => {
  if (urlInput.value.trim() && fileInput.files[0]) { fileInput.value = ''; resetDrop(); }
  refresh();
});

// ------------------------------------------------------------------ messages

function showError(message) {
  $('error').textContent = message;
  $('error').hidden = !message;
  if (message) $('stage').scrollTo({ top: 0, behavior: 'smooth' });
}
async function call(path, options) {
  let response;
  try { response = await fetch(path, options); }
  catch (e) { throw new Error('Guitab ne répond plus. La fenêtre noire de Guitab a-t-elle été fermée ? Relancez « Guitab.bat » puis rechargez cette page.'); }
  let data = {};
  try { data = await response.json(); } catch (e) {}
  if (!response.ok) {
    const detail = typeof data.detail === 'string' ? data.detail : 'La demande a été refusée. Vérifiez les réglages et réessayez.';
    const err = new Error(detail); err.status = response.status; throw err;
  }
  return data;
}
function body(extra) {
  const form = new FormData();
  Object.entries({ ...getOptions(), ...getParams(), ...extra }).forEach(([k, v]) => form.append(k, v));
  return form;
}

// ------------------------------------------------------------------ analyse

function setBusy(busy) {
  state.busy = busy;
  $('progress').hidden = !busy;
  refresh();
}
function showProgress(step, fraction, since, ahead) {
  $('stepText').textContent = ahead ? `En attente : ${ahead} transcription${ahead > 1 ? 's' : ''} avant la vôtre…` : (step || 'Préparation…');
  $('barFill').style.transform = `scaleX(${Math.min(1, Math.max(0.02, fraction || 0)).toFixed(2)})`;
  const s = Math.round((Date.now() - since) / 1000);
  $('elapsed').textContent = s >= 5 ? `${Math.floor(s / 60)}:${String(s % 60).padStart(2, '0')}` : '';
}

async function follow(jobId) {
  const token = ++state.pollToken, since = Date.now();
  let failures = 0;
  state.jobId = jobId;
  try { localStorage.setItem(STORE_JOB, jobId); } catch (e) {}
  setBusy(true);
  showProgress('Préparation…', 0, since);
  while (token === state.pollToken) {
    await new Promise(r => setTimeout(r, 800));
    let job;
    try { job = await call('/api/jobs/' + jobId); failures = 0; }
    catch (e) {
      if (e.status === 404 || ++failures >= 6) { setBusy(false); showError(e.message); return; }
      continue;
    }
    if (token !== state.pollToken) return;
    if (job.status === 'done') {
      setBusy(false);
      const asked = $('source').value;                 // réponse donnée pendant l'analyse
      showResult(job, true);
      if (asked !== job.result.options.source) { $('source').value = asked; refresh(); applyOptions(); }
      return;
    }
    if (job.status === 'error') { setBusy(false); showError(job.error || 'L\'analyse a échoué.'); return; }
    if (job.status === 'cancelled') { setBusy(false); return; }
    showProgress(job.step, job.progress, since, job.ahead);
  }
}

$('form').addEventListener('submit', async ev => {
  ev.preventDefault();
  const f = fileInput.files[0], link = urlInput.value.trim();
  if ((!f && !link) || state.busy) return;
  showError('');
  if (api) api.stop();
  $('audio').pause();
  $('result').hidden = true;
  state.result = null;
  setBusy(true);
  showProgress(f ? 'Envoi du fichier…' : 'Envoi du lien…', 0, Date.now());
  try {
    const data = await call('/api/transcribe', { method: 'POST', body: body({ tracks: '', ...(f ? { file: f } : { url: link }) }) });
    follow(data.id);
  } catch (e) { setBusy(false); showError(e.message); }
});

$('reanalyze').addEventListener('click', () => { if (state.jobId && !state.busy) confirmRebuild(reanalyzeNow, () => {}); });
async function reanalyzeNow() {
  if (!state.jobId || state.busy) return;
  showError('');
  if (api) api.stop();
  $('audio').pause();
  $('result').hidden = true;
  setBusy(true);
  showProgress('Préparation…', 0, Date.now());
  try {
    await call(`/api/jobs/${state.jobId}/reanalyze`, { method: 'POST', body: body() });
    follow(state.jobId);
  } catch (e) { setBusy(false); $('result').hidden = false; refresh(); showError(e.message); }
}

$('cancel').addEventListener('click', async () => {
  if (!state.jobId) return;
  state.pollToken++;
  try { await call(`/api/jobs/${state.jobId}/cancel`, { method: 'POST' }); } catch (e) {}
  setBusy(false);
  if (state.result) $('result').hidden = false;
  refresh();
});

// ------------------------------------------------------------------ réglages appliqués à chaud

let applyTimer = null;
function optionChanged() {
  remember();
  refresh();
  if (!state.result || state.busy) return;
  clearTimeout(applyTimer);
  applyTimer = setTimeout(() => confirmRebuild(applyOptions, () => setOptions(state.result.options)), 250);
}
// Changer un réglage reconstruit la tablature : les retouches manuelles seraient perdues, on prévient d'abord.
let confirmYes = null, confirmNo = null;
function confirmRebuild(yes, no) {
  const n = state.result ? state.result.edits : 0;
  if (!n) { yes(); return; }
  confirmYes = yes; confirmNo = no;
  $('confirmText').textContent = n > 1
    ? `Cette tablature contient ${n} retouches faites à la main. La reconstruire avec d'autres réglages les effacera.`
    : 'Cette tablature contient une retouche faite à la main. La reconstruire avec d\'autres réglages l\'effacera.';
  $('confirmDialog').showModal();
}
$('confirmGo').addEventListener('click', () => { const f = confirmYes; confirmYes = confirmNo = null; $('confirmDialog').close(); if (f) f(); });
$('confirmKeep').addEventListener('click', () => $('confirmDialog').close());
$('confirmDialog').addEventListener('close', () => { const f = confirmNo; confirmYes = confirmNo = null; if (f) f(); });
async function applyOptions() {
  if (!state.jobId || !state.result) return;
  $('updating').hidden = false;
  showError('');
  try {
    const job = await call(`/api/jobs/${state.jobId}/options`, { method: 'POST', body: body() });
    showResult(job, false);
  } catch (e) {
    showError(e.message);
    setOptions(state.result.options);          // revient aux réglages de la tablature affichée
  } finally { $('updating').hidden = true; }
}
document.querySelectorAll('input[name=mode], input[name=level], #separate, #percussion').forEach(el => el.addEventListener('change', () => {
  if (el.name === 'level' && !state.capoTouched && !state.result) $('capo').value = el.value === 'debutant' ? 'auto' : '0';
  optionChanged();
}));
SELECTS.forEach(k => $(k).addEventListener('change', () => { if (k === 'capo') state.capoTouched = true; optionChanged(); }));
['start', 'end'].forEach(k => $(k).addEventListener('input', refresh));
$('sensitivity').addEventListener('input', e => { $('sensOut').textContent = Math.round(e.target.value * 100) + ' %'; remember(); refresh(); });
$('reset').addEventListener('click', () => {
  state.capoTouched = false;
  setParams({ sensitivity: 0.5, start: '', end: '' });
  setOptions({ ...state.defaults, source: 'auto', tracks: '' });
  optionChanged();
});

document.querySelectorAll('input[data-ask]').forEach(r => r.addEventListener('change', () => {
  $('source').value = r.value; remember(); refresh();      // (pendant l'analyse : appliqué à l'arrivée du résultat)
}));
document.querySelectorAll('[data-fix]').forEach(btn => btn.addEventListener('click', () => {
  const fix = btn.dataset.fix, level = LEVELS.indexOf(radio('level')), tempo = $('tempo').value;
  if (fix === 'simpler') { if (level > 0) setRadio('level', LEVELS[level - 1]); else $('grid').value = 'croche'; }
  if (fix === 'richer') { if (level < 2) setRadio('level', LEVELS[level + 1]); else $('grid').value = 'double'; }
  if (fix === 'slower') $('tempo').value = tempo === 'double' ? 'auto' : 'moitie';
  if (fix === 'faster') $('tempo').value = tempo === 'moitie' ? 'auto' : 'double';
  if (fix === 'capo') { $('capo').value = 'auto'; state.capoTouched = true; }
  if (fix === 'settings') { openPanel(true); return; }
  optionChanged();
}));

// ------------------------------------------------------------------ résultat

function chip(label, value) {
  const el = document.createElement('span');
  el.className = 'chip';
  el.append(label + ' ');
  const b = document.createElement('b'); b.textContent = value; el.append(b);
  return el;
}
function showInstruments(res) {
  const list = res.instruments || [], names = { guitare: 'une guitare seule', piano: 'un piano seul', ensemble: 'plusieurs instruments' };
  const heard = list.slice(0, 4).map(i => i.label.toLowerCase()).join(', ');
  $('sourceNote').textContent = (res.options.source === 'auto' ? `Reconnu automatiquement : ${names[res.source]}. ` : '')
    + (heard ? `Entendu dans le morceau : ${heard}. ` : '')
    + (res.source === 'ensemble' ? '' : 'Les notes viennent du modèle spécialisé pour cet instrument.');
  const box = $('tracks'); box.textContent = '';
  list.forEach(i => {
    const label = document.createElement('label'); label.className = 'check-line';
    const input = document.createElement('input'); input.type = 'checkbox'; input.value = i.name; input.checked = i.selected;
    input.addEventListener('change', () => {
      const on = [...box.querySelectorAll('input')].filter(x => x.checked).map(x => x.value);
      if (!on.length) { input.checked = true; return; }             // au moins un instrument
      state.tracks = on.length === list.length ? '' : on.join('|');
      optionChanged();
    });
    const text = document.createElement('span'); text.textContent = `${i.label} `;
    const count = document.createElement('small'); count.className = 'help count'; count.textContent = `${i.notes} notes`;
    label.append(input, text, count); box.append(label);
  });
}
function showResult(job, scroll) {
  const res = job.result;
  state.jobId = job.id; state.result = res; state.params = job.params || {}; state.canReanalyze = !!job.can_reanalyze;
  showError('');
  setOptions(res.options);
  if (scroll) setParams(state.params);
  $('title').textContent = res.title;
  const chips = $('chips'); chips.textContent = '';
  chips.append(
    chip('Tempo', `${Math.round(res.bpm)} à la ${res.ternary ? 'noire pointée' : 'noire'}`),
    chip('Mesure', res.meter),
    chip('Capo', res.capo ? `case ${res.capo}` : 'sans'),
    chip(res.tuning_auto ? 'Accordage choisi' : 'Accordage', res.tuning_auto && res.tuning_name ? res.tuning_name : res.tuning));
  if (res.key) chips.append(chip('Tonalité', res.key));
  if (res.difficulty) chips.append(chip('Difficulté', res.difficulty.label));
  // déplacements que la vérification de jouabilité n'a pas pu éviter (sauts de la mélodie elle-même)
  if (res.difficulty && res.difficulty.fast_moves) chips.append(chip('Déplacements rapides', res.difficulty.fast_moves));
  $('capoNote').hidden = !res.capo;
  $('capoNote').textContent = res.capo
    ? `Posez un capodastre à la case ${res.capo}. Les chiffres de la tablature se comptent à partir du capo (0 = corde à vide, capo posé).` : '';
  const warn = $('warnings'); warn.textContent = '';
  if (res.warnings && res.warnings.length) {
    const ul = document.createElement('ul');
    res.warnings.forEach(w => { const li = document.createElement('li'); li.textContent = w; ul.append(li); });
    warn.append(ul);
  }
  warn.hidden = !(res.warnings && res.warnings.length);
  showInstruments(res);
  showEdits(res);
  const v = res.voices || {};
  $('voices').hidden = !(v.melodie || v.principale);
  if (!v.melodie && v.principale) $('voices').textContent =
    `${v.source ? `Notes relevées par le modèle spécialisé (${v.source}). ` : ''}Mélodie principale repérée : ${v.principale} notes, toujours conservées quand la partie est allégée.${v.accords_roules ? ` Accords égrenés repérés : ${v.accords_roules} (flèche verticale).` : ''}${v.harmoniques ? ` Harmoniques : ${v.harmoniques} (losanges).` : ''}${v.frappes ? ` Frappes et notes étouffées : ${v.frappes} (X).` : ''}${(v.liaisons || v.glisses) ? ` Notes liées repérées : ${(v.liaisons || 0) + (v.glisses || 0)} (arcs et traits).` : ''}`;
  if (v.melodie) $('voices').textContent =
    `Mélodie (en noir, hampes vers le haut) : ${v.melodie}, ${v.notes_melodie} notes. Basse et accords (en gris, hampes vers le bas) : ${v.basse}, ${v.notes_basse} notes de basse.`;
  $('original').hidden = !job.audio;
  const src = `/api/jobs/${job.id}/file/audio`;
  if (job.audio && !$('audio').src.endsWith(src + '?v=' + (state.params.start || 0) + '-' + (state.params.end || 0)))
    $('audio').src = src + '?v=' + (state.params.start || 0) + '-' + (state.params.end || 0);
  $('ascii').textContent = res.ascii;
  $('dlMidi').href = `/api/jobs/${job.id}/file/midi`;
  $('dlTxt').href = `/api/jobs/${job.id}/file/txt`;
  $('result').hidden = false;
  refresh();
  if (scroll) showTop = true;
  // le titre est affiché par la page, où il peut passer à la ligne ; dans la partition, un titre long était coupé
  drawScore(res.alphatex.replace(/^\\title "[^\n]*"\n/, ''));
  if (scroll) $('stage').scrollTop = 0;
}

// ------------------------------------------------------------------ son de la lecture
// Trois banques de sons et deux guitares (folk à cordes acier, classique à cordes nylon) : le choix se
// fait à l'oreille, il est mémorisé.
const SOUND_BANKS = { gu: '/vendor/generaluser/GeneralUser-GS.sf2', ms: '/vendor/musescore/MuseScore_General.sf3',
                      sv: '/vendor/alphatab/soundfont/sonivox.sf2' };
const STORE_SOUND = 'guitab.son';
function soundChoice() {
  const [bank, program] = $('sound').value.split('-');
  return { bank, program: +program };
}
try { const saved = localStorage.getItem(STORE_SOUND); if (saved && [...$('sound').options].some(o => o.value === saved)) $('sound').value = saved; } catch (e) {}
let loadedBank = null;
$('sound').addEventListener('change', () => {
  try { localStorage.setItem(STORE_SOUND, $('sound').value); } catch (e) {}
  if (!api) return;
  const { bank } = soundChoice();
  if (bank !== loadedBank) {
    loadedBank = bank;
    $('play').disabled = true; $('stop').disabled = true;       // réactivés quand la banque est chargée
    api.loadSoundFontFromUrl(SOUND_BANKS[bank], false);
  }
  applyInstrument();
});
// L'instrument (guitare folk ou classique) est choisi à la lecture, pas dans la tablature enregistrée.
function applyInstrument() {
  if (!api || !api.score) return;
  const { program } = soundChoice();
  let changed = false;
  api.score.tracks.forEach(t => { if (t.playbackInfo.program !== program) { t.playbackInfo.program = program; changed = true; } });
  if (changed) api.loadMidiForScore();
}

function drawScore(tex) {
  if (typeof alphaTab === 'undefined') {          // la bibliothèque d'affichage manque : on garde le texte
    selectTab('ascii');
    $('tabScore').disabled = true;
    ['play', 'stop', 'dlGp', 'print'].forEach(id => $(id).disabled = true);
    return;
  }
  selectTab('score', false);
  if (!api) initAlphaTab();
  api.stop();
  // alphaTab ne supporte pas deux dessins lancés coup sur coup : on attend la fin du précédent
  if (drawing) { pendingTex = tex; return; }
  drawing = true;
  clearTimeout(drawGuard);
  drawGuard = setTimeout(drawFinished, 15000);    // garde-fou si l'évènement de fin n'arrive jamais
  api.tex(tex);
}
let drawing = false, pendingTex = null, drawGuard = null;
let keepScroll = null;     // position de défilement à retrouver après un nouveau dessin
let showTop = false;        // après l'ouverture d'un morceau, montrer le titre plutôt que la 1re mesure
function drawFinished() {
  clearTimeout(drawGuard);
  drawing = false;
  if (keepScroll !== null) {                       // après une retouche : rester où l'on était
    const y = keepScroll; keepScroll = null; showTop = false;
    const put = () => { $('stage').scrollTop = y; };
    put(); setTimeout(put, 350);
    if (pendingTex !== null) { const next = pendingTex; pendingTex = null; drawScore(next); }
    return;
  }
  // tant que la lecture n'a pas commencé, garder le haut de la page (infos du morceau) visible :
  // alphaTab fait sinon défiler jusqu'à la première mesure à chaque dessin
  if (showTop || (api && api.playerState !== 1 && !api.tickPosition)) {
    showTop = false;
    const top = () => { if (!api || (api.playerState !== 1 && !api.tickPosition)) $('stage').scrollTop = 0; };
    top(); setTimeout(top, 350); setTimeout(top, 1200);
  }
  if (pendingTex !== null) { const next = pendingTex; pendingTex = null; drawScore(next); }
}
let totalBars = 0;
function showPosition(bar) {
  const el = $('position');
  el.textContent = '';
  if (!totalBars) return;
  const word = document.createElement('span'); word.className = 'lbl'; word.textContent = 'Mesure ';
  el.append(word, `${bar} / ${totalBars}`);
}
function initAlphaTab() {
  api = new alphaTab.AlphaTabApi($('score'), {
    core: { fontDirectory: '/vendor/alphatab/font/', enableLazyLoading: false },
    display: {
      scale: +$('zoom').value,
      resources: {
        titleFont: '600 26px "Segoe UI", Arial, sans-serif',
        barNumberFont: '11px "Segoe UI", Arial, sans-serif',
        barNumberColor: '#5b616d',
        tablatureFont: '13px "Segoe UI", Arial, sans-serif',
      },
    },
    // l'accordage et le nom de piste figurent déjà dans l'en-tête de la page
    // « laisser sonner » vaut pour tout le morceau (il sert à la lecture) : inutile de l'écrire sur chaque mesure
    notation: { elements: new Map([[alphaTab.NotationElement.GuitarTuning, false], [alphaTab.NotationElement.TrackNames, false],
      [alphaTab.NotationElement.EffectLetRing, false]]) },
    player: {
      playerMode: alphaTab.PlayerMode ? alphaTab.PlayerMode.EnabledAutomatic : undefined,
      enablePlayer: true, enableCursor: true,
      soundFont: SOUND_BANKS[soundChoice().bank],
      scrollElement: $('stage'), scrollOffsetY: -24,
      scrollMode: alphaTab.ScrollMode.Off,     // le défilement automatique ne sert que pendant la lecture
    },
  });
  loadedBank = soundChoice().bank;
  api.postRenderFinished.on(drawFinished);
  api.beatMouseDown.on(beat => { openBeat(beat); });
  api.scoreLoaded.on(score => { totalBars = score.masterBars.length; showPosition(1); applyInstrument(); });
  api.playedBeatChanged.on(beat => showPosition(beat.voice.bar.index + 1));
  api.playerReady.on(() => { $('play').disabled = false; $('stop').disabled = false; });
  api.soundFontLoaded.on(() => { $('play').disabled = false; $('stop').disabled = false; });
  api.playerStateChanged.on(e => {
    api.settings.player.scrollMode = e.state === 1 ? alphaTab.ScrollMode.Continuous : alphaTab.ScrollMode.Off;
    api.updateSettings();
  });
  api.playerStateChanged.on(e => { $('play').classList.toggle('is-playing', e.state === 1); $('playLabel').textContent = e.state === 1 ? 'Pause' : 'Lecture'; });
  api.error.on(() => { drawFinished(); selectTab('ascii'); showError('L\'affichage graphique de la tablature a échoué. La version texte ci-dessous reste complète.'); });
}
// ------------------------------------------------------------------ retouche des notes
// En mode retouche, cliquer sur un temps ouvre ses six cordes : on y change une case, on déplace une
// note sur une autre corde, on en ajoute ou on en retire.
let editing = false, beatTarget = null;
function setEditing(on) {
  editing = on;
  document.body.classList.toggle('editing', on);
  $('editMode').setAttribute('aria-pressed', on);
  $('editStrip').hidden = !on;
  if (on && api) api.pause();
}
$('editMode').addEventListener('click', () => setEditing(!editing));
function showEdits(res) {
  $('undo').disabled = !res.can_undo;
  $('redo').disabled = !res.can_redo;
  const n = res.edits || 0;
  $('editCount').textContent = n > 1 ? `${n} retouches` : (n === 1 ? '1 retouche' : '');
}
function originBeat(beat) {            // un temps lié renvoie au temps où la note est attaquée
  let b = beat, guard = 0;
  while (b.notes.length && b.notes.every(n => n.isTieDestination && n.tieOrigin) && guard++ < 64) b = b.notes[0].tieOrigin.beat;
  return b;
}
async function openBeat(beat) {
  if (!editing || state.busy || !state.result || document.body.classList.contains('focus')) return;
  const res = state.result, b = originBeat(beat);
  const slot = b.voice.bar.index * res.bar_slots + Math.round(b.playbackStart / 240);
  let data;
  try { data = await call(`/api/jobs/${state.jobId}/beat?slot=${slot}`); } catch (e) { showError(e.message); return; }
  if (api) api.pause();
  beatTarget = { slot, upper: b.voice.index === 0 };
  $('beatWhere').textContent = `Mesure ${b.voice.bar.index + 1}`;
  $('beatError').hidden = true;
  const box = $('beatStrings'); box.textContent = '';
  const names = res.open_strings || [];
  for (let i = 5; i >= 0; i--) {                  // corde aiguë en haut, comme sur la tablature
    const label = document.createElement('label');
    const name = document.createElement('span'); name.className = 'name'; name.textContent = `Corde ${6 - i}`;
    const note = document.createElement('small'); note.textContent = names[i] || ''; name.append(note);
    const input = document.createElement('input');
    input.type = 'number'; input.inputMode = 'numeric'; input.min = 0; input.max = res.max_fret; input.step = 1;
    input.dataset.index = i; input.value = data.frets[i] == null ? '' : data.frets[i];
    input.setAttribute('aria-label', `Case sur la corde ${6 - i} (${names[i] || ''})`);
    label.append(name, input); box.append(label);
  }
  $('beatDialog').showModal();
  const first = [...box.querySelectorAll('input')].find(i => i.value !== '') || box.querySelector('input');
  if (first) { first.focus(); first.select(); }
}
$('beatCancel').addEventListener('click', () => $('beatDialog').close());
$('beatClear').addEventListener('click', () => { $('beatStrings').querySelectorAll('input').forEach(i => { i.value = ''; }); });
$('beatForm').addEventListener('submit', async ev => {
  ev.preventDefault();
  if (!beatTarget) return;
  const frets = Array(6).fill(null);
  $('beatStrings').querySelectorAll('input').forEach(i => { if (i.value !== '') frets[+i.dataset.index] = +i.value; });
  $('beatApply').disabled = true;
  try {
    const job = await call(`/api/jobs/${state.jobId}/edit`, { method: 'POST', headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ slot: beatTarget.slot, frets, upper: beatTarget.upper }) });
    keepScroll = $('stage').scrollTop;
    $('beatDialog').close();
    showResult(job, false);
  } catch (e) { $('beatError').textContent = e.message; $('beatError').hidden = false; }
  finally { $('beatApply').disabled = false; }
});
['undo', 'redo'].forEach(what => $(what).addEventListener('click', async () => {
  if (!state.jobId || state.busy) return;
  try {
    const job = await call(`/api/jobs/${state.jobId}/${what}`, { method: 'POST' });
    keepScroll = $('stage').scrollTop;
    showResult(job, false);
  } catch (e) { showError(e.message); }
}));

$('play').addEventListener('click', () => { $('audio').pause(); api.playPause(); });
$('stop').addEventListener('click', () => { api.stop(); showPosition(1); });
const original = $('audio');
const clock = t => `${Math.floor(t / 60)}:${String(Math.floor(t % 60)).padStart(2, '0')}`;
$('origPlay').addEventListener('click', () => {
  if (original.paused) original.play().catch(() => showError("Le morceau d'origine ne peut pas être lu."));
  else original.pause();
});
original.addEventListener('play', () => { if (api) api.pause(); $('origPlay').classList.add('is-playing'); });
['pause', 'ended'].forEach(e => original.addEventListener(e, () => $('origPlay').classList.remove('is-playing')));
original.addEventListener('loadedmetadata', () => { if (isFinite(original.duration)) $('origSeek').max = original.duration; });
original.addEventListener('timeupdate', () => { $('origSeek').value = original.currentTime; $('origTime').textContent = clock(original.currentTime); });
original.addEventListener('emptied', () => { $('origSeek').value = 0; $('origTime').textContent = '0:00'; $('origPlay').classList.remove('is-playing'); });
$('origSeek').addEventListener('input', e => { original.currentTime = +e.target.value; });
$('speed').addEventListener('change', e => { if (api) api.playbackSpeed = +e.target.value; });
$('metronome').addEventListener('change', e => { if (api) api.metronomeVolume = e.target.checked ? 1 : 0; });
$('loop').addEventListener('change', e => { if (api) api.isLooping = e.target.checked; });
$('zoom').addEventListener('change', e => {
  if (!api || drawing) return;
  api.settings.display.scale = +e.target.value;
  api.updateSettings();
  api.render();
});
$('print').addEventListener('click', () => { if (api) api.print(); else window.print(); });
$('dlGp').addEventListener('click', () => {
  if (!api || !api.score) return;
  try {
    api.score.title = state.result.title || '';
    const data = new alphaTab.exporter.Gp7Exporter().export(api.score, api.settings);
    const a = document.createElement('a');
    a.href = URL.createObjectURL(new Blob([data], { type: 'application/octet-stream' }));
    a.download = (state.result.title || 'tablature').replace(/[\\/:*?"<>|]/g, '_') + '.gp';
    a.click();
    setTimeout(() => URL.revokeObjectURL(a.href), 2000);
  } catch (e) { showError('L\'export Guitar Pro a échoué. Utilisez l\'export MIDI ou Texte.'); }
});
$('exportMenu').addEventListener('click', ev => { if (ev.target.closest('.menu-list')) $('exportMenu').open = false; });
document.addEventListener('click', ev => { if (!ev.target.closest('#exportMenu')) $('exportMenu').open = false; });
function selectTab(which, redraw = true) {
  const score = which === 'score';
  $('tabScore').setAttribute('aria-selected', score);
  $('tabAscii').setAttribute('aria-selected', !score);
  $('scoreWrap').hidden = !score;
  $('asciiWrap').hidden = score;
  if (score && redraw && api && api.score && !drawing) api.render();
}
$('tabScore').addEventListener('click', () => selectTab('score'));
$('tabAscii').addEventListener('click', () => selectTab('ascii'));

// ------------------------------------------------------------------ panneau, mode jeu, clavier

function openPanel(focus) {
  document.body.classList.add('panel-open');
  $('panelToggle').setAttribute('aria-expanded', 'true');
  if (focus) $('tuning').focus();
}
function closePanel() {
  document.body.classList.remove('panel-open');
  $('panelToggle').setAttribute('aria-expanded', 'false');
}
$('scrim').addEventListener('click', closePanel);
$('moreToggle').addEventListener('click', () => {
  const open = document.body.classList.toggle('more-open');
  $('moreToggle').setAttribute('aria-expanded', open);
});
$('newSong').addEventListener('click', () => {
  const open = document.body.classList.toggle('source-open');
  $('newSong').setAttribute('aria-expanded', open);
});
$('panelToggle').addEventListener('click', () => document.body.classList.contains('panel-open') ? closePanel() : openPanel(false));
$('panelClose').addEventListener('click', closePanel);
$('stage').addEventListener('click', closePanel);

let sizeBeforeFocus = null;
function setFocusMode(on) {
  if (on === document.body.classList.contains('focus')) return;
  document.body.classList.toggle('focus', on);
  $('focusMode').setAttribute('aria-pressed', on);
  $('focusLabel').textContent = on ? 'Quitter le mode jeu' : 'Mode jeu';
  if (on) { sizeBeforeFocus = $('zoom').value; $('zoom').value = '1.5'; }
  else if (sizeBeforeFocus) { $('zoom').value = sizeBeforeFocus; sizeBeforeFocus = null; }
  $('zoom').dispatchEvent(new Event('change'));
}
$('focusMode').addEventListener('click', () => setFocusMode(!document.body.classList.contains('focus')));
document.addEventListener('keydown', ev => {
  const typing = ev.target.closest('input, select, textarea, button, a, dialog, [contenteditable]');
  if (ev.key === 'Escape' && $('exportMenu').open) { $('exportMenu').open = false; $('exportMenu').querySelector('summary').focus(); return; }
  if (ev.key === 'Escape' && document.body.classList.contains('focus')) { setFocusMode(false); return; }
  if (ev.key === 'Escape') closePanel();
  if (ev.code === 'Space' && !typing && api && !$('play').disabled && !$('result').hidden) { ev.preventDefault(); $('audio').pause(); api.playPause(); }
});

// ------------------------------------------------------------------ aide et historique

$('openHelp').addEventListener('click', () => $('helpDialog').showModal());
$('openHistory').addEventListener('click', async () => {
  const list = $('historyList'); list.textContent = '';
  $('historyEmpty').hidden = true;
  $('historyDialog').showModal();
  let jobs = [];
  try { jobs = (await call('/api/jobs')).jobs; } catch (e) { $('historyEmpty').textContent = e.message; $('historyEmpty').hidden = false; return; }
  $('historyEmpty').textContent = 'Aucune tablature pour l\'instant.';
  $('historyEmpty').hidden = jobs.length > 0;
  jobs.forEach(j => {
    const li = document.createElement('li');
    const what = document.createElement('div'); what.className = 'what';
    const name = document.createElement('strong'); name.textContent = j.title;
    const when = document.createElement('small');
    const s = j.summary || {};
    when.textContent = `${new Date(j.created * 1000).toLocaleString('fr-FR', { dateStyle: 'medium', timeStyle: 'short' })} · ${s.bars} mesures · ${s.meter}`;
    what.append(name, when);
    const open = document.createElement('button'); open.type = 'button'; open.className = 'btn'; open.textContent = 'Ouvrir';
    open.addEventListener('click', async () => {
      if (state.busy) return;
      try { const job = await call('/api/jobs/' + j.id); $('historyDialog').close(); try { localStorage.setItem(STORE_JOB, j.id); } catch (e) {} showResult(job, true); }
      catch (e) { $('historyDialog').close(); showError(e.message); }
    });
    const del = document.createElement('button'); del.type = 'button'; del.className = 'btn ghost'; del.textContent = 'Supprimer';
    del.setAttribute('aria-label', 'Supprimer ' + j.title);
    del.addEventListener('click', async () => {
      if (del.dataset.sure !== '1') { del.dataset.sure = '1'; del.textContent = 'Confirmer ?'; setTimeout(() => { del.dataset.sure = ''; del.textContent = 'Supprimer'; }, 3000); return; }
      try { await call('/api/jobs/' + j.id, { method: 'DELETE' }); } catch (e) { return; }
      li.remove();
      if (state.jobId === j.id) { state.result = null; state.jobId = null; $('result').hidden = true; setFocusMode(false); if (api) api.stop(); refresh(); }
      $('historyEmpty').hidden = list.children.length > 0;
    });
    const actions = document.createElement('div'); actions.className = 'actions'; actions.append(open, del);
    li.append(what, actions);
    list.append(li);
  });
});

// ------------------------------------------------------------------ démarrage

(async function init() {
  refresh();
  try { state.info = await call('/api/info'); }
  catch (e) { showError(e.message); return; }
  const info = state.info;
  state.defaults = info.defaults;
  info.tunings.forEach(t => $('tuning').add(new Option(t.label, t.id)));
  info.meters.forEach(m => $('meter').add(new Option(m, m)));
  for (let i = 1; i <= 9; i++) $('capo').add(new Option(`Case ${i}`, String(i)));
  $('maxHint').textContent = `Obligatoire pour un morceau de plus de ${info.max_minutes} minutes.`;
  if (!info.ffmpeg) {
    $('systemError').hidden = false;
    $('systemError').textContent = 'Il manque le programme « ffmpeg » sur cet ordinateur : Guitab ne peut lire aucun fichier sans lui. Installez-le (ffmpeg.org) puis relancez Guitab.';
  }
  let saved = null;
  try { saved = JSON.parse(localStorage.getItem(STORE)); } catch (e) {}
  setOptions({ ...info.defaults, ...(saved && saved.options) });
  if (saved && saved.sensitivity) setParams({ sensitivity: saved.sensitivity });
  // reprise après un rechargement de la page
  let last = null;
  try { last = localStorage.getItem(STORE_JOB); } catch (e) {}
  if (last && /^[0-9a-f]{12}$/.test(last)) {
    try {
      const job = await call('/api/jobs/' + last);
      if (job.status === 'done') showResult(job, false);
      else if (job.status === 'queued' || job.status === 'running') follow(last);
    } catch (e) { try { localStorage.removeItem(STORE_JOB); } catch (e2) {} }
  }
  refresh();
})();
