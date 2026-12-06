'use strict';
// First launch: choose a language, then a guided visit on a demonstration piece. Each step
// lights up the control it talks about; doing what it says moves on. Shown once; "Help" can
// start it again.

const WELCOME_STORE = 'guitab.welcome', DEMO_STORE = 'guitab.demo';
const DEMO_FILE = '/demo/granvals.guitab', DEMO_TITLE = 'Gran Vals — Francisco Tárrega';

// Where each step points: the first of these that is on screen (phones fold some controls away).
const COACH_STEPS = [
  { key: 'play', targets: ['#play'] },
  { key: 'speed', targets: ['#speed'] },
  { key: 'select', targets: ['#score'] },
  { key: 'level', targets: ['#panel .seg:has([name=level])', '#panelToggle'] },
  { key: 'edit', targets: ['#editMode'] },
  { key: 'library', targets: ['#openHistory'] },
  { key: 'yours', targets: ['#form', '#newSong'] },
];
const coach = { step: -1, frame: 0, after: null };

// ------------------------------------------------------------------ language
function welcomeDone() {
  try { localStorage.setItem(WELCOME_STORE, '1'); } catch (e) {}
}
function openLanguage() {
  $('welcomeLangs').querySelectorAll('button').forEach(b => b.setAttribute('aria-pressed', String(b.value === I18N.lang)));
  if (!$('tour').open) $('tour').showModal();
  $('welcomeLangs').querySelector('[aria-pressed="true"]').focus();
}
$('welcomeLangs').addEventListener('click', async e => {
  const button = e.target.closest('button');
  if (!button) return;
  await I18N.setLang(button.value);
  $('tour').close('guide');
});
$('welcomeSkip').addEventListener('click', () => $('tour').close('skip'));
$('tour').addEventListener('close', () => {
  if ($('tour').returnValue === 'guide') startCoach();
  else coachEnd();
  $('tour').returnValue = '';
});

// ------------------------------------------------------------------ the demonstration piece
async function openDemo() {
  let id = null;
  try { id = localStorage.getItem(DEMO_STORE); } catch (e) {}
  let job = id ? await call(`/api/jobs/${id}`).catch(() => null) : null;
  if (!job || !job.result) {
    const blob = await (await fetch(DEMO_FILE)).blob();
    const made = await importOne(new File([blob], `${DEMO_TITLE}.guitab`));
    id = made.id || (made.job && made.job.id);
    job = await call(`/api/jobs/${id}`);
    try { localStorage.setItem(DEMO_STORE, id); } catch (e) {}
  }
  openJob(job, true);
}

