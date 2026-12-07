'use strict';
const $ = id => document.getElementById(id);
const BUILD_KEYS = ['mode', 'level', 'tuning', 'capo', 'meter', 'tempo', 'grid', 'octave', 'separate', 'source', 'tracks', 'percussion'];
const SELECTS = ['tuning', 'capo', 'meter', 'tempo', 'grid', 'octave', 'source'];
const LEVELS = ['debutant', 'intermediaire', 'avance'];
const STORE = 'guitab.reglages', STORE_JOB = 'guitab.transcription';

const state = { jobId: null, result: null, imported: null, title: '', params: null, canReanalyze: false, busy: false,
                info: null, defaults: null, capoTouched: false, pollToken: 0,
                tracks: '' };          // instruments gardés (noms séparés par « | ») ; vide = tous
let api = null;

const fileInput = $('file'), urlInput = $('url'), go = $('go');

// ------------------------------------------------------------------ textes
// Un message est une clé de traduction (M), un texte déjà prêt ({ text }) ou une fonction qui le compose.
// Ce qui est affiché par put() est retenu, pour être réécrit quand la langue change.
const M = (key, params) => ({ key, params });
function say(m) {
  if (m == null) return '';
  if (typeof m === 'string') return m;
  if (typeof m === 'function') return m();
  return m.text != null ? String(m.text) : t(m.key, m.params);
}
const live = new Map();
let liveAttrs = [];
function put(el, m) { live.set(el, m); el.textContent = say(m); }
function putAttr(el, attr, m) { liveAttrs.push({ el, attr, m }); el.setAttribute(attr, say(m)); }
const known = (prefix, value) => typeof value === 'string' || typeof value === 'number' ? I18N.has(prefix + value) : false;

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
  showTuningNotes();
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
  showSensitivity();
}
function showSensitivity() { $('sensOut').textContent = I18N.percent(+$('sensitivity').value); }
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
// Corrections made for one piece (its metre, tempo, grid, octave) say nothing about the next
// one: carried over, a 4/4 forced on one song wrote every later song in 4/4.
const PER_SONG = { meter: 'auto', tempo: 'auto', grid: 'auto', octave: 'auto' };
function remember() {
  // les choix d'instruments sont propres à un morceau : ils ne sont pas repris pour le suivant
  try { localStorage.setItem(STORE, JSON.stringify({ options: { ...getOptions(), ...PER_SONG, source: 'auto', tracks: '' }, sensitivity: $('sensitivity').value })); } catch (e) {}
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
  put($('autoNote'), M(state.result && state.result.options.mode === 'auto'
    ? (state.result.mode_used === 'fidele' ? 'mode.autoChosen.fidele' : 'mode.autoChosen.fingerstyle')
    : 'mode.autoHelp'));
  $('tracksField').hidden = !(res && res.source === 'ensemble' && res.instruments && res.instruments.length > 1);
  go.disabled = !hasSource || state.busy;
  $('goHint').hidden = hasSource || state.busy;
  put($('goHint'), M(state.result || state.imported ? 'welcome.hintNext' : 'welcome.hintFirst'));
  $('reanalyze').hidden = !(state.result && state.canReanalyze && !state.busy);
  $('welcome').hidden = state.busy || !$('result').hidden || !$('setup').hidden;
  $('scorebar').hidden = $('result').hidden;
  document.body.classList.toggle('has-score', !$('result').hidden);
}

// ------------------------------------------------------------------ choix du morceau

