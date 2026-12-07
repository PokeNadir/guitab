// Faux serveur Guitab pour travailler sur l'interface sans le moteur d'analyse.
// Sert le dossier web/ et répond aux routes de l'API avec des réponses neutres (codes, jamais de phrases).
//   node web/dev/mock-server.mjs [port]            (8791 par défaut)
// Transcriptions prêtes : 111111111111 (chanson, arrangement), 222222222222 (guitare seule, notes exactes),
// 333333333333 (ancienne analyse, avertissement « legacy »), 444444444444 (tablature importée), plus une centaine
// d'entrées variées pour la bibliothèque (recherche, filtres, import, renommage, export .guitab).
// Un lien contenant « fail » fait échouer l'analyse, « refuse » est refusé d'emblée, « weird » renvoie un
// code d'erreur que l'interface ne connaît pas.
import http from 'node:http';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const HERE = path.dirname(fileURLToPath(import.meta.url));
const ROOT = path.resolve(HERE, '..');
const PORT = +(process.argv[2] || process.env.PORT || 8791);
const fixture = name => fs.readFileSync(path.join(HERE, 'fixtures', name), 'utf8');

const TUNINGS = {
  standard: [40, 45, 50, 55, 59, 64], drop_d: [38, 45, 50, 55, 59, 64], demi_ton: [39, 44, 49, 54, 58, 63],
  ton: [38, 43, 48, 53, 57, 62], dadgad: [38, 45, 50, 55, 57, 62], open_g: [38, 43, 50, 55, 59, 62],
  open_d: [38, 45, 50, 54, 57, 62], baryton: [35, 40, 45, 50, 54, 59],
};
const DEFAULTS = { mode: 'auto', level: 'intermediaire', tuning: 'standard', capo: '0', meter: 'auto', tempo: 'auto',
                   grid: 'auto', octave: 'auto', separate: true, source: 'auto', tracks: '', percussion: true };
const LEVEL_FRETS = { debutant: 5, intermediaire: 9, avance: 14 };
const STEPS = ['queued', 'queued', 'download', 'read', 'tempo', 'separation', 'melody', 'bass', 'accompaniment',
               'notes', 'instruments', 'fine_notes', 'writing'];

// ------------------------------------------------------------------ transcriptions de démonstration
const BASES = {
  song: {
    title: 'Demo Song (full band)', source: 'ensemble', bpm: 167.2, ternary: false, meter: '4/4', capo: 1, tuning: 'standard',
    key: { tonic: 11, major: false }, notes: 412, bars: 48, highest_fret: 9, bar_slots: 16,
    difficulty: { level: 1, attacks_per_second: 3.1, big_jumps: 4, fast_moves: 2 },
    has_percussion: false,
    instruments: [['Singing Voice', 310], ['Guitar (clean)', 842], ['Bass', 401], ['Acoustic Piano', 233],
                  ['Strings', 120], ['Singing Voice (chorus)', 64], ['Synth Pad', 31], ['Chromatic Percussion', 12]],
    voices: { melody_from: 'vocals', bass_from: 'track', octave: 0, melody_notes: 310, bass_notes: 96, lead_notes: 0,
              rolled_chords: 0, harmonics: 0, dead_notes: 0, slurs: 0, slides: 0, dropped: 12 },
    warnings: [{ code: 'beats_unreliable', params: {} }, { code: 'shaky_melody', params: {} }],
    alphatex: fixture('song.alphatex'), ascii: fixture('song.txt'),
  },
  solo: {
    title: 'Demo Solo Guitar', source: 'guitare', bpm: 114, ternary: false, meter: '3/4', capo: 0, tuning: 'dadgad',
    key: { tonic: 2, major: true }, notes: 655, bars: 124, highest_fret: 12, bar_slots: 12,
    difficulty: { level: 2, attacks_per_second: 4.4, big_jumps: 9, fast_moves: 0 },
    has_percussion: true,
    instruments: [['Guitar (clean)', 655], ['Acoustic Piano', 22]],
    voices: { melody_from: null, bass_from: null, octave: null, melody_notes: 0, bass_notes: 0, lead_notes: 214,
              rolled_chords: 18, harmonics: 6, dead_notes: 23, slurs: 31, slides: 5, dropped: 40 },
    warnings: [{ code: 'low_tuning', params: {} }],
    alphatex: fixture('solo.alphatex'), ascii: fixture('solo.txt'),
  },
};
const ALL_WARNINGS = ['beats_fallback', 'beats_missing', 'beats_unreliable', 'separation_failed', 'separation_missing',
                      'tracks_failed', 'shaky_melody', 'low_tuning', 'few_notes'];

