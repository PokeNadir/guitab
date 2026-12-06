'use strict';
// Traductions de l'interface. Les textes sont dans i18n/<langue>.json (clés à plat) ; l'anglais sert de
// repli quand une clé manque dans la langue active.
//   t('cle', { nom: valeur })   texte traduit, « {nom} » remplacé ; un nombre est écrit à la façon de la langue
//   t('cle', { count: n })      pluriel : cherche « cle.one », « cle.other »… selon Intl.PluralRules
//   applyI18n(racine)           remplit les éléments marqués data-i18n / data-i18n-attr
//   noteName(hauteur)           nom d'une note dans la langue (Do, C, H…)
//   keyName({ tonic, major })   nom d'une tonalité (« Si mineur », « B minor », « h-Moll »)
const I18N = (() => {
  const LANGS = { fr: 'Français', en: 'English', es: 'Español', pt: 'Português', de: 'Deutsch', ja: '日本語' };
  const FALLBACK = 'en', STORE = 'guitab.langue';
  const dicts = {}, plurals = {}, reported = new Set(), listeners = [];
  let lang = FALLBACK;

  function detect() {
    try { const saved = localStorage.getItem(STORE); if (saved && LANGS[saved]) return saved; } catch (e) {}
    for (const tag of (navigator.languages && navigator.languages.length ? navigator.languages : [navigator.language || ''])) {
      const code = String(tag).toLowerCase().split('-')[0];
      if (LANGS[code]) return code;
    }
    return FALLBACK;
  }
  async function load(code) {
    if (dicts[code]) return dicts[code];
    try {
      const response = await fetch(`/i18n/${code}.json`, { cache: 'no-cache' });
      if (response.ok) dicts[code] = await response.json();
    } catch (e) {}
    return dicts[code] || null;
  }
  function plural(code) {
    return plurals[code] || (plurals[code] = new Intl.PluralRules(code));
  }
  // texte brut d'une clé dans une langue donnée (undefined s'il n'existe pas)
  function raw(code, key, params) {
    const d = dicts[code];
    if (!d) return undefined;
    if (d[key] !== undefined) return d[key];
    if (params && typeof params.count === 'number') {
      const form = d[`${key}.${plural(code).select(params.count)}`];
      return form !== undefined ? form : d[`${key}.other`];
    }
    return d[`${key}.other`];
  }
  function has(key) {
    return raw(lang, key) !== undefined || raw(FALLBACK, key) !== undefined;
  }
  function number(value, options) {
    return new Intl.NumberFormat(lang, { maximumFractionDigits: 1, ...options }).format(value);
  }
  function t(key, params) {
    let text = raw(lang, key, params);
    if (text === undefined) {
      if (!reported.has(lang + ' ' + key)) { reported.add(lang + ' ' + key); console.warn(`MISSING ${key} (${lang})`); }
      text = lang === FALLBACK ? undefined : raw(FALLBACK, key, params);
      if (text === undefined) return key;
    }
    return text.replace(/\{(\w+)\}/g, (whole, name) => {
      if (!params || params[name] == null) return whole;
      return typeof params[name] === 'number' ? number(params[name]) : String(params[name]);
    });
  }

  function applyI18n(root) {
    if (!dicts[lang] && !dicts[FALLBACK]) return;          // traductions introuvables : le texte de la page reste
    const scope = root || document;
    scope.querySelectorAll('[data-i18n]').forEach(el => { el.textContent = t(el.dataset.i18n); });
    scope.querySelectorAll('[data-i18n-attr]').forEach(el => {
      el.dataset.i18nAttr.split(',').forEach(pair => {
        const at = pair.indexOf(':');
        if (at > 0) el.setAttribute(pair.slice(0, at).trim(), t(pair.slice(at + 1).trim()));
      });
    });
  }

  // ---------------------------------------------------------------- notes et tonalités
  const pitchClass = pitch => ((Math.round(pitch) % 12) + 12) % 12;
  const names = key => (has(key) ? t(key) : 'C C♯ D E♭ E F F♯ G A♭ A B♭ B').split(' ');
  function noteName(pitch) {
    return names('notes')[pitchClass(pitch)];
  }
  function keyName(key) {
    if (!key || key.tonic == null) return '';
    // certaines langues nomment les tonalités autrement que les notes (allemand : « Es-Dur », « fis-Moll »)
    const own = key.major ? 'key.tonics' : 'key.tonicsMinor';
    const tonic = names(has(own) ? own : 'notes')[pitchClass(key.tonic)];
    return t(key.major ? 'key.major' : 'key.minor', { tonic });
  }

  // ---------------------------------------------------------------- langue active
  async function setLang(code) {
    if (!LANGS[code]) code = FALLBACK;
    await Promise.all([load(code), load(FALLBACK)]);
    lang = code;
    document.documentElement.lang = code;
    try { localStorage.setItem(STORE, code); } catch (e) {}
    listeners.forEach(f => f(code));
  }
  async function init() {
    const code = detect();
    await Promise.all([load(code), load(FALLBACK)]);
    lang = code;
    document.documentElement.lang = code;
  }

  return {
    LANGS, init, setLang, has, t, applyI18n, noteName, keyName, number,
    get lang() { return lang; },
    onChange(f) { listeners.push(f); },
    percent: value => new Intl.NumberFormat(lang, { style: 'percent', maximumFractionDigits: 0 }).format(value),
    date: value => new Intl.DateTimeFormat(lang, { dateStyle: 'medium', timeStyle: 'short' }).format(value),
    list: items => new Intl.ListFormat(lang, { style: 'long', type: 'conjunction' }).format(items),
  };
})();
const t = I18N.t, applyI18n = I18N.applyI18n, noteName = I18N.noteName, keyName = I18N.keyName;
