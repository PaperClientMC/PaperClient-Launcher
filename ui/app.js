import { scene } from './scene.js';
import { icons } from './icons.js';
import { texts } from './texts.js';

const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;
const frame = window.__TAURI__.window.getCurrentWindow();
const reduced = matchMedia('(prefers-reduced-motion: reduce)');
const byId = (id) => document.getElementById(id);
const [home, page, side, content, bar, drop, toastBox] = ['home', 'page', 'side', 'content', 'bar', 'drop', 'toast'].map(byId);
const world = scene(byId('scene'));
const kinds = { mods: 'mod', shaders: 'shader' };
const popular = {};
const marks = new Map();
const pending = new Set();
const updating = new Set();

let data;
let lang;
let still;
let view = {};
let phase = 'idle';
let checking = false;
let offline = false;
let stamp = 0;
let place = '';
let tab = 'installed';
let desk;
let renewing;
let manual = false;
let crash = null;
let updates;
let refill = () => {};
let recheck = () => {};
let typing;
let finished = 0;
let changes = 0;
let load = [0, 0];
let onLoad = () => {};
let turns = 0;
let saves = 0;
let toastTimer;
let said;
let queue = Promise.resolve();
let saving = Promise.resolve();

const wait = (ms) => new Promise((done) => setTimeout(done, ms));
const t = (key, values = {}) => texts[lang][key].replace(/\{(\w+)\}/g, (_, name) => values[name] ?? '');
const number = (value, options) => new Intl.NumberFormat(lang, { maximumFractionDigits: 1, ...options }).format(value);
const megabytes = (bytes) => `${number(bytes / 1e6)} MB`;
const gigabytes = (mb) => `${number(mb / 1024)} GB`;
const working = (part) => (load[0] < load[1] ? t('loading', { percent: Math.floor(part * 100) }) : t('setting'));

function el(name, props = {}, ...children) {
  const node = document.createElement(name);
  for (const [key, value] of Object.entries(props)) {
    if (key.startsWith('on')) node.addEventListener(key.slice(2), value);
    else if (key in node) node[key] = value;
    else node.setAttribute(key, value);
  }
  node.append(...children.flat().filter((child) => child != null));
  return node;
}

function icon(name) {
  const node = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
  node.setAttribute('viewBox', '0 0 24 24');
  node.setAttribute('class', `icon-${name}`);
  node.setAttribute('aria-hidden', 'true');
  node.innerHTML = icons[name];
  return node;
}

// aria-disabled statt disabled, sonst geht beim Sperren der Fokus verloren
const button = (name, text, action, className = 'button') =>
  el('button', { className, onclick: ({ currentTarget }) => currentTarget.ariaDisabled !== 'true' && action() }, name && icon(name), el('span', {}, text));

function toggle(label, on, change) {
  const node = el('button', {
    className: 'switch',
    role: 'switch',
    'aria-label': label,
    'aria-checked': on,
    onclick: async () => {
      if (node.ariaBusy || node.closest('.busy')) return;
      const next = node.getAttribute('aria-checked') !== 'true';
      node.setAttribute('aria-busy', true);
      try {
        node.setAttribute('aria-checked', (await change(next)) ?? next);
      } catch (error) {
        fail(error);
      }
      node.removeAttribute('aria-busy');
    },
  });
  return node;
}

const choice = (name, label, options, value, pick) =>
  el('div', { className: 'choice', role: 'radiogroup', 'aria-label': label }, options.map(([key, text]) =>
    el('label', {}, el('input', { type: 'radio', name, value: key, checked: key === value, onchange: () => pick(key) }), el('span', {}, text))));

function small(name, label, action) {
  const node = button(name, label, action, 'button bare');
  node.title = label;
  return node;
}

const plane = (color) => el('span', { className: `tile plane ${color}` }, el('img', { src: 'img/plane.svg', alt: '' }));

function twice(text, sure, action) {
  let timer;
  const label = el('span', {}, text);
  const arm = (on) => {
    clearTimeout(timer);
    node.classList.toggle('sure', on);
    label.textContent = on ? sure : text;
    if (on) timer = setTimeout(arm, 3500, false);
  };
  const node = el('button', {
    className: 'button twice',
    onclick: () => {
      const armed = node.classList.contains('sure');
      arm(!armed);
      if (armed) action();
    },
  }, icon('trash-2'), label);
  return node;
}

function errorText(error) {
  const key = `error.${error?.code}`;
  return t(key in texts[lang] ? key : 'error.disk', { detail: error?.detail });
}

function toast(text, bad) {
  toastBox.replaceChildren(icon(bad ? 'triangle-alert' : 'check'), el('span', {}, text));
  toastBox.className = bad ? 'show bad' : 'show';
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => (toastBox.className = ''), 5000);
}

const fail = (error, name) => toast((name ? `${name}: ` : '') + errorText(error), true);
const report = (error) => (place ? fail : say)(error);
const run = (name, args) => invoke(name, args).catch(report);
const link = (name) => run('open_link', { name });

// Start

function buildHome() {
  const entry = (name, symbol, onclick, count) =>
    (view[name] = el('button', { onclick }, icon(symbol), el('span', {}, t(name)), count));
  const [under, over] = [0, 1].map(() => el('span', { className: 'label' }));
  view = { under, over, version: el('p', { className: 'version' }), line: el('p'), message: el('div'), news: el('aside') };
  view.count = el('span', { className: 'count' });
  view.size = el('button', { onclick: () => frame.toggleMaximize() });
  view.shader = el('span', { className: 'count' });
  view.chosen = el('span', { className: 'count' });
  view.start = el('button', { className: 'start', onclick: () => (phase === 'done' ? run('show_official') : start()) },
    el('span', { className: 'back' }),
    el('span', { className: 'sheet' },
      el('span', { className: 'layer' }, under, icon('external-link')),
      el('span', { className: 'layer over', 'aria-hidden': 'true' }, over, el('span', { className: 'go' }, icon('play')))));
  view.below = el('div', { className: 'below' },
    el('div', {}, view.line),
    el('div', { role: 'status' }, el('div', {}, view.message)));
  home.replaceChildren(
    el('div', { className: 'column' },
      el('h1', {}, el('img', { src: 'img/plane.svg', alt: '' }), 'PaperClient'),
      view.version, view.start, view.below,
      el('nav', {},
        entry('instances', 'layers', () => open('instances'), view.chosen),
        entry('servers', 'server', () => open('servers')),
        entry('mods', 'layout-grid', () => open('mods'), view.count),
        entry('shaders', 'sun', () => open('shaders'), view.shader),
        entry('settings', 'settings', () => open('settings')),
        entry('folder', 'folder', () => run('open_game_folder')),
        el('button', { onclick: () => link('discord') }, icon('message-circle'), el('span', {}, 'Discord')))),
    view.news);
  bar.replaceChildren(
    el('button', { 'aria-label': t('minimize'), onclick: () => frame.minimize() }, icon('minus')),
    view.size,
    el('button', { 'aria-label': t('close'), onclick: () => frame.close() }, icon('x')));
  sized();
  drop.replaceChildren(el('div', {}, el('span', { className: 'tile' }, icon('file-plus-2')), el('strong', {}, t('drop')), el('p', {}, t('dropText'))));
}