function build(job) {
  const base = BASES[job.base], o = job.options;
  const source = o.source === 'auto' ? base.source : o.source;
  const mode = o.mode === 'auto' ? (source === 'guitare' ? 'fidele' : 'fingerstyle') : o.mode;
  const tuningId = o.tuning === 'auto' ? base.tuning : o.tuning;
  const capo = o.capo === 'auto' ? (base.capo || 2) : +o.capo;
  const chosen = o.tracks ? o.tracks.split('|') : [];
  const arranged = mode === 'fingerstyle';
  const warnings = job.warnings || base.warnings;
  return {
    schema: 2, title: job.title || base.title, options: { ...o }, bpm: base.bpm, ternary: o.meter === '6/8' || base.ternary,
    meter: o.meter === 'auto' ? base.meter : o.meter, capo,
    tuning: { id: tuningId, strings: TUNINGS[tuningId], auto: o.tuning === 'auto' },
    key: job.noKey ? null : base.key, notes: base.notes, bars: base.bars, highest_fret: base.highest_fret,
    difficulty: { ...base.difficulty, level: { debutant: 0, intermediaire: 1, avance: 2 }[o.level] },
    start_time: 0.42, separated: true, source, mode_used: mode, has_percussion: base.has_percussion,
    instruments: base.instruments.map(([name, notes]) => ({ name, notes, selected: !chosen.length || chosen.includes(name) })),
    voices: arranged
      ? { ...BASES.song.voices, melody_from: source === 'ensemble' ? 'vocals' : 'instruments', bass_from: source === 'ensemble' ? 'track' : 'harmony' }
      : { ...BASES.solo.voices, dead_notes: o.percussion ? BASES.solo.voices.dead_notes : 0 },
    edits: job.edits, can_undo: job.undo.length > 0, can_redo: job.redo.length > 0,
    bar_slots: base.bar_slots, max_fret: Math.min(20, capo + LEVEL_FRETS[o.level]),
    warnings, ascii: base.ascii, alphatex: base.alphatex,
  };
}
function newJob(id, base, extra = {}) {
  return { id, base, options: { ...DEFAULTS }, params: { sensitivity: 0.5, start: null, end: null }, created: Date.now() / 1000,
           origin: 'file', edits: 0, undo: [], redo: [], beats: {}, status: 'done', ...extra };
}
const jobs = new Map();
function reset() {
  jobs.clear();
  jobs.set('111111111111', newJob('111111111111', 'song', { created: Date.now() / 1000 - 3600, origin: 'youtube',
    options: { ...DEFAULTS, capo: 'auto' } }));
  jobs.set('222222222222', newJob('222222222222', 'solo', { created: Date.now() / 1000 - 86400 * 3,
    options: { ...DEFAULTS, tuning: 'auto' } }));
  jobs.set('333333333333', newJob('333333333333', 'song', { created: Date.now() / 1000 - 86400 * 40, noKey: true,
    title: 'An older transcription with a rather long title that has to wrap or be cut somewhere — live version, remastered',
    warnings: [...ALL_WARNINGS.map(code => ({ code, params: {} })), { code: 'legacy', params: { text: '(legacy) Sentence kept from an old analysis, shown as is.' } },
               { code: 'code_from_the_future', params: {} }] }));
  jobs.set('444444444444', newImport('444444444444', 'Imported demo (alphaTex)', { created: Date.now() / 1000 - 1800 }));
  if (!process.env.MOCK_SMALL) library();
}
reset();

