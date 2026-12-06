'use strict';
// Bibliothèque « Mes tablatures » : recherche, filtres, tri, import, renommage, export, suppression.
// Les lignes sont construites une fois par chargement ; chercher et filtrer ne font que les masquer,
// ce qui reste fluide avec plusieurs centaines de tablatures.
const STORE_LIBRARY = 'guitab.bibliotheque';
const IMPORT_TYPES = ['gp', 'gp3', 'gp4', 'gp5', 'gpx', 'gp7', 'xml', 'musicxml', 'mxl', 'tex', 'alphatex', 'guitab'];
const LIBRARY_FILTERS = { kind: 'libKind', source: 'libSource', difficulty: 'libDifficulty', sort: 'libSort' };
const LIBRARY_DEFAULTS = { kind: 'all', source: 'all', difficulty: 'all', sort: 'recent' };
const library = { rows: [], order: '', renaming: null, importing: false };

// comparaison sans casse ni accents : « etude » trouve « Étude »
const fold = text => String(text || '').normalize('NFD').replace(/[̀-ͯ]/g, '').toLowerCase();
const isImport = job => job.kind === 'import' || job.origin === 'import';

function libraryFilters() {
  const f = {};
  Object.entries(LIBRARY_FILTERS).forEach(([k, id]) => { f[k] = $(id).value; });
  return f;
}
try {
  const saved = JSON.parse(localStorage.getItem(STORE_LIBRARY)) || {};
  Object.entries(LIBRARY_FILTERS).forEach(([k, id]) => { if ([...$(id).options].some(o => o.value === saved[k])) $(id).value = saved[k]; });
} catch (e) {}

// ------------------------------------------------------------------ liste

function libraryRow(job) {
  const row = { job, key: fold(job.title) };
  const s = job.summary || {};
  const li = row.li = document.createElement('li');
  const what = document.createElement('div'); what.className = 'what';
  const name = row.name = document.createElement('strong'); name.textContent = job.title;
  const meta = document.createElement('small');
  put(meta, () => [
    I18N.date(new Date(job.created * 1000)),
    s.bars != null ? t('history.bars', { count: s.bars }) : '',
    s.meter || '',
    s.key && s.key.tonic != null ? keyName(s.key) : '',
    isImport(job) ? t('library.imported') : '',
  ].filter(Boolean).join(' · '));
  what.append(name, meta);

  const button = (key, ghost) => { const b = document.createElement('button'); b.type = 'button'; b.className = ghost ? 'btn ghost' : 'btn'; put(b, M(key)); return b; };
  const open = button('history.open', false);
  open.addEventListener('click', async () => {
    if (state.busy) return;
    try {
      const full = await call('/api/jobs/' + job.id);
      $('historyDialog').close();
      try { localStorage.setItem(STORE_JOB, job.id); } catch (e) {}
      openJob(full, true);
    } catch (e) { $('historyDialog').close(); showError(reason(e)); }
  });

  const rename = row.rename = button('library.rename', true);
  putAttr(rename, 'aria-label', () => t('library.renameAria', { title: job.title }));
  rename.addEventListener('click', () => library.renaming === row ? saveRename(row) : startRename(row));

  const actions = document.createElement('div'); actions.className = 'actions';
  actions.append(open, rename);
  if (!isImport(job)) {               // une transcription s'emporte sur un autre ordinateur (fichier .guitab)
    const out = document.createElement('button'); out.type = 'button'; out.className = 'btn ghost';
    out.addEventListener('click', () => exportWith(out, job.title, 'guitab', () => fetchBlob(`/api/jobs/${job.id}/file/bundle`)));
    put(out, M('library.export'));
    putAttr(out, 'aria-label', () => t('library.exportAria', { title: job.title }));
    actions.append(out);
  }
  const del = button('history.delete', true);
  putAttr(del, 'aria-label', () => t('history.deleteAria', { title: job.title }));
  del.addEventListener('click', async () => {
    if (del.dataset.sure !== '1') { del.dataset.sure = '1'; put(del, M('history.confirm')); setTimeout(() => { del.dataset.sure = ''; put(del, M('history.delete')); }, 3000); return; }
    try { await call('/api/jobs/' + job.id, { method: 'DELETE' }); } catch (e) { libraryError(reason(e)); return; }
    li.remove();
    library.rows = library.rows.filter(r => r !== row);
    if (state.jobId === job.id) closeScore();
    filterLibrary();
  });
  actions.append(del);
  li.append(what, actions);
  return row;
}