// Zeigt am Knopf, was der nächste Klick macht
async function sized() {
  const big = await frame.isMaximized();
  view.size.setAttribute('aria-label', t(big ? 'restore' : 'enlarge'));
  view.size.replaceChildren(icon(big ? 'restore' : 'square'));
  localStorage.setItem('big', big ? 1 : '');
}

function paint() {
  const { state, version, minecraft, bytes, active, shader } = data;
  view.version.textContent = version ? t('version', { version, minecraft }) : '';
  view.count.textContent = active || '';
  view.shader.textContent = shader ?? '';
  // Iris gibt es für 1.8.9 nicht
  view.shaders.hidden = minecraft === '1.8.9';
  view.chosen.textContent = data.instances.length > 1 ? data.instance.name : '';
  if (view.sideCount) view.sideCount.textContent = active || '';
  if (place === 'shaders') view.sub.textContent = t(shader ? 'shaderOn' : 'shadersOff', { name: shader });
  if (phase !== 'work') {
    progress(phase === 'done' ? 0 : 1);
    view.under.textContent = view.over.textContent = !version && !checking && data.official ? t('retry') : t(`start.${phase === 'done' ? 'done' : { new: 'new', update: 'update', broken: 'update' }[state] ?? 'ready'}`);
  }
  view.start.classList.toggle('work', phase === 'work');
  view.start.classList.toggle('done', phase === 'done');
  view.line.textContent = checking && state === 'unknown' ? t('checking')
    : state === 'unknown' ? ''
    : offline ? t('offline')
    : t(`line.${data.game > bytes / 2 && state !== 'update' ? 'game' : state}`, { version, size: megabytes(bytes) });
  const notes = data.notes[lang] ?? data.notes.en ?? [];
  view.news.replaceChildren(
    ...(crash ? [crashCard()] : []),
    ...(data.newer ? [newerCard()] : []),
    ...(notes.length ? [el('div', { className: 'news' }, el('h2', {}, t('news', { version })), el('ul', {}, notes.map((note) => el('li', {}, note))))] : []));
}

// Letzter Absturz der gewählten Instanz
async function checkCrash() {
  const next = data?.official ? await invoke('last_crash').catch(() => null) : null;
  if (next?.time === crash?.time && next?.file === crash?.file) return;
  crash = next;
  paint();
}

async function closeCrash() {
  const { time } = crash;
  crash = null;
  paint();
  await run('dismiss_crash', { time });
}

function crashCard() {
  const [first, ...more] = crash.mods;
  const name = first?.name;
  const without = async () => {
    if (phase === 'work' || checking || renewing != null) return;
    try {
      await work('toggle_mod', { file: first.file, on: false });
    } catch (error) {
      return fail(error, name);
    }
    forget();
    await closeCrash();
    await sync();
    start();
  };
  const actions = first ? [button('play', t('crashWithout'), without, 'button white')]
    : crash.kind === 'memory' ? [button('settings', t('settings'), () => open('settings'), 'button white')]
    : [button('message-circle', t('crashHelp'), () => link('discord'), 'button white')];
  return el('div', { className: 'news newer crash', role: 'status' },
    el('h2', {}, icon('triangle-alert'), t('crash')),
    el('p', { className: 'faint' }, t(`crash.${crash.kind}`, { name })),
    ...(more.length ? [el('p', { className: 'faint' }, t('crashMore', { names: more.map((m) => m.name).join(', ') }))] : []),
    el('div', { className: 'actions' }, ...actions, button('', t('crashClose'), closeCrash)));
}

function newerCard() {
  const { version, size } = data.newer;
  const direct = size && !manual;
  view.renew = direct
    ? button('download', renewing == null ? t('renew') : renewText(), renew, 'button white')
    : button('external-link', t('download'), () => link('launcher'));
  view.renew.ariaDisabled = renewing != null;
  return el('div', { className: 'news newer' },
    el('h2', {}, t('newer', { version })),
    el('p', { className: 'faint' }, direct ? t('newerText', { size: megabytes(size) }) : t('newerPage')),
    view.renew);
}

const renewText = () => (renewing < 1 ? t('renewing', { percent: Math.floor(renewing * 100) }) : t('restarting'));

async function renew() {
  if (renewing != null || phase === 'work' || checking) return;
  renewing = 0;
  load = [0, data.newer.size];
  onLoad = () => {
    renewing = load[0] / load[1];
    view.renew.lastChild.textContent = renewText();
  };
  paint();
  try {
    await invoke('update_launcher');
  } catch (error) {
    renewing = null;
    onLoad = () => {};
    manual = ['update_place', 'update_broken'].includes(error?.code);
    paint();
    fail(error);
  }
}

function progress(part) {
  view.start.style.setProperty('--part', part);
}

function say(message) {
  said = message;
  view.below.classList.toggle('open', !!message);
  if (!message) return;
  const good = message === 'done';
  const actions = {
    open: [button('', t('showWindow'), () => run('show_official'))],
    no_launcher: [button('download', t('download'), () => link('minecraft')), button('', t('choose'), choose)],
  }[message.code] ?? [];
  view.message.className = good ? 'message' : 'message bad';
  view.message.replaceChildren(
    el('span', { className: 'tile' }, icon(good ? 'check' : 'triangle-alert')),
    el('p', {}, good ? t(data.elsewhere ? 'doneElsewhere' : 'done', { name: data.instance.name }) : errorText(message)),
    el('div', { className: 'actions' }, actions));
}

async function start(target) {
  if (phase === 'work' || checking || renewing != null) return;
  if (data.official && !data.version) return refresh();
  phase = 'work';
  load = [0, data.bytes];
  say();
  paint();
  const box = view.start.getBoundingClientRect();
  world.takeoff(box.x + box.width / 2, box.y + box.height / 2);
  const begin = performance.now();
  let open = true;
  let problem;
  invoke('play').catch((error) => (problem = error)).finally(() => (open = false));
  for (let part = 0; !problem && (open || part < 1); await wait(40)) {
    const real = open ? (load[1] ? load[0] / load[1] : 0.9) : 1;
    part = Math.min(real, (performance.now() - begin) / 1200);
    progress(part);
    world.progress(part);
    view.under.textContent = view.over.textContent = working(part);
  }
  if (problem) {
    world.abort();
    phase = 'idle';
    await sync();
    return say(problem);
  }
  if (target) await invoke('join_server', { address: target, wait: true }).catch(fail);
  phase = 'done';
  stamp = Date.now();
  await sync();
  say('done');
  await world.arrive();
  await wait(4000);
  const { after } = data.settings;
  if (place || after === 'stay') return;
  if (after === 'close') frame.close();
  else frame.minimize();
}

