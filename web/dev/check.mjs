// Vérification de l'interface dans les six langues, sur le faux serveur, avec Chrome sans fenêtre.
//   node web/dev/check.mjs [langue ...]         (toutes par défaut)
// Lance mock-server.mjs et Chrome, parcourt l'interface (accueil, analyse, partition, réglages, retouche,
// historique, aide, erreurs, changement de langue) en 1440×900 et 390×844, et relève : exceptions et erreurs
// de console, clés de traduction manquantes, restes de français, débordements. Captures dans dev/shots/.
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { spawn, spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';

const HERE = path.dirname(fileURLToPath(import.meta.url));
const SHOTS = path.join(HERE, 'shots');
const PORT = 8791, DEBUG = 9444, BASE = `http://127.0.0.1:${PORT}/`;
const CHROME = process.env.CHROME || 'C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe';
const LANGS = ['fr', 'en', 'es', 'pt', 'de', 'ja'];
const only = process.argv.slice(2);
const sleep = ms => new Promise(r => setTimeout(r, ms));
fs.mkdirSync(SHOTS, { recursive: true });

// ------------------------------------------------------------------ contrôle des fichiers de traduction
const dicts = Object.fromEntries(LANGS.map(l => [l, JSON.parse(fs.readFileSync(path.join(HERE, '..', 'i18n', l + '.json'), 'utf8'))]));
const problems = [];
const base = k => k.replace(/\.(zero|one|two|few|many|other)$/, '');
const holes = s => [...String(s).matchAll(/\{(\w+)\}/g)].map(m => m[1]).sort().join(',');
{
  const reference = new Set(Object.keys(dicts.fr).map(base));
  for (const l of LANGS) {
    const mine = new Set(Object.keys(dicts[l]).map(base));
    for (const k of reference) if (!mine.has(k) && !k.startsWith('key.tonics')) problems.push(`${l} : clé absente ${k}`);
    for (const k of mine) if (!reference.has(k) && !k.startsWith('key.tonics')) problems.push(`${l} : clé en trop ${k}`);
    for (const [k, v] of Object.entries(dicts[l])) {
      if (typeof v !== 'string') problems.push(`${l} : ${k} n'est pas un texte`);
      const ref = dicts.fr[k] ?? dicts.fr[base(k) + '.other'];
      if (ref !== undefined && holes(ref) !== holes(v) && !(k.endsWith('.one') && holes(v) === '')) problems.push(`${l} : ${k} n'a pas les mêmes {valeurs} que le français`);
      if (dicts[l][base(k) + '.one'] === undefined && dicts[l][base(k) + '.other'] !== undefined && l !== 'ja') problems.push(`${l} : ${base(k)} sans forme « one »`);
    }
    for (const k of ['notes', 'key.tonics', 'key.tonicsMinor']) if (dicts[l][k] && dicts[l][k].split(' ').length !== 12) problems.push(`${l} : ${k} doit compter 12 noms`);
  }
  // toute clé citée dans la page ou le code doit exister ; toute clé du fichier doit servir
  const html = fs.readFileSync(path.join(HERE, '..', 'index.html'), 'utf8');
  const js = ['app.js', 'i18n.js', 'library.js', 'setup.js', 'update.js', 'export.js', 'welcome.js'].map(f => fs.readFileSync(path.join(HERE, '..', f), 'utf8')).join('\n');
  const used = new Set();
  for (const m of html.matchAll(/data-i18n="([^"]+)"/g)) used.add(m[1]);
  for (const m of html.matchAll(/data-i18n-attr="([^"]+)"/g)) m[1].split(',').forEach(p => used.add(p.split(':')[1].trim()));
  for (const m of js.matchAll(/'([a-z]+(?:\.[A-Za-z0-9_]+)+)'/g)) used.add(m[1]);
  const prefixes = [...js.matchAll(/'([a-z]+(?:\.[A-Za-z0-9_]+)*\.)'/g)].map(m => m[1]);        // clés composées : 'step.' + code
  for (const k of used) if (/^[a-z]+\./.test(k) && !reference.has(k) && !/\.(json|js|sf2|sf3)$/.test(k) && !k.startsWith('guitab.') && !k.startsWith('key.tonics')) problems.push(`clé utilisée mais absente : ${k}`);
  for (const k of reference) if (!used.has(k) && !prefixes.some(p => k.startsWith(p)) && k !== 'notes') problems.push(`clé jamais utilisée : ${k}`);
}
console.log('Clés par langue : ' + LANGS.map(l => `${l} ${Object.keys(dicts[l]).length}`).join(', '));
console.log(problems.length ? 'FICHIERS DE TRADUCTION :\n  ' + problems.join('\n  ') : 'Fichiers de traduction : cohérents.');

// ------------------------------------------------------------------ serveur et navigateur
const server = spawn(process.execPath, [path.join(HERE, 'mock-server.mjs'), String(PORT)], { stdio: 'ignore' });
const profile = fs.mkdtempSync(path.join(os.tmpdir(), 'guitab-check-'));
const chrome = spawn(CHROME, ['--headless=new', `--remote-debugging-port=${DEBUG}`, `--user-data-dir=${profile}`, '--no-first-run',
  '--no-default-browser-check', '--mute-audio', '--autoplay-policy=no-user-gesture-required', 'about:blank'], { stdio: 'ignore' });
function stop() {
  try { server.kill(); } catch (e) {}
  if (process.platform === 'win32') spawnSync('taskkill', ['/PID', String(chrome.pid), '/T', '/F'], { stdio: 'ignore' });
  else try { chrome.kill(); } catch (e) {}
}
process.on('exit', stop);
process.on('SIGINT', () => process.exit(1));

async function waitFor(url, tries = 60) {
  for (let i = 0; i < tries; i++) { try { const r = await fetch(url); if (r.ok) return r; } catch (e) {} await sleep(250); }
  throw new Error('pas de réponse de ' + url);
}
await waitFor(BASE + 'api/info');
await waitFor(`http://127.0.0.1:${DEBUG}/json/version`);
const target = await (await fetch(`http://127.0.0.1:${DEBUG}/json/new?about:blank`, { method: 'PUT' })).json();
const ws = new WebSocket(target.webSocketDebuggerUrl);
await new Promise(r => ws.addEventListener('open', r));
let seq = 0, where = '';
const pending = new Map();
const logs = [];          // tout ce qui ne devrait pas apparaître
const alphatab = [];      // remarques de la bibliothèque de partition (mise en page), sans rapport avec la traduction
const expected = [];      // refus voulus par le scénario (400, 404, 422)
ws.addEventListener('message', ev => {
  const m = JSON.parse(ev.data);
  if (m.id && pending.has(m.id)) { pending.get(m.id)(m); pending.delete(m.id); }
  if (m.method === 'Runtime.exceptionThrown') logs.push(`${where} EXCEPTION ${m.params.exceptionDetails.exception?.description || m.params.exceptionDetails.text}`);
  if (m.method === 'Runtime.consoleAPICalled' && ['error', 'warning', 'assert'].includes(m.params.type)) {
    const line = `${where} console.${m.params.type} ${m.params.args.map(a => a.value ?? a.description).join(' ')}`;
    (line.includes('[AlphaTab]') ? alphatab : logs).push(line);
  }
  if (m.method === 'Log.entryAdded' && ['error', 'warning'].includes(m.params.entry.level)) {
    const e = m.params.entry, line = `${where} ${e.source} ${e.text} ${e.url || ''}`;
    (e.text.includes('[AlphaTab]') ? alphatab : /\/api\//.test(e.url || '') && /status of 4\d\d/.test(e.text) ? expected : logs).push(line);
  }
});
const send = (method, params = {}) => new Promise(r => { const id = ++seq; pending.set(id, r); ws.send(JSON.stringify({ id, method, params })); });
async function evaluate(expression) {
  const r = await send('Runtime.evaluate', { expression, awaitPromise: true, returnByValue: true });
  if (r.result?.exceptionDetails) logs.push(`${where} EVAL ${r.result.exceptionDetails.exception?.description || r.result.exceptionDetails.text} << ${expression.slice(0, 80)}`);
  return r.result?.result?.value;
}
await send('Page.enable'); await send('Runtime.enable'); await send('Log.enable');
async function until(expression, timeout = 15000) {
  const end = Date.now() + timeout;
  while (Date.now() < end) { if (await evaluate(expression)) return true; await sleep(150); }
  return false;
}

const DEVICES = {
  desk: { width: 1440, height: 900, deviceScaleFactor: 1, mobile: false },
  phone: { width: 390, height: 844, deviceScaleFactor: 2, mobile: true },
};
// mots français qui n'existent dans aucune des cinq autres langues de l'interface
const FRENCH = ['Réglages', 'Accordage', 'Capodastre', 'Mesure', 'Vitesse', 'Annuler', 'Fermer', 'Ouvrir', 'Supprimer', 'morceau', 'guitare',
  'Débutant', 'Automatique', 'Tonalité', 'Difficulté', 'Imprimer', 'Boucle', 'Métronome', 'Taille', 'retouche', 'Appliquer', 'mélodie',
  'fichier', 'Créer', 'Hauteur', 'Précision', 'Sensibilité', 'Rythme', 'Début', 'Chant', 'Cuivres', 'Rétablir', 'Lecture', 'noire', 'case',
  'corde', 'une', 'pour', 'dans', 'avec', 'vous', 'votre', 'Aide', 'Aucune', 'Mes', 'Moyen', 'Avancé', 'Nouveau', 'Plus', 'Exporter', 'Texte',
  'Partition', 'Niveau', 'Son', 'Notes exactes', 'Préparation', 'Mise à jour', 'facile', 'moyenne', 'élevée', 'sans', 'Mo'];
const ALLOWED = { en: ['case', 'Lecture', 'Partition', 'pour', 'Son', 'Plus', 'Aide', 'sans', 'Mo', 'une'], es: ['Son', 'Plus', 'Mo'], pt: ['Son', 'Plus', 'Mo', 'case'],
                  de: ['Niveau', 'Plus', 'Partition', 'Son', 'Mo'], ja: [] };

// Contrôle fait dans la page : débordements, textes coupés, clés brutes, restes de français.
const audit = (lang) => `(() => {
  const out = [], vw = innerWidth;
  const seen = el => { const r = el.getBoundingClientRect(), cs = getComputedStyle(el); return r.width > 0 && r.height > 0 && cs.visibility !== 'hidden' && !el.closest('[hidden]'); };
  const name = el => el.tagName.toLowerCase() + (el.id ? '#' + el.id : '') + (el.className && typeof el.className === 'string' ? '.' + el.className.trim().split(/\\s+/).join('.') : '') + ' « ' + (el.textContent || '').trim().slice(0, 40) + ' »';
  if (document.documentElement.scrollWidth > vw + 1) out.push('page plus large que l\\'écran : ' + document.documentElement.scrollWidth + ' > ' + vw);
  const panel = document.getElementById('panel').getBoundingClientRect();
  const modal = document.querySelector('dialog[open]');
  const scope = modal ? 'dialog[open], dialog[open] *' : '.topbar *, .scorebar *, .panel *, .welcome *, .working *, .songstrip *, .editstrip *, .fixes *, .notice, .legend, .songtitle';
  for (const el of document.querySelectorAll(scope)) {
    if (!seen(el) || el.closest('.visually-hidden') || el.closest('.menu-list')) continue;
    if (el.closest('.panel') && panel.right <= 1) continue;                  // panneau replié hors de l'écran
    const r = el.getBoundingClientRect();
    if (r.right > vw + 1 || r.left < -1) out.push('dépasse de l\\'écran (' + Math.round(r.left) + '…' + Math.round(r.right) + ') : ' + name(el));
    if (modal) { const d = modal.getBoundingClientRect(); if (el !== modal && (r.right > d.right + 1 || r.left < d.left - 1)) out.push('dépasse de la fenêtre : ' + name(el)); }
  }
  for (const el of document.querySelectorAll('button, .btn, .seg label, .chip, summary, legend, .label, h1, h2, h3, .toggle, .check-line, .lbl')) {
    if (!seen(el) || el.id === 'fileName' || el.closest('#score, .history .what, .position, .visually-hidden') || el.querySelector('#fileName')) continue;
    if (el.closest('.panel') && panel.right <= 1) continue;
    if (el.scrollWidth > el.clientWidth + 1 && getComputedStyle(el).overflowX !== 'visible') out.push('texte coupé : ' + name(el));
  }
  for (const d of document.querySelectorAll('dialog[open]')) if (d.scrollWidth > d.clientWidth + 1) out.push('fenêtre trop large : #' + d.id);
  // textes de toute la page (visibles ou non), hors contenu qui ne se traduit pas
  const texts = [];
  const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
  for (let n = walker.nextNode(); n; n = walker.nextNode()) {
    const p = n.parentElement;
    if (!p || p.closest('script, style, svg, #score, #ascii, #title, #lang, .history strong, .lib-imports strong, #langCode, #warnings')) continue;
    const s = n.nodeValue.trim(); if (s) texts.push(s);
  }
  for (const el of document.querySelectorAll('[aria-label], [title], [placeholder]')) {
    if (el.closest('#score, .history')) continue;
    for (const a of ['aria-label', 'title', 'placeholder']) if (el.getAttribute(a)) texts.push(el.getAttribute(a));
  }
  for (const li of document.querySelectorAll('#warnings li')) if (!li.textContent.startsWith('(legacy)')) texts.push(li.textContent);
  for (const s of texts) {
    if (/^[a-z]+(\\.[A-Za-z0-9_]+)+$/.test(s)) out.push('clé non traduite : ' + s);
    if (/\\{\\w+\\}/.test(s)) out.push('valeur non remplacée : ' + s.slice(0, 60));
    if (/undefined|NaN|\\[object/.test(s)) out.push('valeur cassée : ' + s.slice(0, 60));
  }
  const lang = ${JSON.stringify(lang)};
  if (lang !== 'fr') {
    const words = ${JSON.stringify(FRENCH)}.filter(w => !(${JSON.stringify(ALLOWED)}[lang] || []).includes(w));
    for (const s of texts) for (const w of words) {
      if (new RegExp('(^|[^\\\\p{L}])' + w + '($|[^\\\\p{L}])', 'u').test(s)) out.push('français : « ' + w + ' » dans « ' + s.slice(0, 50) + ' »');
    }
  }
  return [...new Set(out)];
})()`;

const report = {};
async function shot(name) {
  const r = await send('Page.captureScreenshot', { format: 'png' });
  if (r.result?.data) fs.writeFileSync(path.join(SHOTS, name + '.png'), Buffer.from(r.result.data, 'base64'));
}

async function run(lang, device) {
  const tag = `${lang}-${device}`, issues = [], notes = [];
  report[tag] = { issues, notes };
  const phone = device === 'phone';
  const step = async (name, { picture = true } = {}) => {
    where = `[${tag} ${name}]`;
    await sleep(120);
    for (const i of await evaluate(audit(lang)) || ['contrôle impossible']) issues.push(`${name} : ${i}`);
    if (picture) await shot(`${tag}-${name}`);
  };
  const expect = (ok, what) => { if (!ok) issues.push('ÉCHEC : ' + what); };
  const click = id => evaluate(`document.getElementById(${JSON.stringify(id)}).click()`);

  where = `[${tag} ouverture]`;
  await fetch(BASE + 'api/mock/reset', { method: 'POST' });
  await send('Emulation.setDeviceMetricsOverride', DEVICES[device]);
  await send('Emulation.setTouchEmulationEnabled', { enabled: phone });
  await send('Page.navigate', { url: BASE });
  await sleep(500);
  await evaluate(`localStorage.clear(); localStorage.setItem('guitab.langue', ${JSON.stringify(lang)})`);
  await send('Page.navigate', { url: BASE });
  expect(await until(`typeof state !== 'undefined' && !!state.info`), 'la page ne démarre pas');
  expect(await evaluate(`document.documentElement.lang`) === lang, 'attribut lang de la page');
  expect(await evaluate(`document.getElementById('tuning').options.length`) === 9, 'liste des accordages');
  notes.push('accordages : ' + await evaluate(`[...document.getElementById('tuning').options].map(o => o.textContent).join(' | ')`));

  // ---- accueil, aide, historique
  await step('1-accueil');
  await click('openHelp'); await sleep(250);
  expect(await evaluate(`document.getElementById('helpDialog').open`), 'aide ouverte');
  await step('2-aide');
  await evaluate(`document.getElementById('helpDialog').close()`);
  // ---- bibliothèque : recherche, filtres, tri, import, renommage, tablature importée
  {
    const all = (await (await fetch(BASE + 'api/jobs')).json()).jobs;
    const fold = x => x.normalize('NFD').replace(/[\u0300-\u036f]/g, '').toLowerCase();
    const shown = () => evaluate(`[...document.querySelectorAll('#historyList li')].filter(li => !li.hidden).map(li => li.querySelector('strong').textContent)`);
    const set = (id, value) => evaluate(`(() => { const e = document.getElementById(${JSON.stringify(id)}); e.value = ${JSON.stringify(value)}; e.dispatchEvent(new Event(e.tagName === 'SELECT' ? 'change' : 'input')); })()`);
    const count = () => evaluate(`document.getElementById('libCount').textContent`);
    const press = async key => { for (const type of ['keyDown', 'keyUp']) await send('Input.dispatchKeyEvent', { type, key, code: key, windowsVirtualKeyCode: key === 'Escape' ? 27 : 13 }); await sleep(120); };
    await click('openHistory');
    expect(await until(`document.querySelectorAll('#historyList li').length === ${all.length}`, 5000), `bibliothèque : ${all.length} tablatures`);
    expect(await evaluate(`document.activeElement && document.activeElement.id`) === 'libSearch', 'recherche prête à la saisie');
    expect((await count()).includes(String(all.length)), 'compte total');
    await step('3-bibliotheque');
    notes.push('bibliothèque : ' + await count() + ' // ' + await evaluate(`document.querySelector('#historyList small').textContent`) + ' // ' + await evaluate(`[...document.querySelectorAll('#historyList li')].find(li => !li.querySelector('a')).querySelector('small').textContent`));
    // recherche sans accents ni majuscules
    await set('libSearch', 'ETUDE');
    const etudes = all.filter(j => fold(j.title).includes('etude'));
    expect(etudes.length > 0 && (await shown()).length === etudes.length, `recherche « ETUDE » : ${etudes.length} titres`);
    expect((await count()).includes(String(etudes.length)) && (await count()).includes(String(all.length)), 'compte « n sur total »');
    expect(await evaluate(`!document.getElementById('libClear').hidden`), 'bouton pour vider la recherche');
    notes.push('recherche : ' + await count());
    await step('3-bibliotheque-recherche');
    // Échap vide d'abord la recherche, puis ferme
    await evaluate(`document.getElementById('libSearch').focus()`);
    await press('Escape');
    expect(await evaluate(`document.getElementById('historyDialog').open && document.getElementById('libSearch').value === ''`), 'Échap vide la recherche sans fermer');
    expect((await shown()).length === all.length, 'liste complète après Échap');
    // filtres combinés
    await set('libKind', 'import');
    const imports = all.filter(j => j.kind === 'import');
    expect((await shown()).length === imports.length, `filtre « importées » : ${imports.length}`);
    await set('libKind', 'transcription'); await set('libSource', 'guitare'); await set('libDifficulty', '2'); await set('libSearch', 'a');
    const combo = all.filter(j => j.kind === 'transcription' && j.summary.source === 'guitare' && j.summary.difficulty === 2 && fold(j.title).includes('a'));
    expect(combo.length > 0 && (await shown()).length === combo.length, `filtres combinés : ${combo.length}`);
    await set('libSort', 'title');
    const titles = await shown();
    expect(titles.every((x, i) => !i || fold(titles[i - 1]).localeCompare(fold(x), lang, { numeric: true }) <= 0), 'tri par titre');
    expect(await evaluate(`!document.getElementById('libReset').hidden`), 'bouton de réinitialisation visible');
    expect(JSON.parse(await evaluate(`localStorage.getItem('guitab.bibliotheque')`)).source === 'guitare', 'filtres mémorisés');
    await step('3-bibliotheque-filtres');
    await set('libSearch', 'zzzz');
    expect(await evaluate(`!document.getElementById('libNone').hidden`) && (await shown()).length === 0, 'aucun résultat : message et bouton');
    await step('3-bibliotheque-vide');
    await click('libResetAll');
    expect((await shown()).length === all.length && await evaluate(`document.getElementById('libReset').hidden && document.getElementById('libSort').value === 'recent'`), 'tout réafficher');
    const cost = await evaluate(`(() => { const a = performance.now(); for (let i = 0; i < 20; i++) { document.getElementById('libSearch').value = i % 2 ? 'a' : ''; filterLibrary(); } document.getElementById('libSearch').value = ''; filterLibrary(); return (performance.now() - a) / 20; })()`);
    notes.push(`filtrage de ${all.length} lignes : ${cost.toFixed(1)} ms`);
    // import : un fichier alphaTex valable, un fichier illisible, un type refusé
    await evaluate(`(async () => {
      const tex = await (await fetch('/dev/fixtures/solo.alphatex')).text();
      const noise = new Uint8Array(900).map((_, i) => (i * 37 + 11) % 251);
      await importFiles([new File([tex.replace('"Demo"', '"Morceau importé"')], 'essai.tex'), new File([noise], 'bruit.gp5'), new File(['x'], 'photo.pdf'), new File(['nothing here'], 'vide.alphatex')]);
    })()`);
    const lines = await evaluate(`[...document.querySelectorAll('#libImports li')].map(li => [li.className, li.querySelector('span').textContent])`);
    expect(lines.length === 4 && lines[0][0] === 'done' && lines[0][1] === dicts[lang]['library.importDone'], 'import du fichier alphaTex : ' + JSON.stringify(lines[0]));
    expect(lines[1] && lines[1][0] === 'failed' && lines[1][1] === dicts[lang]['error.import_invalid'], 'fichier illisible -> erreur traduite : ' + JSON.stringify(lines[1]));
    expect(lines[2] && lines[2][1] === dicts[lang]['error.import_unsupported'], 'type refusé -> erreur traduite');
    expect(lines[3] && lines[3][1] === dicts[lang]['error.import_invalid'], 'alphaTex illisible -> erreur traduite : ' + JSON.stringify(lines[3]));
    expect((await shown()).length === all.length + 1 && (await shown())[0] === 'Morceau importé', 'la tablature importée est en tête de liste');
    await step('3-bibliotheque-import');
    // renommer : titre vide refusé, puis nouveau titre
    const first = `document.querySelector('#historyList li')`;
    await evaluate(`${first}.querySelectorAll('.actions .btn')[1].click()`);
    expect(await evaluate(`!!${first}.querySelector('.what input') && document.activeElement === ${first}.querySelector('.what input')`), 'champ de renommage');
    await step('3-bibliotheque-renommer');
    await evaluate(`(() => { ${first}.querySelector('.what input').value = '   '; ${first}.querySelectorAll('.actions .btn')[1].click(); })()`);
    expect(await until(`!document.getElementById('libError').hidden`, 3000) && await evaluate(`document.getElementById('libError').textContent`) === dicts[lang]['error.bad_title'], 'titre vide refusé');
    await evaluate(`${first}.querySelector('.what input').value = 'Ma tablature renommée'`);
    await evaluate(`${first}.querySelector('.what input').focus()`);
    await press('Enter');
    expect(await until(`${first}.querySelector('strong') && ${first}.querySelector('strong').textContent === 'Ma tablature renommée'`, 3000), 'renommage enregistré');
    expect((await (await fetch(BASE + 'api/jobs')).json()).jobs[0].title === 'Ma tablature renommée', 'renommage reçu par le serveur');
    expect(await evaluate(`document.querySelectorAll('#historyList li a[href$="/file/bundle"]').length`) === all.filter(j => j.kind !== 'import').length, 'export .guitab proposé pour les transcriptions seulement');
    await evaluate(`[...${first}.querySelectorAll('.actions .btn')].pop().click()`);              // « Supprimer » demande confirmation
    await step('3-bibliotheque-supprimer', { picture: false });
    // ouvrir la tablature importée : elle se dessine et se joue
    await evaluate(`${first}.querySelector('.actions .btn').click()`);
    expect(await until(`!!state.imported && document.body.classList.contains('imported') && !document.getElementById('historyDialog').open`, 5000), 'tablature importée ouverte');
    expect(await until(`document.querySelectorAll('#score svg, #score canvas').length > 0 && !drawing`, 12000), 'tablature importée dessinée');
    await sleep(700);
    await step('3-importee');
    notes.push('importée : ' + await evaluate(`document.getElementById('title').textContent + ' // ' + [...document.querySelectorAll('#chips .chip')].map(c => c.textContent).join(' | ')`));
    const gone = await evaluate(`['editMode', 'tabAscii', 'original', 'dlMidi', 'dlTxt', 'reset', 'warnings', 'voices'].filter(id => { const e = document.getElementById(id); return e.getBoundingClientRect().width > 0 && !e.closest('[hidden]') && !e.closest('details:not([open])'); }).concat(document.querySelector('.fixes').getBoundingClientRect().width > 0 ? ['fixes'] : [])`);
    expect(gone.length === 0, 'éléments propres aux transcriptions masqués (restent : ' + gone.join(', ') + ')');
    expect(await until(`!document.getElementById('play').disabled`, 30000), 'lecture disponible (banque de sons chargée)');
    await click('play');
    expect(await until(`api.playerState === 1`, 5000), 'la tablature importée se joue');
    await sleep(400);
    await click('stop');
    if (phone) { await click('panelToggle'); await sleep(450); }
    expect(await evaluate(`document.getElementById('importNote').getBoundingClientRect().height > 0 && document.querySelector('.panel fieldset').getBoundingClientRect().height === 0`), 'panneau : note à la place des réglages');
    await step('3-importee-reglages');
    if (phone) { await click('panelClose'); await sleep(350); }
    await click('focusMode'); await until(`!drawing`, 8000); await click('focusMode'); await until(`!drawing`, 8000);
    await send('Page.navigate', { url: BASE });
    expect(await until(`typeof state !== 'undefined' && !!state.imported && document.querySelectorAll('#score svg, #score canvas').length > 0`, 12000), 'tablature importée retrouvée après rechargement');
    await until(`!drawing`, 8000);
  }

  // ---- erreurs renvoyées par le serveur
  const submit = link => evaluate(`(() => { const u = document.getElementById('url'); u.value = ${JSON.stringify(link)}; u.dispatchEvent(new Event('input')); document.getElementById('form').requestSubmit(); })()`);
  const errorText = () => evaluate(`document.getElementById('error').hidden ? '' : document.getElementById('error').textContent`);
  await submit('https://youtu.be/refuse');
  expect(await until(`!document.getElementById('error').hidden`, 4000), 'erreur connue affichée');
  const refused = await errorText();
  expect(refused === dicts[lang]['error.yt_invalid'], 'texte de l\'erreur yt_invalid');
  await step('4-erreur');
  await submit('https://youtu.be/weird');
  await until(`!document.getElementById('error').hidden && document.getElementById('error').textContent !== ${JSON.stringify(refused)}`, 4000);
  expect(await errorText() === dicts[lang]['error.unknown'], 'code inconnu -> message général');
  await submit('https://youtu.be/toolong');
  await until(`!document.getElementById('error').hidden && document.getElementById('error').textContent.includes('12')`, 4000);
  expect((await errorText()).includes('12'), 'valeur {max_minutes} dans le message');
  await step('4-erreur-longue', { picture: false });
  await submit('https://youtu.be/fail');
  expect(await until(`!state.busy && !document.getElementById('error').hidden`, 9000), 'échec de l\'analyse signalé');
  expect(await errorText() === dicts[lang]['error.yt_unavailable'], 'texte de l\'erreur d\'analyse');

  // ---- analyse suivie pas à pas
  await submit('https://youtu.be/demo');
  const steps = new Set();
  let pictured = false;
  for (const end = Date.now() + 25000; Date.now() < end;) {
    const s = await evaluate(`document.getElementById('progress').hidden ? null : document.getElementById('stepText').textContent`);
    if (s === null && steps.size) break;
    if (s) steps.add(s);
    if (!pictured && steps.size >= 6) { pictured = true; await step('5-analyse'); }
    await sleep(200);
  }
  const wanted = ['step.queued', 'step.download', 'step.read', 'step.tempo', 'step.separation', 'step.melody', 'step.bass', 'step.accompaniment',
                  'step.notes', 'step.instruments', 'step.fine_notes', 'step.writing'].map(k => dicts[lang][k]);
  const missed = wanted.filter(w => !steps.has(w));
  expect(missed.length <= 1, `étapes d'analyse vues (${steps.size}), manquantes : ${missed.join(' / ')}`);
  expect([...steps].some(s => /2/.test(s) && s !== dicts[lang]['step.queued']), 'file d\'attente annoncée');
  expect(await until(`!document.getElementById('result').hidden`, 6000), 'résultat affiché');
  expect(await until(`document.querySelectorAll('#score svg, #score canvas').length > 0 && !drawing`, 12000), 'partition dessinée');
  await sleep(900);
  await step('6-partition');
  notes.push('repères : ' + await evaluate(`[...document.querySelectorAll('#chips .chip')].map(c => c.textContent).join(' | ')`));
  notes.push('voix : ' + await evaluate(`document.getElementById('voices').textContent`));
  expect(await evaluate(`document.querySelectorAll('#warnings li').length`) === 2, 'deux avertissements');
  if (phone) { await click('moreToggle'); await step('6-partition-plus'); await click('moreToggle'); }
  await evaluate(`document.getElementById('stage').scrollTop = 99999`); await step('6-partition-bas');
  await evaluate(`document.getElementById('stage').scrollTop = 0`);

  // ---- réglages : panneau, reconstruction à chaud
  if (phone) { await click('panelToggle'); await sleep(450); }
  await step('7-reglages');
  notes.push('instruments : ' + await evaluate(`document.getElementById('sourceNote').textContent + ' // ' + [...document.querySelectorAll('#tracks label')].map(l => l.textContent).join(' | ')`));
  await evaluate(`document.getElementById('panel').scrollTop = 520`); await step('7-reglages-milieu');
  await evaluate(`document.getElementById('panel').scrollTop = 99999`); await step('7-reglages-bas');
  await evaluate(`document.querySelector('input[name=level][value=avance]').click()`);
  expect(await until(`state.result && state.result.options.level === 'avance'`, 4000), 'changer le niveau reconstruit la tablature');
  await evaluate(`document.querySelector('#tracks input').click()`);
  expect(await until(`state.result && state.result.options.tracks !== ''`, 4000), 'décocher un instrument');
  await evaluate(`document.querySelector('input[name=mode][value=fidele]').click()`);
  expect(await until(`state.result && state.result.mode_used === 'fidele'`, 4000), 'type « notes exactes »');
  await evaluate(`document.querySelector('input[name=mode][value=auto]').click()`);
  expect(await until(`state.result && state.result.options.mode === 'auto'`, 4000), 'type automatique');
  expect(await evaluate(`document.getElementById('autoNote').textContent`) === dicts[lang]['mode.autoChosen.fingerstyle'], 'note du type automatique');
  await evaluate(`document.querySelector('[data-fix=slower]').click()`);
  expect(await until(`state.result && state.result.options.tempo === 'moitie'`, 4000), 'bouton « deux fois plus lent »');
  if (phone) { await click('panelClose'); await sleep(350); }
  await until(`!drawing`, 8000);

  // ---- retouche d'un temps
  await click('editMode');
  await evaluate(`openBeat(api.score.tracks[0].staves[0].bars[1].voices[0].beats[0])`);
  expect(await until(`document.getElementById('beatDialog').open`, 4000), 'fenêtre de retouche ouverte');
  expect(await evaluate(`document.querySelectorAll('#beatStrings input').length`) === 6, 'six cordes');
  await step('8-retouche');
  notes.push('cordes : ' + await evaluate(`[...document.querySelectorAll('#beatStrings .name')].map(n => n.textContent).join(' | ') + ' // ' + document.querySelector('#beatStrings input').getAttribute('aria-label')`));
  // (une case au-delà de la limite est déjà refusée par le champ lui-même : on provoque un refus du serveur)
  await evaluate(`(() => { document.getElementById('beatClear').click(); document.getElementById('beatForm').requestSubmit(); })()`);
  expect(await until(`!document.getElementById('beatError').hidden`, 4000), 'temps vidé refusé par le serveur');
  expect(await evaluate(`document.getElementById('beatError').textContent`) === dicts[lang]['error.edit_empty_tab'], 'texte de l\'erreur de retouche');
  await step('8-retouche-erreur');
  await evaluate(`(() => { const i = document.querySelector('#beatStrings input'); i.value = 3; document.getElementById('beatForm').requestSubmit(); })()`);
  expect(await until(`!document.getElementById('beatDialog').open && state.result.edits === 1`, 4000), 'retouche appliquée');
  await until(`!drawing`, 8000);
  await step('8-retouche-faite');
  await click('undo'); expect(await until(`state.result.edits === 0 && state.result.can_redo`, 4000), 'annuler');
  await click('redo'); expect(await until(`state.result.edits === 1`, 4000), 'rétablir');
  await until(`!drawing`, 8000);
  await evaluate(`document.querySelector('input[name=level][value=debutant]').click()`);
  expect(await until(`document.getElementById('confirmDialog').open`, 4000), 'confirmation avant de reconstruire');
  await step('9-confirmation');
  await click('confirmGo');
  expect(await until(`state.result.edits === 0 && state.result.options.level === 'debutant'`, 4000), 'reconstruction confirmée');
  await click('editMode');
  await until(`!drawing`, 8000);

  // ---- changement de langue sur place
  const other = lang === 'ja' ? 'de' : 'ja';
  const before = await evaluate(`(() => { window.__mark = 1; return { svg: document.querySelectorAll('#score svg, #score canvas').length, go: document.getElementById('go').textContent, chips: document.getElementById('chips').textContent }; })()`);
  await evaluate(`(() => { const s = document.getElementById('lang'); s.value = ${JSON.stringify(other)}; s.dispatchEvent(new Event('change')); })()`);
  expect(await until(`document.documentElement.lang === ${JSON.stringify(other)}`, 4000), 'langue changée');
  await sleep(250);
  const after = await evaluate(`({ mark: window.__mark, svg: document.querySelectorAll('#score svg, #score canvas').length, go: document.getElementById('go').textContent, chips: document.getElementById('chips').textContent, job: !!state.result, saved: localStorage.getItem('guitab.langue') })`);
  expect(after.mark === 1 && after.job && after.svg === before.svg && after.svg > 0, 'la partition reste ouverte au changement de langue');
  expect(after.go !== before.go && after.chips !== before.chips && after.saved === other, 'textes retraduits sur place');
  for (const i of await evaluate(audit(other)) || []) issues.push(`changement vers ${other} : ${i}`);
  await evaluate(`(() => { const s = document.getElementById('lang'); s.value = ${JSON.stringify(lang)}; s.dispatchEvent(new Event('change')); })()`);
  await until(`document.documentElement.lang === ${JSON.stringify(lang)}`, 4000);
  await sleep(250);
  expect(await evaluate(`document.getElementById('go').textContent`) === before.go, 'retour à la langue de départ');

  // ---- guitare seule (accordage choisi automatiquement), mode jeu
  await evaluate(`call('/api/jobs/222222222222').then(job => openJob(job, true))`);
  expect(await until(`state.jobId === '222222222222' && !drawing`, 12000), 'guitare seule ouverte');
  await sleep(900);
  await step('10-guitare-seule');
  notes.push('repères (guitare seule) : ' + await evaluate(`[...document.querySelectorAll('#chips .chip')].map(c => c.textContent).join(' | ')`));
  notes.push('voix (guitare seule) : ' + await evaluate(`document.getElementById('voices').textContent`));
  expect(await evaluate(`!document.getElementById('percussionField').hidden`), 'case des frappes proposée');
  if (phone) { await click('panelToggle'); await sleep(450); await step('10-guitare-seule-reglages'); await click('panelClose'); await sleep(350); }
  await click('focusMode'); await until(`!drawing`, 8000); await sleep(500);
  await step('11-mode-jeu');
  await click('focusMode'); await until(`!drawing`, 8000);

  // ---- tous les avertissements, dont un ancien (« legacy ») et un code inconnu (ignoré)
  await evaluate(`call('/api/jobs/333333333333').then(job => openJob(job, true))`);
  expect(await until(`state.jobId === '333333333333' && !drawing`, 12000), 'ancienne transcription ouverte');
  expect(await evaluate(`document.querySelectorAll('#warnings li').length`) === 10, 'neuf avertissements traduits + un ancien');
  expect(await evaluate(`[...document.querySelectorAll('#warnings li')].some(li => li.textContent.startsWith('(legacy)'))`), 'avertissement ancien affiché tel quel');
  await sleep(600);
  await step('12-avertissements');
  await evaluate(`document.getElementById('tabAscii').click()`); await step('12-texte');
  await evaluate(`document.getElementById('tabScore').click()`);
  if (!phone) { await evaluate(`document.getElementById('exportMenu').open = true`); await step('12-export'); await evaluate(`document.getElementById('exportMenu').open = false`); }
  // ---- barre de lecture : une seule rangée à toutes les largeurs d'ordinateur (1536 = écran 1920 à 125 %),
  //      sélection et original compris, à partir de 1366 px, et le menu « Exporter » toujours entier dans la fenêtre
  if (!phone) {
    await evaluate(`document.getElementById('original').hidden = false; document.getElementById('selClear').hidden = false`);
    const slack = [];
    for (const width of [1001, 1100, 1280, 1366, 1440, 1441, 1530, 1531, 1536, 1600, 1760, 1761, 1860, 1861, 1920]) {
      await send('Emulation.setDeviceMetricsOverride', { ...DEVICES.desk, width });
      await evaluate(`document.getElementById('exportMenu').open = true`);
      await sleep(120);
      const bar = await evaluate(`(() => {
        const items = [...document.querySelectorAll('.sb-main > *, .sb-more > *')].filter(e => e.getBoundingClientRect().width > 0 && !e.classList.contains('grow'));
        const middle = e => { const r = e.getBoundingClientRect(); return Math.round(r.top + r.height / 2); };
        const list = document.querySelector('#exportMenu .menu-list').getBoundingClientRect();
        const first = middle(items[0]);
        return { rows: new Set(items.map(middle)).size, wrapped: items.filter(e => middle(e) !== first).map(e => e.id || e.className).join(' '), slack: Math.round(document.querySelector('.scorebar .grow').getBoundingClientRect().width),
          inside: list.left >= 0 && list.right <= innerWidth };
      })()`);
      await evaluate(`document.getElementById('exportMenu').open = false`);
      expect(bar.rows === 1 || width < 1366, `barre de lecture sur ${bar.rows} rangées à ${width} px (${bar.wrapped})`);
      expect(bar.inside, `menu Exporter hors de la fenêtre à ${width} px`);
      slack.push(`${width}: ${bar.slack}`);
    }
    notes.push('marge de la barre de lecture (px) : ' + slack.join(', '));
    await send('Emulation.setDeviceMetricsOverride', DEVICES.desk);
  }
  where = `[${tag} fin]`;
  await sleep(200);
}

// ------------------------------------------------------------------ langue par défaut du navigateur
async function defaults() {
  const out = [];
  for (const [accept, want] of [['de-DE,de;q=0.9,en;q=0.8', 'de'], ['pt-BR,pt', 'pt'], ['ja', 'ja'], ['ko-KR,ko', 'en'], ['nl,es-MX,fr', 'es']]) {
    where = `[défaut ${accept}]`;
    await send('Emulation.setUserAgentOverride', { userAgent: (await evaluate('navigator.userAgent')) || 'Mozilla/5.0', acceptLanguage: accept });
    await send('Page.navigate', { url: BASE }); await sleep(400);
    await evaluate(`localStorage.clear()`);
    await send('Page.navigate', { url: BASE });
    await until(`typeof state !== 'undefined' && !!state.info`);
    const got = await evaluate(`document.documentElement.lang`);
    out.push(`${accept} -> ${got}${got === want ? '' : '  ÉCHEC (attendu ' + want + ')'}`);
  }
  await send('Emulation.setUserAgentOverride', { userAgent: await evaluate('navigator.userAgent'), acceptLanguage: 'fr-FR,fr' });
  return out;
}

let failed = problems.length;
try {
  const byDefault = await defaults();
  console.log('Langue par défaut : ' + byDefault.join(' ; '));
  failed += byDefault.filter(l => l.includes('ÉCHEC')).length;
  for (const lang of LANGS) {
    if (only.length && !only.includes(lang)) continue;
    for (const device of Object.keys(DEVICES)) {
      const start = logs.length;
      try { await run(lang, device); } catch (e) { report[`${lang}-${device}`].issues.push('ARRÊT : ' + e.message); }
      const r = report[`${lang}-${device}`], mine = logs.slice(start);
      failed += r.issues.length + mine.length;
      console.log(`\n== ${lang} ${device} : ${r.issues.length + mine.length ? 'À VOIR' : 'OK'}`);
      r.issues.forEach(i => console.log('  ' + i));
      mine.forEach(l => console.log('  console : ' + l));
      r.notes.forEach(n => console.log('  · ' + n));
    }
  }
  console.log(`\nRefus voulus par le scénario (400/404/422) : ${expected.length}`);
  const kinds = [...new Set(alphatab.map(l => l.replace(/^\[[^\]]*\] /, '').replace(/Bar \d+/, 'Bar N').replace(/\(up to \d+px missing\)/, '').slice(0, 120)))];
  console.log(`Remarques d'alphaTab (mise en page de la partition) : ${alphatab.length}` + kinds.map(l => '\n  ' + l).join(''));
  console.log(failed ? `\n${failed} point(s) à voir.` : '\nTout est bon.');
} finally {
  ws.close();
  stop();
  try { fs.rmSync(profile, { recursive: true, force: true }); } catch (e) {}
}
process.exit(failed ? 1 : 0);