function showFile() {
  const f = fileInput.files[0];
  if (!f) { resetDrop(); return refresh(); }
  $('drop').classList.add('chosen');
  put($('dropTitle'), { text: f.name });
  put($('dropHint'), () => t('drop.chosen', { size: t('format.megabytes', { size: I18N.number(f.size / 1048576, { minimumFractionDigits: 1 }) }) }));
  put($('fileName'), { text: f.name });
  urlInput.value = '';
  if (state.result) $('source').value = 'auto';      // nouveau morceau : on ne garde pas le choix du précédent
  refresh();
}
function resetDrop() {
  $('drop').classList.remove('chosen');
  put($('dropTitle'), M('drop.title'));
  put($('dropHint'), M('drop.hint'));
  put($('fileName'), M('top.open'));
}
fileInput.addEventListener('change', showFile);
// dépôt d'un fichier (ou d'un lien) n'importe où dans la fenêtre
let dragDepth = 0;
const hasFiles = ev => ev.dataTransfer && [...ev.dataTransfer.types].some(type => type === 'Files' || type === 'text/uri-list' || type === 'text/plain');
const libraryOpen = () => $('historyDialog').open;       // bibliothèque ouverte : les fichiers déposés y sont importés
window.addEventListener('dragenter', ev => {
  if (!hasFiles(ev)) return;
  ev.preventDefault(); dragDepth++;
  if (libraryOpen()) $('historyDialog').classList.add('dropping'); else $('dragveil').hidden = false;
});
window.addEventListener('dragleave', () => { dragDepth = Math.max(0, dragDepth - 1); if (!dragDepth) { $('dragveil').hidden = true; $('historyDialog').classList.remove('dropping'); } });
window.addEventListener('dragover', ev => ev.preventDefault());   // ne pas ouvrir le fichier à la place de la page
window.addEventListener('drop', ev => {
  ev.preventDefault();
  dragDepth = 0; $('dragveil').hidden = true; $('historyDialog').classList.remove('dropping');
  if (libraryOpen()) { importFiles([...ev.dataTransfer.files]); return; }
  if (document.querySelector('dialog[open]') || state.busy) return;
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
  put($('error'), message || null);
  $('error').hidden = !message;
  if (message) $('stage').scrollTo({ top: 0, behavior: 'smooth' });
}
// Le serveur ne parle aucune langue : il renvoie un code et des valeurs, { code, params }, traduits ici.
// Valeurs que le serveur n'est pas tenu de rappeler :
function errorDefaults(code) {
  return ({
    too_long: { max_minutes: state.info ? state.info.max_minutes : 12 }, yt_too_long: { max_minutes: 20 },
    too_short: { min_seconds: 3 }, disk_full: { min_mb: 500 }, file_too_large: { max_gb: 2 },
    yt_failed: { detail: '?' }, analysis_failed: { detail: '?' },
  })[code];
}
function apiMessage(detail) {
  if (typeof detail === 'string' && detail) return { text: detail };
  if (detail && known('error.', detail.code)) return M('error.' + detail.code, { ...errorDefaults(detail.code), ...detail.params });
  return M('error.unknown');
}
function failure(message, status) {
  const err = new Error(say(message)); err.msg = message; err.status = status;
  return err;
}
const reason = e => e.msg || e.message;
async function call(path, options) {
  let response;
  try { response = await fetch(path, options); }
  catch (e) { throw failure(M('msg.network')); }
  let data = {};
  try { data = await response.json(); } catch (e) {}
  if (!response.ok) throw failure(apiMessage(data && data.detail), response.status);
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
// étape annoncée par le serveur : un code (read, tempo, separation…)
function stepMessage(step) {
  if (known('step.', step)) return M('step.' + step);
  return typeof step === 'string' && /[^a-z_]/.test(step) ? { text: step } : M('progress.working');
}
function showProgress(step, fraction, since, ahead) {
  put($('stepText'), ahead ? M('progress.queue', { count: ahead }) : (step || M('progress.preparing')));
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
  showProgress(M('progress.preparing'), 0, since);
  while (token === state.pollToken) {
    await new Promise(r => setTimeout(r, 800));
    let job;
    try { job = await call('/api/jobs/' + jobId); failures = 0; }
    catch (e) {
      if (e.status === 404 || ++failures >= 6) { setBusy(false); showError(reason(e)); return; }
      continue;
    }
    if (token !== state.pollToken) return;
    if (job.status === 'done') {
      setBusy(false);
      const asked = $('source').value;                 // réponse donnée pendant l'analyse
      openJob(job, true);
      if (job.result && asked !== job.result.options.source) { $('source').value = asked; refresh(); applyOptions(); }
      return;
    }
    if (job.status === 'error') { setBusy(false); showError(job.error ? apiMessage(job.error) : M('msg.analysisFailed')); return; }
    if (job.status === 'cancelled') { setBusy(false); return; }
    showProgress(stepMessage(job.step), job.progress, since, job.ahead);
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
  leaveImported();
  setOptions(PER_SONG);
  setBusy(true);
  showProgress(M(f ? 'progress.uploadFile' : 'progress.uploadLink'), 0, Date.now());
  try {
    const data = await call('/api/transcribe', { method: 'POST', body: body({ tracks: '', ...(f ? { file: f } : { url: link }) }) });
    follow(data.id);
  } catch (e) { setBusy(false); showError(reason(e)); }
});

$('reanalyze').addEventListener('click', () => { if (state.jobId && !state.busy) confirmRebuild(reanalyzeNow, () => {}); });
async function reanalyzeNow() {
  if (!state.jobId || state.busy) return;
  showError('');
  if (api) api.stop();
  $('audio').pause();
  $('result').hidden = true;
  setBusy(true);
  showProgress(M('progress.preparing'), 0, Date.now());
  try {
    await call(`/api/jobs/${state.jobId}/reanalyze`, { method: 'POST', body: body() });
    follow(state.jobId);
  } catch (e) { setBusy(false); $('result').hidden = false; refresh(); showError(reason(e)); }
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
  put($('confirmText'), M('confirm.text', { count: n }));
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
    showError(reason(e));
    setOptions(state.result.options);          // revient aux réglages de la tablature affichée
  } finally { $('updating').hidden = true; }
}
document.querySelectorAll('input[name=mode], input[name=level], #separate, #percussion').forEach(el => el.addEventListener('change', () => {
  if (el.name === 'level' && !state.capoTouched && !state.result) $('capo').value = el.value === 'debutant' ? 'auto' : '0';
  optionChanged();
}));
SELECTS.forEach(k => $(k).addEventListener('change', () => { if (k === 'capo') state.capoTouched = true; optionChanged(); }));
['start', 'end'].forEach(k => $(k).addEventListener('input', refresh));
$('sensitivity').addEventListener('input', () => { showSensitivity(); remember(); refresh(); });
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
// Le serveur nomme les familles d'instruments en anglais (« Guitar (clean) ») : la clé en est tirée.
function instrumentLabel(name) {
  const key = 'instrument.' + String(name).toLowerCase().replace(/[^a-z0-9]+/g, '_').replace(/^_|_$/g, '');
  return I18N.has(key) ? t(key) : String(name);
}
// Sous la liste des accordages : les six notes de celui qui est choisi (la liste ne porte que les noms,
// pour qu'aucun ne soit coupé).
let tuningList = [];
function showTuningNotes() {
  const id = $('tuning').value, found = tuningList.find(x => x.id === id);
  $('tuningNotes').textContent = id === 'auto' ? t('tuning.autoHint') : found && found.strings ? found.strings.map(noteName).join(' ') : '';
}
function tuningLabel(id, strings) {
  const name = known('tuning.', id) ? t('tuning.' + id) : String(id || '');
  if (!strings || !strings.length) return name;
  const notes = strings.map(noteName);
  // « DADGAD » dit déjà ses notes quand la langue les nomme par des lettres
  return notes.join('') === name.replace(/\s/g, '') ? name : `${name} (${notes.join(' ')})`;
}
function showInstruments(res) {
  const list = res.instruments || [];
  const lower = t('format.lowercaseList') === 'yes';       // en allemand, un nom garde sa majuscule
  const heard = list.slice(0, 4).map(i => lower ? instrumentLabel(i.name).toLocaleLowerCase(I18N.lang) : instrumentLabel(i.name));
  const parts = [];
  if (res.options.source === 'auto' && known('source.recognized.', res.source)) parts.push(t('source.recognized.' + res.source));
  if (heard.length) parts.push(t('source.heard', { list: I18N.list(heard) }));
  if (res.source !== 'ensemble') parts.push(t('source.model'));
  $('sourceNote').textContent = parts.join(t('format.join'));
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
    const text = document.createElement('span'); text.textContent = `${instrumentLabel(i.name)} `;
    const count = document.createElement('small'); count.className = 'help count'; count.textContent = t('tracks.count', { count: i.notes });
    label.append(input, text, count); box.append(label);
  });
}
function warningText(w) {
  if (typeof w === 'string') return w;
  if (!w) return '';
  if (w.code === 'legacy') return (w.params && w.params.text) || '';     // phrase d'une ancienne analyse, déjà rédigée
  return known('warning.', w.code) ? t('warning.' + w.code, w.params) : '';
}
function voicesText(res) {
  const v = res.voices || {}, parts = [];
  if (v.melody_from) {               // arrangement : deux voix
    parts.push(t(known('voices.melody.', v.melody_from) ? 'voices.melody.' + v.melody_from : 'voices.melody.instruments', { count: v.melody_notes || 0 }));
    parts.push(t(known('voices.bass.', v.bass_from) ? 'voices.bass.' + v.bass_from : 'voices.bass.none', { count: v.bass_notes || 0 }));
  } else if (v.lead_notes) {         // notes exactes
    if (res.source !== 'ensemble' && known('voices.model.', res.source)) parts.push(t('voices.model.' + res.source));
    parts.push(t('voices.lead', { count: v.lead_notes }));
    if (v.rolled_chords) parts.push(t('voices.rolled', { count: v.rolled_chords }));
    if (v.harmonics) parts.push(t('voices.harmonics', { count: v.harmonics }));
    if (v.dead_notes) parts.push(t('voices.dead', { count: v.dead_notes }));
    if (v.slurs || v.slides) parts.push(t('voices.slurs', { count: (v.slurs || 0) + (v.slides || 0) }));
  }
  return parts.join(t('format.join'));
}
// Tout ce qui, dans le résultat, s'écrit avec des mots : refait tel quel quand la langue change.
function describeResult() {
  const res = state.result;
  if (!res) return;
  const tuning = res.tuning && typeof res.tuning === 'object' ? res.tuning : null;
  const chips = $('chips'); chips.textContent = '';
  chips.append(
    chip(t('chip.tempo'), t(res.ternary ? 'chip.tempoTernary' : 'chip.tempoBinary', { bpm: Math.round(res.bpm) })),
    chip(t('chip.meter'), res.meter),
    chip(t('chip.capo'), res.capo ? t('chip.capoFret', { fret: res.capo }) : t('chip.capoNone')),
    tuning ? chip(t(tuning.auto ? 'chip.tuningAuto' : 'chip.tuning'),
                  tuning.auto ? tuningLabel(tuning.id, tuning.strings) : (tuning.strings || []).map(noteName).join(' '))
           : chip(t('chip.tuning'), String(res.tuning || '')));
  if (res.key) chips.append(chip(t('chip.key'), typeof res.key === 'string' ? res.key : keyName(res.key)));
  if (res.difficulty && known('difficulty.', res.difficulty.level)) chips.append(chip(t('chip.difficulty'), t('difficulty.' + res.difficulty.level)));
  // déplacements que la vérification de jouabilité n'a pas pu éviter (sauts de la mélodie elle-même)
  if (res.difficulty && res.difficulty.fast_moves) chips.append(chip(t('chip.fastMoves'), I18N.number(res.difficulty.fast_moves)));
  $('capoNote').hidden = !res.capo;
  $('capoNote').textContent = res.capo ? t('capo.note', { fret: res.capo }) : '';
  const warn = $('warnings'); warn.textContent = '';
  const warnings = (res.warnings || []).map(warningText).filter(Boolean);
  if (warnings.length) {
    const ul = document.createElement('ul');
    warnings.forEach(w => { const li = document.createElement('li'); li.textContent = w; ul.append(li); });
    warn.append(ul);
  }
  warn.hidden = !warnings.length;
  showInstruments(res);
  showEdits(res);
  const v = res.voices || {};
  $('voices').hidden = !(v.melody_from || v.lead_notes);
  $('voices').textContent = voicesText(res);
}
// ------------------------------------------------------------------ tablature importée
// Un fichier Guitar Pro, MusicXML ou alphaTex ajouté à la bibliothèque : il se lit, s'écoute et s'imprime,
// mais ne vient pas d'une analyse. Pas de réglages de transcription, de retouche ni de version texte.
function leaveImported() {
  state.imported = null;
  document.body.classList.remove('imported');
}
function describeImported() {
  const job = state.imported;
  if (!job) return;
  const s = job.summary || {}, chips = $('chips'); chips.textContent = '';
  if (s.bpm) chips.append(chip(t('chip.tempo'), t('chip.tempoBinary', { bpm: Math.round(s.bpm) })));
  if (s.meter) chips.append(chip(t('chip.meter'), s.meter));
  if (s.bars) chips.append(chip(t('chip.bars'), I18N.number(s.bars)));
  if (s.capo) chips.append(chip(t('chip.capo'), t('chip.capoFret', { fret: s.capo })));
}
async function showImported(job, scroll) {
  state.jobId = job.id; state.result = null; state.imported = job; state.params = {}; state.canReanalyze = false;
  state.title = job.title || '';
  showError('');
  setEditing(false);
  $('audio').pause();
  document.body.classList.add('imported');
  $('title').textContent = state.title;
  describeImported();
  ['capoNote', 'warnings', 'voices'].forEach(id => { $(id).hidden = true; });
  $('original').hidden = true;
  $('ascii').textContent = '';
  $('result').hidden = false;
  refresh();
  if (typeof alphaTab === 'undefined') { showError(M('msg.render')); return; }
  const text = /^(tex|alphatex)$/i.test(job.format || '');
  let source;
  try {
    const response = await fetch(job.file || `/api/jobs/${job.id}/file/imported`);
    if (!response.ok) throw failure(apiMessage((await response.json().catch(() => ({}))).detail), response.status);
    source = text ? await response.text() : await response.arrayBuffer();
  } catch (e) { showError(e.msg || M('msg.network')); return; }
  if (state.imported !== job) return;                // une autre tablature a été ouverte entre-temps
  if (scroll) showTop = true;
  drawScore(source);
  if (scroll) $('stage').scrollTop = 0;
}
// Ouvre une tablature de la bibliothèque, quelle que soit sa nature.
function openJob(job, scroll) {
  if (job.kind === 'import' || !job.result) return showImported(job, scroll);
  showResult(job, scroll);
}
function retitle(title) {
  state.title = title;
  $('title').textContent = title;
  if (state.result) state.result.title = title;
  if (state.imported) state.imported.title = title;
}
// La tablature affichée n'existe plus (supprimée) : retour à l'accueil.
function closeScore() {
  state.result = null; state.jobId = null;
  leaveImported();
  $('result').hidden = true;
  setFocusMode(false);
  if (api) api.stop();
  refresh();
}
function showResult(job, scroll) {
  const res = job.result;
  leaveImported();
  state.jobId = job.id; state.result = res; state.params = job.params || {}; state.canReanalyze = !!job.can_reanalyze;
  state.title = res.title || '';
  showError('');
  setOptions(res.options);
  if (scroll) setParams(state.params);
  $('title').textContent = res.title;
  describeResult();
  $('original').hidden = !job.audio;
  const src = `/api/jobs/${job.id}/file/audio`;
  if (job.audio && !$('audio').src.endsWith(src + '?v=' + (state.params.start || 0) + '-' + (state.params.end || 0)))
    $('audio').src = src + '?v=' + (state.params.start || 0) + '-' + (state.params.end || 0);
  $('ascii').textContent = res.ascii;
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
  api.score.tracks.forEach(track => { if (!track.staves.some(s => s.isPercussion) && track.playbackInfo.program !== program) { track.playbackInfo.program = program; changed = true; } });
  if (changed) api.loadMidiForScore();
}