async function sync() {
  data = await invoke('overview');
  paint();
  checkCrash();
}

async function refresh() {
  phase = 'idle';
  checking = true;
  stamp = Date.now();
  let problem;
  say();
  paint();
  try {
    data = await invoke('refresh');
    offline = data.offline;
  } catch (error) {
    problem = error;
    data = await invoke('overview');
    offline = true;
  }
  checking = false;
  paint();
  checkCrash();
  if (phase !== 'idle') return;
  if (!data.official) say({ code: 'no_launcher' });
  else if (!data.version) say(problem ?? { code: 'no_client' });
}

// Zurück im Fenster: Wurde inzwischen etwas installiert oder geschlossen?
async function look() {
  if (!data || phase === 'work' || renewing != null) return;
  checkCrash();
  const age = Date.now() - stamp;
  if (phase === 'done') {
    if (age > 30e3 && !(await invoke('official_open')) && phase === 'done') refresh();
  } else if (data.official) {
    if (age > 18e5) refresh();
  } else {
    await sync();
    if (!data.official) return;
    say();
    if (place === 'settings') draw();
  }
}

async function choose() {
  try {
    data = await invoke('choose_program');
    forget();
    paint();
    if (data.official) say();
    if (place === 'settings') draw();
  } catch (error) {
    report(error);
  }
}

// Seiten

function open(name) {
  if (place !== name) tab = 'installed';
  desk = null;
  if (!place) {
    page.hidden = false;
    home.inert = true;
    document.documentElement.classList.add('covered');
    world.page(true);
  }
  place = name;
  draw();
  side.querySelector('[aria-current]').focus();
}

async function back() {
  if (!place) return;
  const from = view[place];
  place = '';
  turns++;
  clearTimeout(typing);
  home.inert = false;
  document.documentElement.classList.remove('covered');
  world.page(false);
  from.focus();
  await page.animate([{}, { opacity: 0, transform: 'translateY(.75rem) scale(.985)' }], still ? 0 : 170).finished;
  if (!place) page.hidden = true;
}

function draw() {
  const entry = (name, symbol, count) =>
    el('button', { onclick: () => open(name), ...(place === name && { 'aria-current': 'page' }) }, icon(symbol), el('span', {}, t(name)), count);
  view.sideCount = el('span', { className: 'count' }, data.active || '');
  side.replaceChildren(
    el('p', { className: 'brand' }, el('img', { src: 'img/plane.svg', alt: '' }), 'PaperClient'),
    el('button', { onclick: back }, icon('arrow-left'), el('span', {}, t('back'))),
    entry('instances', 'layers'),
    entry('servers', 'server'),
    entry('mods', 'layout-grid', view.sideCount),
    ...(data.minecraft === '1.8.9' ? [] : [entry('shaders', 'sun')]),
    entry('settings', 'settings'),
    ...(data.instances.length > 1 ? [el('button', { className: 'chip', title: data.instance.name, onclick: () => open('instances') }, plane(data.instance.color), el('span', {}, data.instance.name))] : []),
    el('small', {}, t('launcherVersion', { version: data.launcher })));
  turns++;
  clearTimeout(typing);
  refill = recheck = () => {};
  if (kinds[place]) drawShelf(kinds[place]);
  else if (place === 'instances') drawInstances();
  else if (place === 'servers') drawServers();
  else drawSettings();
}

// Der Kern macht nur eins zur Zeit
function work(name, args) {
  const job = queue.then(() => invoke(name, args)).finally(() => finished++);
  queue = job.catch(() => {});
  return job;
}

// Ändert sich beim Lesen etwas, ist die Antwort schon wieder alt
async function read(name) {
  for (;;) {
    const before = finished;
    const answer = await invoke(name);
    if (before === finished) return answer;
  }
}

const browse = (kind, query = '', offset = 0) => invoke('search', { kind, query, offset });

const first = (kind) => (popular[kind] ??= browse(kind).catch((error) => {
  delete popular[kind];
  throw error;
}));

// Anderer Minecraft Launcher, anderer Spielordner
function forget() {
  changes++;
  for (const kind in popular) delete popular[kind];
}

// Nach jeder Änderung: Karten bleiben stehen, nur ihr Stand wird neu geholt
function changed() {
  const mine = ++changes;
  sync();
  for (const kind in popular) {
    browse(kind).then((answer) => {
      if (mine !== changes) return;
      popular[kind] = answer;
      for (const hit of answer.hits) marks.get(hit.project_id)?.(hit.installed);
    }, () => {});
  }
}

function drawShelf(kind) {
  let load;
  const list = el('div', { className: 'scroll' });
  const field = el('input', {
    type: 'search',
    placeholder: t(`search.${kind}`),
    'aria-label': t(`search.${kind}`),
    maxLength: 80,
    spellcheck: false,
    oninput: () => {
      if (tab === 'modrinth') {
        clearTimeout(typing);
        typing = setTimeout(load, 300);
      } else if (field.value.trim()) pick('modrinth', 300);
    },
  });
  const check = () => {
    all.ariaDisabled = updating.has(kind);
    all.lastChild.textContent = t(updating.has(kind) ? 'updating' : 'updateAll');
    const mine = (updates = invoke('find_updates', { kind }).catch(() => ({})));
    mine.then((found) => {
      if (mine === updates) all.hidden = !updating.has(kind) && !Object.keys(found).length;
    });
  };
  const all = button('refresh-cw', '', async () => {
    updating.add(kind);
    all.ariaDisabled = true;
    all.lastChild.textContent = t('updating');
    try {
      await work('update', { kind });
      toast(t('toast.updated'));
    } catch (error) {
      fail(error);
    }
    updating.delete(kind);
    if (document.activeElement === all) field.focus();
    recheck(kind);
    refill(kind);
    changed();
  }, 'button white');
  const pick = (name, delay) => {
    const inside = list.contains(document.activeElement);
    clearTimeout(typing);
    turns++;
    tab = name;
    tabs.querySelector(`[value=${name}]`).checked = true;
    marks.clear();
    refill = () => {};
    if (name === 'installed') {
      field.value = '';
      showInstalled(kind, list, field);
    } else {
      load = showModrinth(kind, list, field);
      if (delay) typing = setTimeout(load, delay);
      else load();
    }
    list.scrollTop = 0;
    if (inside) field.focus();
  };
  const tabs = choice('tab', t(place), [['installed', t('installed')], ['modrinth', t('modrinth')]], tab, pick);
  const file = button('plus', t('addFile'), () => add(invoke('pick_files', { kind })));
  file.title = t('dropHint');
  all.hidden = !updating.has(kind);
  recheck = (which) => which === kind && kinds[place] === kind && check();
  view.sub = el('p', { className: 'sub' });
  view.pick = pick;
  content.replaceChildren(
    el('header', {}, el('div', {}, el('h1', {}, t(place)), view.sub), tabs),
    el('div', { className: 'tools' }, el('label', { className: 'finder' }, icon('search'), field), all, file),
    list);
  check();
  pick(tab);
  paint();
}