// ------------------------------------------------------------------ the guided visit
const onScreen = el => { if (!el) return false; const r = el.getBoundingClientRect(); return r.width > 0 && r.height > 0 && r.bottom > 0 && r.top < innerHeight && r.right > 0 && r.left < innerWidth; };
function coachTarget() {
  for (const selector of COACH_STEPS[coach.step].targets) { const el = document.querySelector(selector); if (onScreen(el)) return el; }
  return null;
}
function coachPlace() {
  if (coach.step < 0) return;
  const target = coachTarget(), ring = $('coachRing'), card = $('coachCard');
  let box;
  if (target) {
    const r = target.getBoundingClientRect(), pad = 6;
    const floor = target.id === 'score' ? $('stage').getBoundingClientRect().top + 4 : 4;      // never over the toolbars
    const top = Math.max(r.top - pad, floor), left = Math.max(r.left - pad, 4);
    // a long score: light up its first lines only
    const height = Math.min(r.bottom + pad, innerHeight - 4, top + (target.id === 'score' ? 230 : 1e4)) - top;
    box = { top, left, width: Math.min(r.right + pad, innerWidth - 4) - left, height };
  } else box = { top: innerHeight / 2, left: innerWidth / 2, width: 0, height: 0 };
  Object.assign(ring.style, { top: box.top + 'px', left: box.left + 'px', width: box.width + 'px', height: box.height + 'px' });
  const gap = 14, w = card.offsetWidth, h = card.offsetHeight;
  const below = box.top + box.height + gap + h <= innerHeight - 8;
  const above = box.top - gap - h >= 8;
  const top = below ? box.top + box.height + gap : above ? box.top - gap - h : innerHeight - h - 12;
  const left = Math.min(Math.max(box.left + box.width / 2 - w / 2, 12), innerWidth - w - 12);
  Object.assign(card.style, { top: top + 'px', left: left + 'px' });
  coach.frame = requestAnimationFrame(coachPlace);
}
function coachRender() {
  const { key } = COACH_STEPS[coach.step], last = coach.step === COACH_STEPS.length - 1;
  const names = { play: t('player.play'), edit: t('edit.toggle'), go: t('top.go'), clear: t('player.selection'), library: t('top.history') };
  $('coachCount').textContent = t('tour.step', { step: coach.step + 1, total: COACH_STEPS.length });
  $('coachTitle').textContent = t(`tour.${key}.title`);
  $('coachText').textContent = t(`tour.${key}.text`, names);
  $('coachNext').textContent = t(last ? 'tour.done' : 'tour.next');
  $('coachBack').hidden = coach.step === 0;
}
function coachGo(step) {
  clearTimeout(coach.after);
  if (step >= COACH_STEPS.length) return coachEnd();
  coach.step = Math.max(0, step);
  // from here on the visit points at controls above the score: stop following the playback
  if (coach.step >= 4) {
    if (api) api.pause();
    const top = () => { if (coach.step >= 4) $('stage').scrollTop = 0; };
    top(); setTimeout(top, 350);          // the player may still be finishing a scroll
  }
  coachRender();
}
// Doing what a step asks moves to the next one, after a moment to see the effect.
function coachDid(key) {
  if (coach.step < 0 || COACH_STEPS[coach.step].key !== key) return;
  clearTimeout(coach.after);
  const from = coach.step;
  coach.after = setTimeout(() => { if (coach.step === from) coachGo(from + 1); }, key === 'play' ? 3500 : 1800);
}
async function startCoach() {
  welcomeDone();
  try { await openDemo(); } catch (e) { return coachEnd(); }       // no demonstration: nothing to point at
  document.body.classList.add('coaching');
  $('coach').hidden = false;
  coachGo(0);
  cancelAnimationFrame(coach.frame); coachPlace();
  $('coachNext').focus({ preventScroll: true });
}
function coachEnd() {
  welcomeDone();
  clearTimeout(coach.after); cancelAnimationFrame(coach.frame);
  const running = coach.step >= 0;
  coach.step = -1;
  $('coach').hidden = true;
  document.body.classList.remove('coaching');
  if (running && api) { api.pause(); clearSelection(); }
  const then = coach.onEnd; coach.onEnd = null;
  if (then) then();
}
$('coachNext').addEventListener('click', () => coachGo(coach.step + 1));
$('coachBack').addEventListener('click', () => coachGo(coach.step - 1));
$('coachSkip').addEventListener('click', coachEnd);
document.addEventListener('keydown', e => { if (e.key === 'Escape' && coach.step >= 0) coachEnd(); });
document.querySelectorAll('input[name=level]').forEach(radio => radio.addEventListener('change', () => coachDid('level')));
$('speed').addEventListener('change', () => coachDid('speed'));
I18N.onChange(() => { if (coach.step >= 0) coachRender(); });

// Called once the page is ready; `then` runs when the welcome is over (or was not needed).
function welcomeIfFirstLaunch(then) {
  let seen = '1';
  try { seen = localStorage.getItem(WELCOME_STORE); } catch (e) {}
  if (seen) { if (then) then(); return; }
  coach.onEnd = then || null;
  openLanguage();
}
$('openWelcome').addEventListener('click', () => { $('helpDialog').close(); startCoach(); });
