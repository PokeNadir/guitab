'use strict';
const $ = id => document.getElementById(id);
const LANGS = ['en', 'fr', 'es', 'pt', 'de', 'ja'];
const english = {};
let lang = 'en', api = null, bar = 1, bars = 0, playing = false;

function pickLanguage() {
  const asked = new URLSearchParams(location.search).get('lang');
  let saved = null;
  try { saved = localStorage.getItem('guitab.site.lang'); } catch (e) {}
  const wanted = [asked, saved, ...(navigator.languages || [navigator.language || 'en'])];
  for (const tag of wanted) {
    const code = (tag || '').toLowerCase().split('-')[0];
    if (LANGS.includes(code)) return code;
  }
  return 'en';
}
function t(key, params) {
  let text = (STRINGS[lang] && STRINGS[lang][key]) || STRINGS.en[key] || english[key] || key;
  if (params) for (const [name, value] of Object.entries(params)) text = text.replace(`{${name}}`, value);
  return text;
}
function translate() {
  document.documentElement.lang = lang;
  document.title = t('meta.title');
  document.querySelectorAll('[data-i18n]').forEach(el => {
    if (!(el.dataset.i18n in english)) english[el.dataset.i18n] = el.textContent;
    el.textContent = t(el.dataset.i18n);
  });
  document.querySelectorAll('[data-i18n-attr]').forEach(el => el.dataset.i18nAttr.split(',').forEach(pair => {
    const [attr, key] = pair.split(':');
    if (!(key in english)) english[key] = el.getAttribute(attr);
    el.setAttribute(attr, t(key));
  }));
  // screenshots of the application in the reader's language
  const dark = THEME.current === 'dark' ? '-dark' : '';
  $('shotApp').src = `img/app-${lang}${dark}.webp`;
  $('shotEdit').src = `img/edit-${lang}${dark}.webp`;
  // the download button names the reader's system when it is the supported one
  if (/Win/i.test(navigator.platform)) document.querySelectorAll('[data-i18n="cta.downloadLong"]').forEach(el => { el.textContent = t('cta.windows'); });
  showPosition();
  $('playLabel').textContent = t(playing ? 'demo.pause' : 'demo.play');
}
function showPosition() {
  $('position').textContent = bars ? t('demo.bar', { bar, total: bars }) : '';
}

lang = pickLanguage();
$('lang').value = lang;
$('lang').addEventListener('change', () => {
  lang = $('lang').value;
  try { localStorage.setItem('guitab.site.lang', lang); } catch (e) {}
  translate();
});
translate();

// ------------------------------------------------------------------ the playable tablature
// alphaTab (1.2 MB) is fetched only once the sheet is about to be seen.
function scoreColors() {
  return THEME.current === 'dark'
    ? { mainGlyphColor: '#ececec', secondaryGlyphColor: 'rgba(236,236,236,.45)', staffLineColor: '#5c5c5c', barSeparatorColor: '#8c8c8c', barNumberColor: '#9b9b9b', scoreInfoColor: '#ececec' }
    : { mainGlyphColor: '#000000', secondaryGlyphColor: 'rgba(0,0,0,.4)', staffLineColor: '#a5a5a5', barSeparatorColor: '#222211', barNumberColor: '#666666', scoreInfoColor: '#000000' };
}
$('themeToggle').addEventListener('click', () => THEME.toggle());
THEME.onChange(() => {
  translate();
  if (!api) return;
  for (const [name, value] of Object.entries(scoreColors())) api.settings.display.resources[name] = alphaTab.model.Color.fromJson(value);
  api.updateSettings(); api.render();
});
function loadScore() {
  const script = document.createElement('script');
  script.src = 'vendor/alphatab/alphaTab.min.js';
  script.onload = async () => {
    let tex;
    try { tex = await (await fetch('demo.alphatex')).text(); } catch (e) { return; }
    api = new alphaTab.AlphaTabApi($('score'), {
      core: { fontDirectory: 'vendor/alphatab/font/', enableLazyLoading: false },
      display: { scale: innerWidth < 700 ? 0.85 : 1, resources: {
        barNumberFont: '11px "Segoe UI", Arial, sans-serif', tablatureFont: '13px "Segoe UI", Arial, sans-serif', ...scoreColors() } },
      notation: { elements: new Map([[alphaTab.NotationElement.GuitarTuning, false], [alphaTab.NotationElement.TrackNames, false],
        [alphaTab.NotationElement.EffectLetRing, false]]) },
      player: { playerMode: alphaTab.PlayerMode ? alphaTab.PlayerMode.EnabledAutomatic : undefined, enablePlayer: true, enableCursor: true,
        soundFont: 'vendor/alphatab/soundfont/sonivox.sf2', scrollElement: document.querySelector('.sheet'), scrollOffsetY: -16 },
    });
    api.scoreLoaded.on(score => { bars = score.masterBars.length; showPosition(); });
    api.playedBeatChanged.on(beat => { bar = beat.voice.bar.index + 1; showPosition(); });
    api.playerReady.on(() => { $('play').disabled = false; $('stop').disabled = false; });
    api.playerStateChanged.on(e => {
      playing = e.state === 1;
      $('play').classList.toggle('is-playing', playing);
      $('playLabel').textContent = t(playing ? 'demo.pause' : 'demo.play');
    });
    api.tex(tex.replace(/^\\title "[^\n]*"\n/, ''));
  };
  document.head.append(script);
}
$('play').addEventListener('click', () => api && api.playPause());
$('stop').addEventListener('click', () => { if (api) { api.stop(); bar = 1; showPosition(); } });
$('speed').addEventListener('change', e => { if (api) api.playbackSpeed = +e.target.value; });
if ('IntersectionObserver' in window) {
  const seen = new IntersectionObserver(entries => {
    if (entries.some(entry => entry.isIntersecting)) { seen.disconnect(); loadScore(); }
  }, { rootMargin: '400px' });
  seen.observe($('score'));
} else loadScore();