function tile(source, symbol) {
  const box = el('span', { className: 'tile' }, icon(symbol));
  if (source) {
    const image = el('img', { alt: '', onload: () => box.replaceChildren(image) });
    image.src = source;
  }
  return box;
}

const symbols = { mod: 'puzzle', shader: 'sun' };
const ghosts = (length) => Array.from({ length }, () => el('div', { className: 'card ghost' }));

function problem(box, error, retry) {
  const held = box.contains(document.activeElement);
  const again = button('refresh-cw', t('retry'), () => {
    again.ariaDisabled = true;
    again.firstChild.replaceWith(icon('loader-circle'));
    retry();
  });
  box.replaceChildren(el('p', {}, errorText(error)), again);
  if (held) again.focus();
}

function solved(box, next) {
  const held = box.contains(document.activeElement);
  box.replaceChildren();
  if (held) next?.focus();
}

async function showInstalled(kind, list, field) {
  const turn = turns;
  const shader = kind === 'shader';
  const { sub } = view;
  const cards = new Map();
  const grid = el('div', { className: 'grid' });
  const note = el('div', { className: 'foot', role: 'status' });
  const about = el('p', { role: 'status' });
  const power = toggle(t('loader'), false, async (on) => {
    if (about.textContent === t('loader.missing')) about.textContent = t('loader.loading');
    return (await ask('shader_loader', { on })).loader === 'ready';
  });
  let items = [];

  // Solange ein Befehl läuft, gilt kein zweiter, danach zählt nur seine Antwort
  async function ask(name, args) {
    let answer;
    list.classList.toggle('busy', shader);
    try {
      return (answer = await work(name, args));
    } finally {
      list.classList.remove('busy');
      refill(kind, answer);
      changed();
    }
  }

  function count() {
    if (turn !== turns || shader) return;
    sub.textContent = items.length ? t('active', { on: items.filter((item) => item.enabled).length, all: items.length }) : t('none');
  }

  function card(item) {
    const version = el('p', { className: 'faint' });
    const text = el('p', { className: 'text' });
    const control = item.fixed ? el('span', { className: 'lock', title: t('fixed') }, icon('lock'))
      : toggle(item.name, item.enabled, async (on) => {
        if (shader) return (await ask('use_shader', { file: on ? item.file : '' })).packs.some((pack) => pack.file === item.file && pack.enabled);
        await work('toggle_mod', { file: item.file, on });
        item.enabled = on;
        count();
        sync();
        // Iris läuft nur mit Sodium, der Kern schaltet beide passend
        if (item.id === 'iris' || item.id === 'sodium') refill(kind);
      });
    const remove = item.fixed ? null : twice(t('remove'), t('sure'), () => {
      if (!remove.closest('.busy')) ask(`remove_${kind}`, { file: item.file }).catch(fail);
    });
    return {
      node: el('article', { className: 'card' },
        tile(item.icon, symbols[kind]),
        el('div', {}, el('h2', { title: item.name }, item.name), version),
        control, text, remove),
      async show(now) {
        item = now;
        if (!item.fixed) control.setAttribute('aria-checked', item.enabled);
        text.textContent = text.title = shader ? t(item.enabled ? 'packOn' : 'packOff') : item.text;
        version.textContent = item.version ?? '';
        const next = (await updates)[item.file];
        if (next) version.textContent = t('newVersion', { version: next });
        version.classList.toggle('fresh', !!next);
      },
    };
  }

  async function fill(answer) {
    try {
      answer ??= await read(`list_${kind}s`);
    } catch (error) {
      if (turn === turns) problem(note, error, fill);
      return;
    }
    if (turn !== turns) return;
    items = shader ? answer.packs : answer;
    solved(note, field);
    count();
    if (shader) {
      power.setAttribute('aria-checked', answer.loader === 'ready');
      about.textContent = t(`loader.${answer.loader}`);
      data.shader = items.find((pack) => pack.enabled)?.name;
      paint();
    }
    const height = grid.offsetHeight;
    const nodes = items.map((item) => {
      if (!cards.has(item.file)) cards.set(item.file, card(item));
      cards.get(item.file).show(item);
      return cards.get(item.file).node;
    });
    for (const node of [...grid.children]) {
      if (nodes.includes(node)) continue;
      const beside = node.nextElementSibling ?? node.previousElementSibling;
      if (node.contains(document.activeElement)) (beside?.querySelector('.twice') ?? field).focus();
      node.remove();
    }
    nodes.forEach((node, i) => grid.children[i] !== node && grid.insertBefore(node, grid.children[i] ?? null));
    if (list.scrollTop) list.scrollTop += Math.max(0, grid.offsetHeight - height);
  }

  const hits = el('div', { className: 'grid' }, ghosts(6));
  const hint = el('div', { className: 'foot', role: 'status' });
  async function suggest() {
    try {
      const answer = await first(kind);
      if (turn !== turns) return;
      hits.replaceChildren(...answer.hits.filter((hit) => !hit.installed).slice(0, 6).map((hit) => hitCard(kind, hit)));
      solved(hint, hits.querySelector('button'));
    } catch (error) {
      if (turn !== turns) return;
      hits.replaceChildren();
      problem(hint, error, suggest);
    }
  }

  const shelf = el('div', { className: 'shelf' },
    shader ? el('div', { className: 'card loader' }, row(t('loader'), about, power)) : null, note, grid);
  list.replaceChildren(shelf);
  refill = (which, answer) => which === kind && fill(answer);
  suggest();
  await fill();
  shelf.append(el('section', {},
    el('header', {}, el('h2', {}, t('popular')), button('', t('showAll'), () => view.pick('modrinth'))),
    hits, hint));
}