const IMPORT_TYPES = ['gp', 'gp3', 'gp4', 'gp5', 'gpx', 'gp7', 'xml', 'musicxml', 'mxl', 'tex', 'alphatex', 'guitab'];
function newImport(id, title, extra = {}) {
  return { id, kind: 'import', title, created: Date.now() / 1000, origin: 'import', format: 'alphatex', status: 'done',
           content: Buffer.from(BASES.solo.alphatex, 'utf8'),
           summary: { bpm: 114, meter: '3/4', notes: 655, bars: 124, capo: 0, tuning: null }, ...extra };
}
// une centaine d'entrées vraisemblables, toujours les mêmes d'un lancement à l'autre
function library() {
  const titles = ['Étude en mi mineur', 'Señorita', 'Für Elise', 'さくらさくら', 'Blackbird', 'Canon in D', 'Asturias', 'Lágrima', 'Romance anonyme',
    'Über den Wolken', 'Garota de Ipanema', 'Wonderwall', 'Hotel California (intro)', 'Clair de lune', 'Tears in Heaven', 'La Bohème', 'Entre dos aguas',
    'Chega de Saudade', 'Nuvole bianche', 'Recuerdos de la Alhambra', 'Dust in the Wind', 'Ständchen', '千本桜', 'Here Comes the Sun', 'Le Sud',
    'Capricho árabe', 'Tico-Tico no Fubá', 'Mad World', 'Greensleeves', 'Élégie'];
  const takes = ['', ' (live)', ' — acoustic cover', ' v2'];
  let seed = 7;
  const rnd = n => { seed = (seed * 1103515245 + 12345) & 0x7fffffff; return seed % n; };
  for (let i = 0; i < 116; i++) {
    const id = (0x500000000000 + i * 4099).toString(16).padStart(12, '0');
    const title = titles[i % titles.length] + takes[Math.floor(i / titles.length) % takes.length];
    const created = Date.now() / 1000 - 7200 - i * 86400 * 2.3 - rnd(40000);
    if (i % 5 === 3) { jobs.set(id, newImport(id, title, { created, format: ['gp', 'musicxml', 'alphatex'][i % 3] === 'alphatex' ? 'alphatex' : 'alphatex' })); continue; }
    const base = i % 3 === 1 ? 'solo' : 'song';
    jobs.set(id, newJob(id, base, { title, created, origin: i % 2 ? 'youtube' : 'file', noKey: i % 7 === 0, edits: i % 9 === 0 ? 3 : 0,
      options: { ...DEFAULTS, level: ['debutant', 'intermediaire', 'avance'][rnd(3)], source: i % 11 === 5 ? 'piano' : 'auto' } }));
  }
}
const publicJob = job => job.kind === 'import'
  ? { status: 'done', id: job.id, kind: 'import', title: job.title, created: job.created, format: job.format,
      file: `/api/jobs/${job.id}/file/imported`, summary: job.summary, audio: false, can_reanalyze: false }
  : ({ status: 'done', id: job.id, result: build(job), params: job.params, audio: true, can_reanalyze: true });
const meta = job => {
  if (job.kind === 'import') {
    return { id: job.id, title: job.title, created: job.created, origin: 'import', kind: 'import', params: null, options: null, audio: false,
             summary: { bpm: null, meter: null, notes: null, bars: null, capo: null, key: null, tuning: null, source: null, mode_used: null,
                        difficulty: null, edits: null, duration: null, ...job.summary } };
  }
  const r = build(job);
  return { id: job.id, title: r.title, created: job.created, origin: job.origin, kind: 'transcription', params: job.params, options: r.options,
           summary: { bpm: r.bpm, meter: r.meter, notes: r.notes, bars: r.bars, capo: r.capo, key: r.key, tuning: r.tuning.id, source: r.source,
                      mode_used: r.mode_used, difficulty: r.difficulty.level, edits: r.edits, duration: 187.4 }, audio: true };
};
// formulaire multipart complet, fichiers compris : { champs, fichiers: [{ name, filename, data }] }
function multipart(buffer, contentType) {
  const boundary = (/boundary=(?:"([^"]+)"|([^;]+))/.exec(contentType || '') || []).slice(1).find(Boolean);
  const out = { fields: {}, files: [] };
  if (!boundary) return out;
  const text = buffer.toString('latin1');
  for (const part of text.split('--' + boundary).slice(1, -1)) {
    const cut = part.indexOf('\r\n\r\n');
    if (cut < 0) continue;
    const head = part.slice(0, cut), body = Buffer.from(part.slice(cut + 4, part.length - 2), 'latin1');
    const name = (/name="([^"]*)"/.exec(head) || [])[1];
    const filename = (/filename="([^"]*)"/.exec(head) || [])[1];
    if (filename !== undefined) out.files.push({ name, filename: Buffer.from(filename, 'latin1').toString('utf8'), data: body });
    else if (name) out.fields[name] = body.toString('utf8');
  }
  return out;
}