function libraryError(message) {
  put($('libError'), message || null);
  $('libError').hidden = !message;
}

async function loadLibrary() {
  let jobs;
  try { jobs = (await call('/api/jobs')).jobs || []; }
  catch (e) {
    library.rows = []; $('historyList').textContent = '';
    put($('historyEmpty'), reason(e)); $('historyEmpty').hidden = false; $('libNone').hidden = true; put($('libCount'), null);
    return;
  }
  put($('historyEmpty'), M('history.empty'));
  library.renaming = null;
  library.rows = jobs.map(libraryRow);
  library.order = '';
  $('historyList').textContent = '';
  filterLibrary();
}

function filterLibrary() {
  const f = libraryFilters(), query = fold($('libSearch').value.trim());
  try { localStorage.setItem(STORE_LIBRARY, JSON.stringify(f)); } catch (e) {}
  const rows = library.rows;
  const byDate = (a, b) => (b.job.created || 0) - (a.job.created || 0);
  const sorted = [...rows].sort(f.sort === 'title' ? (a, b) => a.key.localeCompare(b.key, I18N.lang, { numeric: true }) || byDate(a, b)
    : f.sort === 'oldest' ? (a, b) => byDate(b, a) : byDate);
  const order = f.sort + ':' + sorted.map(r => r.job.id).join(',');
  if (order !== library.order) {                 // l'ordre n'est refait que s'il change
    library.order = order;
    const fragment = document.createDocumentFragment();
    sorted.forEach(r => fragment.append(r.li));
    $('historyList').append(fragment);
  }
  let shown = 0;
  rows.forEach(r => {
    const s = r.job.summary || {};
    const keep = (!query || r.key.includes(query))
      && (f.kind === 'all' || (f.kind === 'import') === isImport(r.job))
      && (f.source === 'all' || s.source === f.source)
      && (f.difficulty === 'all' || String(s.difficulty) === f.difficulty);
    r.li.hidden = !keep;
    if (keep) shown++;
  });
  const filtered = query !== '' || ['kind', 'source', 'difficulty'].some(k => f[k] !== LIBRARY_DEFAULTS[k]);
  const total = rows.length;
  put($('libCount'), !total ? null : filtered ? M('library.countFiltered', { count: shown, total }) : M('library.count', { count: total }));
  $('libClear').hidden = $('libSearch').value === '';
  $('libReset').hidden = !filtered && f.sort === LIBRARY_DEFAULTS.sort;
  $('historyEmpty').hidden = total > 0;
  $('libNone').hidden = !(total > 0 && shown === 0);
}
function resetLibraryFilters() {
  Object.entries(LIBRARY_FILTERS).forEach(([k, id]) => { $(id).value = LIBRARY_DEFAULTS[k]; });
  $('libSearch').value = '';
  filterLibrary();
  $('libSearch').focus();
}

$('libSearch').addEventListener('input', filterLibrary);
Object.values(LIBRARY_FILTERS).forEach(id => $(id).addEventListener('change', filterLibrary));
$('libClear').addEventListener('click', () => { $('libSearch').value = ''; filterLibrary(); $('libSearch').focus(); });
$('libReset').addEventListener('click', resetLibraryFilters);
$('libResetAll').addEventListener('click', resetLibraryFilters);
// Échap : annule d'abord un renommage, puis vide la recherche, puis ferme la fenêtre
function libraryEscape(ev) {
  if (library.renaming) { cancelRename(); ev.preventDefault(); return; }
  if ($('libSearch').value !== '') { $('libSearch').value = ''; filterLibrary(); $('libSearch').focus(); ev.preventDefault(); }
}
$('historyDialog').addEventListener('keydown', ev => { if (ev.key === 'Escape') libraryEscape(ev); });
$('historyDialog').addEventListener('cancel', libraryEscape);

$('openHistory').addEventListener('click', async () => {
  $('historyEmpty').hidden = true;
  libraryError(null);
  $('libImports').hidden = true; $('libImports').textContent = '';
  $('historyDialog').showModal();
  $('libSearch').focus();
  await loadLibrary();
});

// ------------------------------------------------------------------ renommer