function showModrinth(kind, list, field) {
  let query = '';
  let offset = 0;
  let more = false;
  const grid = el('div', { className: 'grid' }, ghosts(9));
  const foot = el('div', { className: 'foot', role: 'status' });
  const eye = new IntersectionObserver(([entry]) => {
    if (entry.isIntersecting && more) fetchPage();
  }, { root: list, rootMargin: '300px' });

  async function fetchPage() {
    const turn = ++turns;
    more = false;
    grid.classList.toggle('old', !offset);
    if (offset && !foot.childElementCount) foot.replaceChildren(icon('loader-circle'));
    try {
      const answer = await (query || offset ? browse(kind, query, offset) : first(kind));
      if (turn !== turns) return;
      if (!offset) {
        grid.replaceChildren();
        list.scrollTop = 0;
      }
      const cards = answer.hits.map((hit) => hitCard(kind, hit));
      grid.append(...cards);
      offset += 20;
      more = answer.more;
      solved(foot, cards[0]?.querySelector('button') ?? field);
      if (!grid.childElementCount) foot.textContent = t('nothing', { query });
    } catch (error) {
      if (turn !== turns) return;
      if (!offset) grid.replaceChildren();
      problem(foot, error, fetchPage);
    }
    grid.classList.remove('old');
    eye.unobserve(foot);
    eye.observe(foot);
  }

  if (kind === 'mod') view.sub.textContent = t('found');
  list.replaceChildren(grid, foot);
  return () => {
    query = field.value.trim();
    offset = 0;
    fetchPage();
  };
}

function hitCard(kind, hit) {
  const id = hit.project_id;
  const node = button('', '', async () => {
    pending.add(id);
    show();
    try {
      const count = await work('install', { kind, project: id });
      hit.installed = true;
      toast(t(kind === 'shader' ? 'toast.shader' : count > 1 ? 'toast.more' : 'toast.installed', { name: hit.title, count: count - 1 }));
    } catch (error) {
      fail(error, hit.title);
    }
    pending.delete(id);
    marks.get(id)?.(hit.installed);
    refill(kind);
    changed();
  });
  const show = () => {
    const state = pending.has(id) ? 'installing' : hit.installed ? 'installed' : 'install';
    node.ariaDisabled = state !== 'install';
    node.replaceChildren(icon({ install: 'download', installing: 'loader-circle', installed: 'check' }[state]), el('span', {}, t(state)));
  };
  show();
  marks.set(id, (installed) => {
    hit.installed = installed;
    show();
  });
  const count = number(hit.downloads, { notation: 'compact' });
  return el('article', { className: 'card hit' },
    tile(hit.icon_url, symbols[kind]),
    el('div', {},
      el('h2', {}, el('button', { title: hit.title, onclick: () => link(hit.slug) }, hit.title)),
      el('p', { className: 'faint' }, t('by', { author: hit.author }))),
    el('p', { className: 'text' }, hit.description),
    el('p', { className: 'faint' }, t('downloads', { count })),
    node);
}

async function add(job) {
  try {
    const { mods, shaders } = await job;
    if (!mods && !shaders) return;
    const what = Object.entries({ Mod: mods, Shader: shaders }).filter(([, count]) => count)
      .map(([name, count]) => t((count > 1 ? 'many' : 'one') + name, { count }));
    toast(t('toast.added', { what: new Intl.ListFormat(lang).format(what) }));
    const target = mods ? 'mods' : 'shaders';
    if (place === target) view.pick('installed');
    else open(target);
    changed();
  } catch (error) {
    fail(error);
  }
}

async function save(change) {
  const settings = (data.settings = { ...data.settings, ...change });
  const mine = ++saves;
  // Nacheinander, und nur der letzte Stand zählt
  await (saving = saving.then(async () => {
    if (mine !== saves) return;
    try {
      const next = await invoke('save_settings', { settings });
      if (next.official !== data.official) forget();
      if (mine === saves) data = next;
    } catch (error) {
      fail(error);
    }
  }));
  if (mine !== saves) return;
  apply();
  paint();
  if (!('official' in change) || place !== 'settings') return;
  draw();
  content.querySelector('[name=official]:checked')?.focus();
}

const row = (title, text, ...control) =>
  el('div', { className: 'row' }, el('div', {}, el('h3', {}, title), text && el('p', {}, text)), ...control);

function memoryRow({ own, auto, save: store }) {
  const max = Math.floor((data.memory - 2048) / 512) * 512;
  if (max < 2560) return row(t('memory'), t('memorySmall', { size: gigabytes(data.memory) }));
  const value = el('output');
  const text = el('p');
  const slider = el('input', { type: 'range', min: 2048, max, step: 512, 'aria-label': t('memory') });
  slider.value = own || 4096;
  const show = () => {
    const mb = Number(slider.value);
    const much = !slider.disabled && mb >= data.memory * 0.75;
    value.textContent = slider.disabled ? '' : gigabytes(mb);
    text.textContent = slider.disabled ? auto : t(much ? 'memoryMuch' : 'memoryOwn');
    text.classList.toggle('warn', much);
    slider.style.setProperty('--part', (mb - 2048) / (max - 2048));
  };
  const keep = () => store(slider.disabled ? 0 : Number(slider.value));
  slider.disabled = !own;
  slider.oninput = show;
  slider.onchange = keep;
  show();
  return el('div', { className: 'row memory' },
    el('div', {}, el('h3', {}, t('memory')), text),
    el('div', { className: 'pair' }, el('span', {}, t('automatic')), toggle(t('automatic'), !own, (on) => {
      slider.disabled = on;
      show();
      return keep();
    })),
    el('div', { className: 'range' }, slider, value));
}

// Instanzen

function heading(title, text, ...more) {
  return el('header', {}, el('div', {}, el('h1', { title }, title), el('p', { className: 'sub' }, text)), ...more);
}

// Danach gehört alles auf den Seiten zu einer anderen Instanz
async function change(name, args, text) {
  data = await work(name, args);
  forget();
  if (phase === 'done') phase = 'idle';
  say(!data.version && data.minecrafts.length ? { code: 'no_client' } : undefined);
  paint();
  checkCrash();
  toast(text());
  desk = null;
  if (place !== 'instances') return;
  draw();
  content.querySelector('.chosen .button')?.focus();
}

function drawInstances() {
  if (desk?.gone) return drawDelete(desk.gone);
  if (desk?.share) return drawShare(desk.share);
  if (desk?.redeem) return drawRedeem();
  if (desk?.import) return drawImport();
  if (desk) return drawEditor(desk.own);
  const list = el('div', { className: 'scroll' }, el('div', { className: 'grid' }, data.instances.map(instanceCard)));
  content.replaceChildren(
    heading(t('instances'), t('instancesText'), el('div', { className: 'pair' },
      button('import', t('import'), () => show({ import: true })),
      button('download', t('redeem'), () => show({ redeem: true })),
      button('plus', t('newInstance'), () => show({ own: null }), 'button white'))),
    list);
}

function show(next) {
  desk = next;
  draw();
  (content.querySelector('input:not([type=radio])') ?? content.querySelector('.button'))?.focus();
}