// ------------------------------------------------------------------ outils HTTP
const TYPES = { '.html': 'text/html; charset=utf-8', '.js': 'text/javascript; charset=utf-8', '.mjs': 'text/javascript; charset=utf-8',
                '.css': 'text/css; charset=utf-8', '.json': 'application/json; charset=utf-8', '.svg': 'image/svg+xml',
                '.png': 'image/png', '.woff': 'font/woff', '.woff2': 'font/woff2', '.otf': 'font/otf', '.ttf': 'font/ttf',
                '.sf2': 'application/octet-stream', '.sf3': 'application/octet-stream', '.txt': 'text/plain; charset=utf-8' };
function json(res, status, data) {
  res.writeHead(status, { 'Content-Type': 'application/json; charset=utf-8', 'Cache-Control': 'no-store' });
  res.end(JSON.stringify(data));
}
const fail = (res, status, code, params = {}) => json(res, status, { detail: { code, params } });
function readBody(req) {
  return new Promise(resolve => {
    const chunks = [];
    req.on('data', c => chunks.push(c));
    req.on('end', () => resolve(Buffer.concat(chunks)));
  });
}
// champs d'un formulaire multipart (les fichiers sont ignorés)
function fields(buffer) {
  const out = {};
  const text = buffer.toString('latin1');
  for (const m of text.matchAll(/name="(\w+)"\r\n\r\n([^\r]*)\r\n/g)) out[m[1]] = Buffer.from(m[2], 'latin1').toString('utf8');
  return out;
}
function options(form, previous) {
  const o = { ...previous };
  for (const k of Object.keys(DEFAULTS)) {
    if (!(k in form)) continue;
    o[k] = typeof DEFAULTS[k] === 'boolean' ? ['1', 'true', 'on', 'oui'].includes(String(form[k]).toLowerCase()) : String(form[k]);
  }
  if (!TUNINGS[o.tuning] && o.tuning !== 'auto') o.tuning = 'standard';
  if (!LEVEL_FRETS[o.level]) o.level = 'intermediaire';
  return o;
}
function serveFile(req, res, pathname) {
  const rel = decodeURIComponent(pathname === '/' ? '/index.html' : pathname);
  const file = path.resolve(ROOT, '.' + rel);
  if (!file.startsWith(ROOT + path.sep) || !fs.existsSync(file) || !fs.statSync(file).isFile()) {
    res.writeHead(404, { 'Content-Type': 'text/plain' }); res.end('not found'); return;
  }
  res.writeHead(200, { 'Content-Type': TYPES[path.extname(file).toLowerCase()] || 'application/octet-stream',
                       'Content-Length': fs.statSync(file).size, 'Cache-Control': 'no-cache' });
  fs.createReadStream(file).pipe(res);
}
function defaultBeat(slot) {           // cases d'un temps, corde 6 -> corde 1
  return [[null, null, 7, null, 8, null], [0, null, null, 2, null, 3], [null, 3, null, null, null, null]][slot % 3];
}