function drawScore(tex) {                       // texte alphaTex, ou contenu d'un fichier de partition (ArrayBuffer)
  if (typeof alphaTab === 'undefined') {          // la bibliothèque d'affichage manque : on garde le texte
    selectTab('ascii');
    $('tabScore').disabled = true;
    ['play', 'stop', 'dlGp', 'dlPdf', 'print'].forEach(id => $(id).disabled = true);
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
  if (typeof tex === 'string') api.tex(tex); else api.load(tex);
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
let totalBars = 0, shownBar = 1;
function showPosition(bar) {
  const el = $('position');
  shownBar = bar;
  el.textContent = '';
  if (!totalBars) return;
  const word = document.createElement('span'); word.className = 'lbl'; word.textContent = t('player.bar') + ' ';
  el.append(word, `${bar} / ${totalBars}`);
}
// Couleurs de la partition selon le thème ; l'impression se fait toujours à l'encre noire.
function scoreColors(theme) {
  return (theme || THEME.current) === 'dark'
    ? { mainGlyphColor: '#ececec', secondaryGlyphColor: 'rgba(236,236,236,.45)', staffLineColor: '#5c5c5c', barSeparatorColor: '#8c8c8c', barNumberColor: '#9b9b9b', scoreInfoColor: '#ececec' }
    : { mainGlyphColor: '#000000', secondaryGlyphColor: 'rgba(0,0,0,.4)', staffLineColor: '#a5a5a5', barSeparatorColor: '#222222', barNumberColor: '#666666', scoreInfoColor: '#000000' };
}
function paintScore(theme) {
  if (!api) return;
  for (const [name, value] of Object.entries(scoreColors(theme))) api.settings.display.resources[name] = alphaTab.model.Color.fromJson(value);
  api.updateSettings();
}
$('themeToggle').addEventListener('click', () => THEME.toggle());
THEME.onChange(() => { paintScore(); if (api && api.score) api.render(); });
function initAlphaTab() {
  api = new alphaTab.AlphaTabApi($('score'), {
    core: { fontDirectory: '/vendor/alphatab/font/', enableLazyLoading: false },
    display: {
      scale: +$('zoom').value,
      resources: {
        titleFont: '600 26px "Segoe UI", Arial, sans-serif',
        barNumberFont: '11px "Segoe UI", Arial, sans-serif',
        ...scoreColors(),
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
  api.playbackRangeChanged.on(e => showSelection(!!e.playbackRange));
  api.scoreLoaded.on(score => { totalBars = score.masterBars.length; showPosition(1); applyInstrument(); });
  api.playedBeatChanged.on(beat => showPosition(beat.voice.bar.index + 1));
  api.playerReady.on(() => { $('play').disabled = false; $('stop').disabled = false; api.playbackSpeed = speedRatio(); applyVolume(); });
  api.soundFontLoaded.on(() => { $('play').disabled = false; $('stop').disabled = false; });
  api.playerStateChanged.on(e => {
    api.settings.player.scrollMode = e.state === 1 ? alphaTab.ScrollMode.Continuous : alphaTab.ScrollMode.Off;
    api.updateSettings();
  });
  api.playerStateChanged.on(e => { if (e.state === 1) coachDid('play'); $('play').classList.toggle('is-playing', e.state === 1); put($('playLabel'), M(e.state === 1 ? 'player.pause' : 'player.play')); });
  api.error.on(() => { drawFinished(); if (!state.imported) selectTab('ascii'); showError(M(state.imported ? 'error.import_invalid' : 'msg.render')); });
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
  $('editCount').textContent = n ? t('edit.count', { count: n }) : '';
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
  try { data = await call(`/api/jobs/${state.jobId}/beat?slot=${slot}`); } catch (e) { showError(reason(e)); return; }
  if (api) api.pause();
  beatTarget = { slot, upper: b.voice.index === 0 };
  put($('beatWhere'), M('beat.where', { bar: b.voice.bar.index + 1 }));
  $('beatError').hidden = true;
  const box = $('beatStrings'); box.textContent = '';
  const strings = (res.tuning && res.tuning.strings) || [];         // corde 6 (grave) -> corde 1 (aiguë)
  const open = i => strings[i] == null ? '' : noteName(strings[i]);
  for (let i = 5; i >= 0; i--) {                  // corde aiguë en haut, comme sur la tablature
    const label = document.createElement('label');
    const name = document.createElement('span'); name.className = 'name';
    const word = document.createElement('span'); put(word, M('beat.string', { n: 6 - i }));
    const note = document.createElement('small'); put(note, () => open(i)); name.append(word, note);
    const input = document.createElement('input');
    input.type = 'number'; input.inputMode = 'numeric'; input.min = 0; input.max = res.max_fret; input.step = 1;
    input.dataset.index = i; input.value = data.frets[i] == null ? '' : data.frets[i];
    putAttr(input, 'aria-label', () => t('beat.fretAria', { n: 6 - i, note: open(i) }));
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
  } catch (e) { put($('beatError'), reason(e)); $('beatError').hidden = false; }
  finally { $('beatApply').disabled = false; }
});
['undo', 'redo'].forEach(what => $(what).addEventListener('click', async () => {
  if (!state.jobId || state.busy) return;
  try {
    const job = await call(`/api/jobs/${state.jobId}/${what}`, { method: 'POST' });
    keepScroll = $('stage').scrollTop;
    showResult(job, false);
  } catch (e) { showError(reason(e)); }
}));

$('play').addEventListener('click', () => { $('audio').pause(); api.playPause(); });
$('stop').addEventListener('click', () => { api.stop(); showPosition(1); });
const original = $('audio');
const clock = time => `${Math.floor(time / 60)}:${String(Math.floor(time % 60)).padStart(2, '0')}`;
$('origPlay').addEventListener('click', () => {
  if (original.paused) original.play().catch(() => showError(M('msg.original')));
  else original.pause();
});
original.addEventListener('play', () => { if (api) api.pause(); $('origPlay').classList.add('is-playing'); });
['pause', 'ended'].forEach(e => original.addEventListener(e, () => $('origPlay').classList.remove('is-playing')));
original.addEventListener('loadedmetadata', () => { if (isFinite(original.duration)) $('origSeek').max = original.duration; });
original.addEventListener('timeupdate', () => { $('origSeek').value = original.currentTime; $('origTime').textContent = clock(original.currentTime); });
original.addEventListener('emptied', () => { $('origSeek').value = 0; $('origTime').textContent = '0:00'; $('origPlay').classList.remove('is-playing'); });
$('origSeek').addEventListener('input', e => { original.currentTime = +e.target.value; });
// Speed: any whole percentage from 25 to 200, typed or stepped by 5.
function speedRatio() {
  const typed = Math.round(+$('speed').value);
  const percent = Number.isFinite(typed) && typed > 0 ? Math.min(200, Math.max(25, typed)) : 100;
  if (String(percent) !== $('speed').value) $('speed').value = percent;
  return percent / 100;
}
$('speed').addEventListener('change', () => { const ratio = speedRatio(); if (api) api.playbackSpeed = ratio; });

// Volume: kept from one launch to the next; also sets the level of the original recording.
const VOLUME_STORE = 'guitab.volume';
function volumeRatio() { return Math.min(100, Math.max(0, +$('volume').value || 0)) / 100; }
function applyVolume() {
  const ratio = volumeRatio();
  if (api) api.masterVolume = ratio;
  $('audio').volume = ratio;
}
try { const kept = localStorage.getItem(VOLUME_STORE); if (kept != null && kept !== '') $('volume').value = kept; } catch (e) {}
applyVolume();
$('volume').addEventListener('input', () => {
  applyVolume();
  try { localStorage.setItem(VOLUME_STORE, $('volume').value); } catch (e) {}
});
$('metronome').addEventListener('change', e => { if (api) api.metronomeVolume = e.target.checked ? 1 : 0; });
$('tuning').addEventListener('change', showTuningNotes);
$('loop').addEventListener('change', e => { if (api) api.isLooping = e.target.checked; });
// Un passage sélectionné en glissant sur la partition est rejoué en boucle.
function showSelection(selected) {
  $('selClear').hidden = !selected;
  if (!selected) return;
  $('loop').checked = true; api.isLooping = true;
  coachDid('select');
}
function clearSelection() {
  if (!api) return;
  api.playbackRange = null;
  if (api.clearPlaybackRangeHighlight) api.clearPlaybackRangeHighlight();
  $('selClear').hidden = true; $('loop').checked = false; api.isLooping = false;
}
$('selClear').addEventListener('click', clearSelection);
$('zoom').addEventListener('change', e => {
  if (!api || drawing) return;
  api.settings.display.scale = +e.target.value;
  api.updateSettings();
  api.render();
});
$('print').addEventListener('click', () => {
  if (!api) return window.print();
  paintScore('light'); api.print(); paintScore();          // le papier est blanc, quel que soit le thème
});
$('exportMenu').addEventListener('click', ev => { if (ev.target.closest('.menu-list')) $('exportMenu').open = false; });
// le menu s'ouvre du côté où il tient en entier : le bouton peut se trouver à gauche quand la barre passe à la ligne
$('exportMenu').addEventListener('toggle', () => {
  const list = $('exportMenu').querySelector('.menu-list');
  list.style.left = list.style.right = '';
  if (!$('exportMenu').open) return;
  const box = list.getBoundingClientRect();
  if (box.left < 8) { list.style.left = '0'; list.style.right = 'auto'; }
  else if (box.right > innerWidth - 8) { list.style.left = 'auto'; list.style.right = '0'; }
});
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
  put($('focusLabel'), M(on ? 'player.focusExit' : 'player.focus'));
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
// (la bibliothèque « Mes tablatures » est dans library.js)

// ------------------------------------------------------------------ langue
// Listes dont les libellés dépendent de la langue (les valeurs, elles, ne changent pas).
function labelChoices() {
  const tunings = (state.info && state.info.tunings) || [];
  const banks = { gu: 'GeneralUser', ms: 'MuseScore', sv: t('sound.light') };
  [...$('sound').options].forEach(o => {
    const [bank, program] = o.value.split('-');
    o.textContent = `${t(program === '25' ? 'sound.steel' : 'sound.nylon')} · ${banks[bank]}`;
  });
  [...$('capo').options].forEach(o => { if (/^[1-9]$/.test(o.value)) o.textContent = t('capo.fret', { fret: +o.value }); });
  tuningList = tunings;
  [...$('tuning').options].forEach(o => { o.textContent = known('tuning.', o.value) ? t('tuning.' + o.value) : o.value; });
  showTuningNotes();
}
function translateLive() {
  live.forEach((m, el) => { if (el.isConnected || el.dataset.keep) el.textContent = say(m); else live.delete(el); });
  liveAttrs = liveAttrs.filter(a => a.el.isConnected || a.el.dataset.keep);
  liveAttrs.forEach(a => a.el.setAttribute(a.attr, say(a.m)));
}
// Réécrit toute la page dans la langue active, sans rien recharger : la partition ouverte reste en place.
function translatePage() {
  $('lang').value = I18N.lang;
  $('langCode').textContent = I18N.lang.toUpperCase();
  applyI18n(document);
  labelChoices();
  translateLive();
  showSensitivity();
  describeResult();
  describeImported();
  showPosition(shownBar);
  refresh();
}
$('lang').addEventListener('change', () => I18N.setLang($('lang').value));
I18N.onChange(translatePage);

// ------------------------------------------------------------------ démarrage

(async function init() {
  await I18N.init();
  resetDrop();
  put($('playLabel'), M('player.play'));
  put($('focusLabel'), M('player.focus'));
  put($('stepText'), M('progress.preparing'));
  put($('historyEmpty'), M('history.empty'));
  translatePage();
  try { state.info = await call('/api/info'); }
  catch (e) { showError(reason(e)); return; }
  const info = state.info;
  state.defaults = info.defaults;
  info.tunings.forEach(tuning => $('tuning').add(new Option(tuning.id, tuning.id)));
  info.meters.forEach(m => $('meter').add(new Option(m, m)));
  for (let i = 1; i <= 9; i++) $('capo').add(new Option(String(i), String(i)));
  labelChoices();
  put($('maxHint'), M('analysis.maxHint', { minutes: info.max_minutes }));
  if (!info.ffmpeg) {
    $('systemError').hidden = false;
    put($('systemError'), M('system.ffmpeg'));
  }
  let saved = null;
  try { saved = JSON.parse(localStorage.getItem(STORE)); } catch (e) {}
  setOptions({ ...info.defaults, ...(saved && saved.options), ...PER_SONG });
  welcomeIfFirstLaunch(() => { if (info.setup_needed) openSetup(); });
  if (info.version) put($('appVersion'), M('update.version', { version: info.version }));
  updateCheck(false);
  if (saved && saved.sensitivity) setParams({ sensitivity: saved.sensitivity });
  // reprise après un rechargement de la page
  let last = null;
  try { last = localStorage.getItem(STORE_JOB); } catch (e) {}
  if (last && /^[0-9a-f]{12}$/.test(last)) {
    try {
      const job = await call('/api/jobs/' + last);
      if (job.status === 'done') openJob(job, false);
      else if (job.status === 'queued' || job.status === 'running') follow(last);
    } catch (e) { try { localStorage.removeItem(STORE_JOB); } catch (e2) {} }
  }
  refresh();
})();