function instanceCard(own) {
  const chosen = own.id === data.instance.id;
  const name = { name: own.name };
  const busy = async (node, action) => {
    if (list().classList.contains('busy')) return;
    list().classList.add('busy');
    node.ariaDisabled = true;
    try {
      await action();
    } catch (error) {
      fail(error);
      onLoad = () => {};
      if (place === 'instances' && !desk) draw();
    }
  };
  const list = () => node.closest('.scroll');
  const pick = button(chosen ? 'check' : '', t(chosen ? 'selected' : 'select'), () =>
    busy(pick, () => change('select_instance', { id: own.id }, () => t('toast.selected', name))));
  pick.ariaDisabled = chosen;
  const copy = small('copy', t('duplicate'), () => busy(copy, async () => {
    load = [0, 0];
    pick.ariaDisabled = true;
    onLoad = () => (pick.lastChild.textContent = t('copying', { percent: load[1] ? Math.floor((load[0] / load[1]) * 100) : 0 }));
    onLoad();
    await change('duplicate_instance', { id: own.id }, () => t('toast.created', { name: data.instance.name }));
    onLoad = () => {};
  }));
  const node = el('article', { className: chosen ? 'card instance chosen' : 'card instance' },
    plane(own.color),
    el('div', {},
      el('h2', { title: own.name }, own.name),
      el('p', { className: 'faint' }, [own.id ? null : t('standard'), `Minecraft ${own.minecraft || (data.minecrafts[0] ?? '')}`].filter(Boolean).join(' · '))),
    el('p', { className: 'text' }, own.mods ? t(own.mods > 1 ? 'modsActive' : 'modActive', { count: own.mods }) : t('noMods')),
    el('div', { className: 'deeds' }, pick, copy,
      small('share-2', t('share'), () => show({ share: own })),
      own.id ? small('pencil', t('edit'), () => show({ own })) : null,
      own.id ? small('trash-2', t('remove'), () => show({ gone: own })) : null));
  return node;
}

const colors = ['ink', 'blue', 'teal', 'green', 'amber', 'red', 'pink', 'violet'];

function drawEditor(own) {
  const wish = own ? { name: own.name, color: own.color, minecraft: own.minecraft, memory: own.memory }
    : { name: '', color: colors[1 + ((data.instances.length - 1) % 7)], minecraft: data.minecrafts[0] ?? '', memory: 0 };
  const look = plane(wish.color);
  const field = el('input', {
    type: 'text', className: 'field', value: wish.name, placeholder: t('nameHint'), 'aria-label': t('name'), maxLength: 40, spellcheck: false,
    oninput: () => (wish.name = field.value),
    onkeydown: (event) => event.key === 'Enter' && store(),
  });
  const swatches = el('div', { className: 'swatches', role: 'radiogroup', 'aria-label': t('color') }, colors.map((color) =>
    el('label', { className: `plane ${color}`, title: t(`color.${color}`) },
      el('input', { type: 'radio', name: 'color', value: color, checked: color === wish.color, 'aria-label': t(`color.${color}`), onchange: () => {
        wish.color = color;
        look.className = `tile plane ${color}`;
      } }), icon('check'))));
  const versions = [...new Set([...data.minecrafts, ...(wish.minecraft ? [wish.minecraft] : [])])];
  const keep = button('check', t(own ? 'save' : 'create'), store, 'button white');
  async function store() {
    if (keep.ariaDisabled === 'true') return;
    keep.ariaDisabled = true;
    try {
      const args = own ? { id: own.id, wish } : { wish };
      await change(own ? 'edit_instance' : 'create_instance', args, () => (own ? t('toast.saved') : t('toast.created', { name: data.instance.name })));
    } catch (error) {
      fail(error);
      keep.ariaDisabled = false;
      if (['name_empty', 'name_taken'].includes(error?.code)) field.focus();
    }
  }
  content.replaceChildren(
    heading(t(own ? 'editInstance' : 'newInstance'), t('instancesText')),
    el('div', { className: 'scroll' },
      el('section', { className: 'group' }, el('div', {},
        el('div', { className: 'row' }, look, el('div', { className: 'wide' }, el('h3', {}, t('name')), el('p', {}, t('nameText'))), field),
        row(t('color'), '', swatches),
        versions.length > 1
          ? row(t('minecraft'), own ? t('minecraftText') : '', choice('minecraft', t('minecraft'), versions.map((v) => [v, v]), wish.minecraft, (v) => (wish.minecraft = v)))
          : row(t('minecraft'), t('minecraftOnly', { version: versions[0] ?? '' })),
        memoryRow({ own: wish.memory, auto: t('memoryGlobal'), save: (memory) => (wish.memory = memory) }))),
      el('div', { className: 'ends' }, keep, button('', t('cancel'), () => show(null)))));
}

async function drawDelete(own) {
  const turn = turns;
  const loss = el('ul', {}, el('li', {}, t('counting')));
  const sure = button('trash-2', t('deleteNow'), async () => {
    sure.ariaDisabled = true;
    try {
      await change('delete_instance', { id: own.id }, () => t('toast.deleted', { name: own.name }));
    } catch (error) {
      fail(error);
      sure.ariaDisabled = false;
    }
  }, 'button warn');
  sure.ariaDisabled = true;
  content.replaceChildren(
    heading(t('deleteInstance', { name: own.name }), `Minecraft ${own.minecraft}`),
    el('div', { className: 'scroll' },
      el('section', { className: 'group' }, el('div', { className: 'loss' }, plane(own.color),
        el('div', {}, el('h3', {}, t('deleteText')), loss, el('p', {}, t('deleteKeep'))))),
      el('div', { className: 'ends' }, button('', t('cancel'), () => show(null)), sure)));
  try {
    const { worlds, mods, shaders, screenshots, bytes } = await invoke('instance_contents', { id: own.id });
    if (turn !== turns) return;
    const first = worlds.slice(0, 5).join(', ');
    const names = worlds.length > 5 ? t('lossMore', { names: first, count: worlds.length - 5 }) : first;
    const lines = [
      worlds.length && t(worlds.length > 1 ? 'lossWorlds' : 'lossWorld', { count: worlds.length, names }),
      mods && t(mods > 1 ? 'manyMod' : 'oneMod', { count: mods }),
      shaders && t(shaders > 1 ? 'manyShader' : 'oneShader', { count: shaders }),
      screenshots && t(screenshots > 1 ? 'lossScreenshots' : 'lossScreenshot', { count: screenshots }),
      t('lossSettings'), t('lossProfile'), t('lossSize', { size: megabytes(bytes) }),
    ];
    loss.replaceChildren(...lines.filter(Boolean).map((line) => el('li', {}, line)));
    sure.ariaDisabled = false;
  } catch (error) {
    if (turn !== turns) return;
    loss.replaceChildren(el('li', {}, errorText(error)));
  }
}