function startRename(row) {
  if (library.renaming) cancelRename();
  library.renaming = row;
  const input = row.input = document.createElement('input');
  input.type = 'text'; input.value = row.job.title; input.maxLength = 200;
  putAttr(input, 'aria-label', M('library.titleAria'));
  input.addEventListener('keydown', ev => { if (ev.key === 'Enter') { ev.preventDefault(); saveRename(row); } });
  row.name.replaceWith(input);
  put(row.rename, M('library.save'));
  input.focus(); input.select();
}
function cancelRename() {
  const row = library.renaming;
  if (!row) return;
  library.renaming = null;
  row.input.replaceWith(row.name);
  put(row.rename, M('library.rename'));
  row.rename.focus();
}
async function saveRename(row) {
  const title = row.input.value.trim();
  if (title === row.job.title) { cancelRename(); return; }
  libraryError(null);
  try {
    const answer = await call('/api/jobs/' + row.job.id, { method: 'PATCH', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ title }) });
    row.job.title = (answer && answer.title) || title;
  } catch (e) { libraryError(reason(e)); row.input.focus(); return; }
  row.name.textContent = row.job.title;
  row.key = fold(row.job.title);
  cancelRename();
  translateLive();                                  // les libellés qui citent le titre
  if (state.jobId === row.job.id) retitle(row.job.title);
  filterLibrary();
}

// ------------------------------------------------------------------ importer
// Un fichier de partition est d'abord lu ici par alphaTab : on sait ainsi qu'il est lisible, et on en tire
// le titre et les repères affichés dans la liste. Un fichier .guitab (export d'un autre Guitab) part tel quel.

function readScore(buffer, extension) {
  const settings = api ? api.settings : new alphaTab.Settings();
  let score;
  if (extension === 'tex' || extension === 'alphatex') {
    const importer = new alphaTab.importer.AlphaTexImporter();
    importer.initFromString(new TextDecoder().decode(buffer), settings);
    score = importer.readScore();
  } else {
    score = alphaTab.importer.ScoreLoader.loadScoreFromBytes(new Uint8Array(buffer), settings);
  }
  let notes = 0;
  for (const track of score.tracks) for (const staff of track.staves) for (const bar of staff.bars)
    for (const voice of bar.voices) for (const beat of voice.beats) notes += beat.notes.filter(n => !n.isTieDestination).length;
  if (!score.masterBars.length || !notes) throw new Error('empty score');
  const first = score.masterBars[0], staff = score.tracks[0].staves[0];
  return {
    title: String(score.title || '').trim(),
    summary: { bpm: score.tempo || null, meter: `${first.timeSignatureNumerator}/${first.timeSignatureDenominator}`,
               bars: score.masterBars.length, notes, capo: (staff && staff.capo) || 0, tuning: null },
  };
}
async function importOne(file) {
  const extension = (/\.([^.]+)$/.exec(file.name) || ['', ''])[1].toLowerCase();
  const plain = file.name.replace(/\.[^.]+$/, '') || file.name;
  if (!IMPORT_TYPES.includes(extension)) throw failure(M('error.import_unsupported'));
  const form = new FormData();
  if (extension === 'guitab') form.append('title', plain);
  else {
    let read;
    try { read = readScore(await file.arrayBuffer(), extension); }
    catch (e) { throw failure(M('error.import_invalid')); }
    form.append('title', read.title || plain);
    form.append('summary', JSON.stringify(read.summary));
  }
  form.append('file', file, file.name);
  return call('/api/import', { method: 'POST', body: form });
}
async function importFiles(files) {
  if (library.importing || !files.length) return;
  library.importing = true;
  $('libImport').disabled = true;
  const list = $('libImports'); list.textContent = ''; list.hidden = false;
  const lines = [...files].map(file => {
    const li = document.createElement('li');
    const name = document.createElement('strong'); name.textContent = file.name;
    const status = document.createElement('span'); put(status, M('library.waiting'));
    li.append(name, status); list.append(li);
    return { file, li, status };
  });
  for (const line of lines) {
    put(line.status, M('library.importing'));
    try { await importOne(line.file); put(line.status, M('library.importDone')); line.li.className = 'done'; }
    catch (e) { put(line.status, reason(e)); line.li.className = 'failed'; }
  }
  library.importing = false;
  $('libImport').disabled = false;
  await loadLibrary();
}
$('libImport').addEventListener('click', () => $('libFile').click());
$('libFile').addEventListener('change', () => { const files = [...$('libFile').files]; $('libFile').value = ''; importFiles(files); });
