'use strict';
// First launch: choose a language, then four short steps explaining how Guitab works.
// Shown once; "Help" can show it again.

const WELCOME_STORE = 'guitab.welcome';
const WELCOME_STEPS = 4;
let welcomeStep = 0;                         // 0 = language, 1..4 = the steps

function welcomeRender() {
  const language = welcomeStep === 0;
  $('welcomeLangs').hidden = !language;
  $('welcomeCount').hidden = language;
  $('welcomeBack').hidden = language;
  $('welcomeNext').hidden = language;
  $('welcomeTitle').textContent = t(language ? 'tour.language.title' : `tour.s${welcomeStep}.title`);
  $('welcomeText').textContent = t(language ? 'tour.language.text' : `tour.s${welcomeStep}.text`);
  if (!language) {
    $('welcomeCount').textContent = t('tour.step', { step: welcomeStep, total: WELCOME_STEPS });
    $('welcomeNext').textContent = t(welcomeStep === WELCOME_STEPS ? 'tour.start' : 'tour.next');
  }
  $('welcomeLangs').querySelectorAll('button').forEach(b => b.setAttribute('aria-pressed', String(b.value === I18N.lang)));
}
function welcomeDone() {
  try { localStorage.setItem(WELCOME_STORE, '1'); } catch (e) {}
  if ($('tour').open) $('tour').close();
}
function openWelcome(step) {
  welcomeStep = step || 0;
  welcomeRender();
  if (!$('tour').open) $('tour').showModal();
  ($('welcomeNext').hidden ? $('welcomeLangs').querySelector('[aria-pressed="true"]') : $('welcomeNext')).focus();
}
function welcomeIfFirstLaunch() {
  let seen = null;
  try { seen = localStorage.getItem(WELCOME_STORE); } catch (e) { return; }
  if (!seen) openWelcome(0);
}

$('welcomeLangs').addEventListener('click', async e => {
  const button = e.target.closest('button');
  if (!button) return;
  await I18N.setLang(button.value);
  welcomeStep = 1; welcomeRender(); $('welcomeNext').focus();
});
$('welcomeNext').addEventListener('click', () => {
  if (welcomeStep >= WELCOME_STEPS) return welcomeDone();
  welcomeStep++; welcomeRender();
});
$('welcomeBack').addEventListener('click', () => { welcomeStep--; welcomeRender(); });
$('welcomeSkip').addEventListener('click', welcomeDone);
$('tour').addEventListener('close', welcomeDone);
$('openWelcome').addEventListener('click', () => { $('helpDialog').close(); openWelcome(1); });
I18N.onChange(() => { if ($('tour').open) welcomeRender(); });