// Code für Freunde

async function drawShare(own) {
  const turn = turns;
  const note = el('p', {}, t('shareMaking'));
  const field = el('textarea', { className: 'field code', readOnly: true, rows: 5, 'aria-label': t('code'), onfocus: () => field.select() });
  const copy = button('copy', t('copyCode'), async () => {
    field.select();
    try {
      await navigator.clipboard.writeText(field.value);
    } catch {
      document.execCommand('copy');
    }
    toast(t('toast.copied'));
  }, 'button white');
  copy.ariaDisabled = true;
  content.replaceChildren(
    heading(t('shareTitle', { name: own.name }), t('shareText')),
    el('div', { className: 'scroll' },
      el('section', { className: 'group' }, el('div', {}, el('div', { className: 'row' }, el('div', {}, field, note)))),
      el('div', { className: 'ends' }, copy, button('', t('back'), () => show(null)))));
  try {
    const { code, count, unknown } = await invoke('share_instance', { id: own.id });
    if (turn !== turns) return;
    field.value = code;
    note.textContent = [t('shareCount', { count }), unknown.length && t('shareUnknown', { names: unknown.join(', ') })].filter(Boolean).join('. ');
    copy.ariaDisabled = false;
  } catch (error) {
    if (turn === turns) note.textContent = errorText(error);
  }
}

function drawRedeem() {
  const turn = turns;
  let code = '';
  const list = el('div');
  const field = el('textarea', { className: 'field code', rows: 5, placeholder: t('codeHint'), 'aria-label': t('code'), maxLength: 4000, spellcheck: false, oninput: () => list.replaceChildren() });
  const look = button('search', t('codeLook'), async () => {
    look.ariaDisabled = true;
    code = field.value;
    try {
      const found = await invoke('read_code', { code });
      if (turn === turns && code === field.value) preview(found);
    } catch (error) {
      if (turn === turns) fail(error);
    }
    look.ariaDisabled = false;
  }, 'button white');
  function preview({ name, color, minecraft, items }) {
    const title = el('input', { type: 'text', className: 'field', value: name, 'aria-label': t('name'), maxLength: 40, spellcheck: false });
    const create = button('check', t('codeCreate'), async () => {
      create.ariaDisabled = look.ariaDisabled = true;
      load = [0, 0];
      onLoad = () => (create.lastChild.textContent = t('codeLoading', { percent: load[1] ? Math.floor((load[0] / load[1]) * 100) : 0 }));
      onLoad();
      try {
        await change('create_shared', { code, name: title.value }, () => t('toast.created', { name: data.instance.name }));
      } catch (error) {
        fail(error);
        create.ariaDisabled = look.ariaDisabled = false;
        create.lastChild.textContent = t('codeCreate');
        if (['name_empty', 'name_taken'].includes(error?.code)) title.focus();
      }
      onLoad = () => {};
    }, 'button white');
    list.replaceChildren(
      el('section', { className: 'group' }, el('div', {},
        el('div', { className: 'row' }, plane(color), el('div', { className: 'wide' }, el('h3', {}, t('name')), el('p', {}, `Minecraft ${minecraft}`)), title))),
      el('section', { className: 'group' }, el('h2', {}, t('codeItems')),
        el('div', {}, items.length ? items.map((item) => el('div', { className: 'row' }, tile(item.icon_url, symbols[item.shader ? 'shader' : 'mod']), el('div', { className: 'wide' }, el('h3', {}, item.title)))) : row(t('codeEmpty')))),
      el('div', { className: 'ends' }, create));
  }
  content.replaceChildren(
    heading(t('redeemTitle'), t('redeemText')),
    el('div', { className: 'scroll' },
      el('section', { className: 'group' }, el('div', {}, el('div', { className: 'row' }, el('div', {}, field)))),
      el('div', { className: 'ends' }, look, button('', t('cancel'), () => show(null))),
      list));
}

// Von anderen Programmen übernehmen

async function drawImport() {
  const turn = turns;
  const list = el('div', { className: 'scroll' }, el('div', { className: 'foot' }, t('importLooking')));
  content.replaceChildren(heading(t('importTitle'), t('importText', { name: data.instance.name }), button('', t('back'), () => show(null))), list);
  let sources;
  try {
    sources = await invoke('import_sources');
  } catch (error) {
    if (turn === turns) problem(list.firstChild, error, draw);
    return;
  }
  if (turn !== turns) return;
  list.replaceChildren(...(sources.length ? sources.map(sourceGroup) : [el('div', { className: 'foot' }, t('importNone'))]));
}

function sourceGroup({ id, app, name, offers }) {
  const parts = new Set(offers.map((offer) => offer.part).filter((part) => part !== 'screenshots'));
  const what = (all) => new Intl.ListFormat(lang).format(all.map(({ part }) => t(`part.${part}`)));
  const take = button('import', t('take'), async () => {
    if (!parts.size) return;
    take.ariaDisabled = true;
    take.lastChild.textContent = t('taking');
    try {
      const done = await work('import_run', { id, parts: [...parts] });
      const bad = done.filter((one) => one.failed);
      const good = done.filter((one) => one.count);
      if (bad.length) toast(t('toast.importFailed', { what: what(bad) }), true);
      else toast(good.length ? t('toast.imported', { what: what(good) }) : t('toast.importNothing'));
      changed();
      if (desk?.import) draw();
    } catch (error) {
      fail(error);
      take.ariaDisabled = false;
      take.lastChild.textContent = t('take');
    }
  }, 'button white');
  return el('section', { className: 'group' }, el('h2', {}, t(`import.${app}`, { name })), el('div', {},
    offers.map(({ part, count, bytes }) =>
      row(t(`part.${part}`), t(`partText.${bytes ? 'files' : part in { hud: 1, keys: 1, servers: 1 } ? part : 'files'}`, { count, size: megabytes(bytes) }),
        toggle(t(`part.${part}`), parts.has(part), (on) => void (on ? parts.add(part) : parts.delete(part))))),
    row('', app === 'laby' ? t('import.labyText') : '', take)));
}

// Server und Freunde

async function join(address) {
  try {
    if (await invoke('join_server', { address, wait: phase === 'done' })) return toast(t('toast.joining'));
  } catch (error) {
    return fail(error);
  }
  if (phase === 'done') return toast(t('toast.press'));
  await back();
  start(address);
}