// ------------------------------------------------------------------ API
let counter = 0;
async function api(req, res, url) {
  const parts = url.pathname.split('/').filter(Boolean);            // api, jobs, id, action…
  const method = req.method;

  if (url.pathname === '/api/info' && method === 'GET') {
    return json(res, 200, { app: 'guitab', version: '0.1.4', ffmpeg: !url.searchParams.has('noffmpeg') && !process.env.MOCK_NO_FFMPEG, separation: true,
      mesures: true, gpu: false, max_minutes: 12,
      tunings: [...Object.entries(TUNINGS).map(([id, strings]) => ({ id, strings })), { id: 'auto' }],
      meters: ['2/4', '3/4', '4/4', '6/8', '9/8', '12/8'], defaults: { ...DEFAULTS } });
  }
  // mise à jour : ?update dans l'adresse de la page (transmis par le Referer) en propose une
  if (url.pathname === '/api/update' && method === 'GET') {
    const offered = /[?&]update/.test(req.headers.referer || '');
    return json(res, 200, { current: '0.1.4', latest: offered ? '0.2.0' : '0.1.4', available: offered, can_install: !/update=manual/.test(req.headers.referer || ''),
      installed: null, page: 'https://example.com/releases', error: null });
  }
  if (url.pathname === '/api/update/install' && method === 'POST') return json(res, 200, { installed: '0.2.0' });
  if (url.pathname === '/api/update/restart' && method === 'POST') return json(res, 200, { restarting: true });
  if (url.pathname === '/api/mock/reset' && method === 'POST') { reset(); return json(res, 200, { ok: true }); }

  if (url.pathname === '/api/transcribe' && method === 'POST') {
    const form = fields(await readBody(req));
    const link = form.url || '';
    if (link.includes('refuse')) return fail(res, 400, 'yt_invalid');
    if (link.includes('weird')) return fail(res, 400, 'code_from_the_future', { anything: 1 });
    if (link.includes('toolong')) return fail(res, 400, 'too_long', { max_minutes: 12 });
    const id = (++counter).toString(16).padStart(12, 'a');
    jobs.set(id, newJob(id, link.includes('solo') ? 'solo' : 'song', {
      status: 'running', polls: 0, failing: link.includes('fail'), origin: link ? 'youtube' : 'file',
      title: link ? 'Demo from a link' : 'Demo from a file', options: options(form, DEFAULTS),
      params: { sensitivity: +form.sensitivity || 0.5, start: null, end: null } }));
    return json(res, 200, { id });
  }
  if (url.pathname === '/api/import' && method === 'POST') {
    const form = multipart(await readBody(req), req.headers['content-type']);
    const upload = form.files.find(f => f.name === 'file');
    if (!upload) return fail(res, 400, 'no_source');
    const extension = (/\.([^.]+)$/.exec(upload.filename) || ['', ''])[1].toLowerCase();
    if (!IMPORT_TYPES.includes(extension)) return fail(res, 415, 'import_unsupported');
    if (upload.data.length > 20 * 1024 * 1024) return fail(res, 413, 'import_too_big', { max_mb: 20 });
    if (!upload.data.length) return fail(res, 422, 'import_invalid');
    let summary = {};
    try { summary = JSON.parse(form.fields.summary || '{}'); } catch (e) { return fail(res, 422, 'import_invalid'); }
    const title = (form.fields.title || '').trim() || upload.filename.replace(/\.[^.]+$/, '');
    const id = (0x900000000000 + (++counter)).toString(16).padStart(12, '0');
    if (extension === 'guitab') jobs.set(id, newJob(id, 'song', { title, origin: 'file' }));       // un export redevient une transcription
    else jobs.set(id, newImport(id, title, { format: extension, content: upload.data, summary: { tuning: null, ...summary } }));
    return json(res, 200, { id });
  }
  if (url.pathname === '/api/jobs' && method === 'GET') {
    const done = [...jobs.values()].filter(j => j.status === 'done').sort((a, b) => b.created - a.created);
    return json(res, 200, { jobs: url.searchParams.has('empty') ? [] : done.map(meta) });
  }

  if (parts[1] !== 'jobs' || !parts[2]) return fail(res, 404, 'not_found');
  const id = parts[2], action = parts[3];
  if (!/^[0-9a-f]{12}$/.test(id)) return fail(res, 404, 'not_found');
  const job = jobs.get(id);

  if (!action && method === 'GET') {
    if (!job) return fail(res, 404, 'job_gone');
    if (job.status === 'running') {
      const i = job.polls++;
      if (job.failing && i >= 3) { jobs.delete(id); return json(res, 200, { status: 'error', error: { code: 'yt_unavailable', params: {} } }); }
      if (i >= STEPS.length) { job.status = 'done'; return json(res, 200, publicJob(job)); }
      return json(res, 200, { status: i < 2 ? 'queued' : 'running', step: STEPS[i], progress: +(i / STEPS.length).toFixed(2), ahead: i === 0 ? 2 : 0 });
    }
    if (job.status === 'cancelled') { jobs.delete(id); return json(res, 200, { status: 'cancelled', error: '' }); }
    return json(res, 200, publicJob(job));
  }
  if (!action && method === 'DELETE') { jobs.delete(id); return json(res, 200, { ok: true }); }
  if (!job) return fail(res, 404, 'job_gone');
  if (!action && method === 'PATCH') {
    let data;
    try { data = JSON.parse((await readBody(req)).toString('utf8')); } catch (e) { return fail(res, 400, 'bad_title'); }
    const title = typeof data.title === 'string' ? data.title.trim() : '';
    if (!title || title.length > 200) return fail(res, 400, 'bad_title');
    job.title = title;
    return json(res, 200, { id, title });
  }
  if (action === 'file' && method === 'GET' && parts[4] === 'imported') {
    if (job.kind !== 'import') return fail(res, 404, 'file_not_found');
    res.writeHead(200, { 'Content-Type': /^(tex|alphatex)$/.test(job.format) ? TYPES['.txt'] : 'application/octet-stream', 'Cache-Control': 'no-store' });
    return res.end(job.content);
  }
  if (action === 'file' && method === 'GET' && parts[4] === 'bundle') {
    if (job.kind === 'import') return fail(res, 409, 'imported_tab');
    res.writeHead(200, { 'Content-Type': 'application/octet-stream', 'Content-Disposition': 'attachment; filename="demo.guitab"' });
    return res.end(Buffer.from('GUITAB-BUNDLE ' + id));
  }
  if (job.kind === 'import') return fail(res, 409, 'imported_tab');

  if (action === 'options' && method === 'POST') {
    job.options = options(fields(await readBody(req)), job.options);
    if (job.options.tuning === 'baryton' && job.options.level === 'debutant') return fail(res, 422, 'no_playable_notes');
    Object.assign(job, { edits: 0, undo: [], redo: [], beats: {} });
    return json(res, 200, publicJob(job));
  }
  if (action === 'beat' && method === 'GET') {
    const slot = +url.searchParams.get('slot') || 0;
    return json(res, 200, { slot, frets: job.beats[slot] || defaultBeat(slot) });
  }
  if (action === 'edit' && method === 'POST') {
    let data;
    try { data = JSON.parse((await readBody(req)).toString('utf8')); } catch (e) { return fail(res, 400, 'bad_edit'); }
    const max = build(job).max_fret;
    if (!Array.isArray(data.frets) || data.frets.length !== 6) return fail(res, 422, 'edit_string_count');
    if (data.frets.some(f => f != null && (f < 0 || f > max))) return fail(res, 422, 'edit_fret_range', { max_fret: max });
    if (data.frets.every(f => f == null)) return fail(res, 422, 'edit_empty_tab');      // (le vrai serveur ne refuse que la dernière note)
    job.undo.push(JSON.stringify(job.beats)); job.redo = [];
    job.beats[data.slot] = data.frets; job.edits++;
    return json(res, 200, publicJob(job));
  }
  if (action === 'undo' && method === 'POST') {
    if (job.undo.length) { job.redo.push(JSON.stringify(job.beats)); job.beats = JSON.parse(job.undo.pop()); job.edits = Math.max(0, job.edits - 1); }
    return json(res, 200, publicJob(job));
  }
  if (action === 'redo' && method === 'POST') {
    if (job.redo.length) { job.undo.push(JSON.stringify(job.beats)); job.beats = JSON.parse(job.redo.pop()); job.edits++; }
    return json(res, 200, publicJob(job));
  }
  if (action === 'reanalyze' && method === 'POST') {
    if (job.status === 'running') return fail(res, 409, 'already_running');
    const form = fields(await readBody(req));
    Object.assign(job, { status: 'running', polls: 2, options: options(form, job.options), edits: 0, undo: [], redo: [], beats: {},
                         params: { sensitivity: +form.sensitivity || 0.5, start: null, end: null } });
    return json(res, 200, { id });
  }
  if (action === 'cancel' && method === 'POST') {
    if (job.status === 'running') job.status = 'cancelled';
    return json(res, 200, { ok: true });
  }
  if (action === 'file' && method === 'GET') {
    const kind = parts[4], r = build(job);
    if (kind === 'txt') { res.writeHead(200, { 'Content-Type': TYPES['.txt'], 'Content-Disposition': 'attachment; filename="tab.txt"' }); return res.end(r.ascii); }
    if (kind === 'midi') { res.writeHead(200, { 'Content-Type': 'audio/midi', 'Content-Disposition': 'attachment; filename="tab.mid"' }); return res.end(Buffer.from('MThd')); }
    return fail(res, 404, 'file_not_found');
  }
  return fail(res, 404, 'not_found');
}

http.createServer(async (req, res) => {
  const url = new URL(req.url, 'http://localhost');
  try {
    if (url.pathname.startsWith('/api/')) await api(req, res, url);
    else serveFile(req, res, url.pathname);
  } catch (e) {
    console.error(e);
    if (!res.headersSent) fail(res, 500, 'internal');
  }
}).listen(PORT, '127.0.0.1', () => console.log(`Guitab (faux serveur) : http://127.0.0.1:${PORT}`));