async function drawServers() {
  const turn = turns;
  const list = el('div', { className: 'scroll' }, el('div', { className: 'grid' }, ghosts(6)));
  content.replaceChildren(heading(t('servers'), t('serversText'), button('refresh-cw', t('renew'), draw)), list);
  let found;
  try {
    found = await invoke('list_places');
  } catch (error) {
    if (turn !== turns) return;
    list.replaceChildren(el('div', { className: 'foot' }));
    return problem(list.firstChild, error, draw);
  }
  if (turn !== turns) return;
  const { state, friends, places } = found;
  const power = toggle(t('friendsShow'), state !== 'off', async (on) => {
    await invoke('switch_friends', { on });
    if (place === 'servers') draw();
  });
  const reachable = (friend) => Number(!!friend.server) * 2 + Number(friend.world);
  friends.sort((a, b) => reachable(b) - reachable(a));
  list.replaceChildren(
    el('section', { className: 'group' }, el('h2', {}, t('friends')),
      el('div', {}, row(t('friendsShow'), t(`friends.${state}`), power))),
    ...(friends.length ? [el('div', { className: 'grid places' }, friends.map(friendCard))] : []),
    el('section', { className: 'group' }, el('h2', {}, t('servers')),
      places.length ? el('p') : el('div', {}, row('', t('serversNone')))),
    el('div', { className: 'grid places' }, places.map(serverCard)));
  // Höchstens vier zugleich, lange Listen sollen das Netz nicht fluten
  const waiting = [...list.querySelectorAll('[data-address]')];
  const ask = async () => {
    for (let node; turn === turns && (node = waiting.shift()); ) {
      const count = await invoke('ping_server', { address: node.dataset.address }).catch(() => null);
      if (count) node.textContent = t('players', { on: number(count[0]), max: number(count[1]) });
    }
  };
  for (let i = 0; i < 4; i++) ask();
}

function serverCard({ name, address, icon: image, favourite }) {
  const count = el('p', { className: 'text' });
  count.dataset.address = address;
  return el('article', { className: 'card place' },
    tile(image, 'server'),
    el('div', {}, el('h2', { title: name }, name || address), el('p', { className: 'faint' }, address)),
    favourite ? el('span', { className: 'star' }, icon('star')) : null,
    count, button('play', t('join'), () => join(address)));
}

function friendCard({ name, server, world: own }) {
  return el('article', { className: server ? 'card place' : 'card place short' },
    tile(null, 'users'),
    el('div', {}, el('h2', { title: name }, name), el('p', { className: 'faint' }, server ?? t(own ? 'friendWorld' : 'friendNothing'))),
    server ? [el('p', { className: 'text' }), button('play', t('join'), () => join(server))] : null);
}

function drawSettings() {
  const { settings, choices, official, instance } = data;
  const list = el('div', { className: 'scroll' });
  const group = (name, ...rows) => el('section', { className: 'group' }, el('h2', {}, t(name)), el('div', {}, rows));
  const repair = button('refresh-cw', t('repair'), async () => {
    repair.ariaDisabled = true;
    load = [0, 0];
    onLoad = () => (repair.lastChild.textContent = working(load[1] ? load[0] / load[1] : 0));
    onLoad();
    try {
      data = await invoke('repair');
      toast(t('repaired'));
    } catch (error) {
      fail(error);
      data = await invoke('overview');
    }
    onLoad = () => {};
    repair.ariaDisabled = false;
    repair.lastChild.textContent = t('repair');
    paint();
  });
  const remove = twice(t('remove'), t('profileSure'), async () => {
    try {
      data = await invoke('remove_profile');
      toast(t('profileGone'));
      paint();
      if (place === 'settings') draw();
    } catch (error) {
      fail(error);
    }
  });
  list.append(
    group('game',
      memoryRow({
        own: settings.memory,
        auto: instance.memory ? t('memoryElsewhere', { name: instance.name, size: gigabytes(instance.memory) }) : t('memoryAuto'),
        save: (memory) => save({ memory }),
      }),
      row(t('official'), official ? t('officialText') : t('officialNone'),
        choices.length > 1 ? choice('official', t('official'), choices.map((kind) => [kind, t(kind)]), official, (kind) => save({ official: kind })) : null,
        button('', t('chooseOther'), choose))),
    group('app',
      row(t('after'), t('afterText'), choice('after', t('after'), [['stay', t('stay')], ['minimize', t('minimized')], ['close', t('closed')]], settings.after, (after) => save({ after }))),
      row(t('language'), '', choice('language', t('language'), [['', t('automatic')], ['de', 'Deutsch'], ['en', 'English']], settings.language, (language) => save({ language }))),
      row(t('motion'), t(reduced.matches ? 'motionSystem' : 'motionText'), toggle(t('motion'), settings.motion, (motion) => save({ motion })))),
    group('care',
      row(t('repair'), t('repairText'), repair),
      data.profile ? row(t('profile', { name: instance.name }), t('profileText'), remove) : null),
    el('footer', {},
      button('globe', t('website'), () => link('website'), 'plain'),
      button('message-circle', 'Discord', () => link('discord'), 'plain'),
      el('span', {}, t('versions', { launcher: data.launcher, version: data.version ?? '-' }))));
  content.replaceChildren(el('header', {}, el('h1', {}, t('settings'))), list);
}

// Sprache und Bewegung

function apply() {
  still = !data.settings.motion || reduced.matches;
  document.documentElement.classList.toggle('still', still);
  world.motion(!still);
  const next = (data.settings.language || (data.german ? 'de' : navigator.language)).startsWith('de') ? 'de' : 'en';
  if (next === lang) return;
  lang = document.documentElement.lang = next;
  buildHome();
  if (place) draw();
  paint();
  say(said);
  content.querySelector('[name=language]:checked')?.focus();
}

listen('progress', ({ payload }) => {
  load = payload;
  onLoad();
});
listen('tauri://drag-enter', () => (drop.hidden = false));
listen('tauri://drag-leave', () => (drop.hidden = true));
listen('tauri://drag-drop', ({ payload }) => {
  drop.hidden = true;
  if (payload.paths.length) add(work('add_files', { paths: payload.paths }));
});
addEventListener('keydown', (event) => event.key === 'Escape' && (desk ? show(null) : back()));
addEventListener('contextmenu', (event) => !['INPUT', 'TEXTAREA'].includes(event.target.tagName) && event.preventDefault());
// WebKit meldet der Seite unter Linux keinen Fokuswechsel, darum vom Fenster
listen('tauri://blur', () => world.focus(false));
listen('tauri://focus', () => {
  world.focus(true);
  look();
});
reduced.addEventListener('change', apply);

// Groß verlassen heißt groß wieder öffnen
if (localStorage.getItem('big') && !(await frame.isMaximized())) await frame.toggleMaximize();
addEventListener('resize', sized);
data = await invoke('overview');
const { news } = data;
apply();
if (news) toast(news === 'back' ? t('launcherBack') : t('launcherNow', { version: data.launcher }), news === 'back');
refresh();
