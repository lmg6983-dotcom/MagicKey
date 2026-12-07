// 매직키 창 — 치는 대로 계산 · 메모킹 메모 · 앱 · 폴더 · 파일 · 웹 검색 · 웹 AI 줄을 보여 주고, 고른 줄을 실행한다.
//   ↑↓ 고르기 · ← → 할 일 고르기 · Enter 실행 · Shift+Enter 줄 바꿈 (여러 줄 메모: 첫 줄이 제목) · Ctrl+Enter 다른 실행(새 메모: 저장하고 열기) · Ctrl+Shift+C 경로 복사 · Ctrl+Shift+E 폴더 열기 · Esc 지우기 → 닫기
//   아래 캡슐 = 기능, 누르면 켜고 끈다 · 끌면 순서를 바꾼다 (결과 묶음도 그 순서, 이 PC 에 기억) · 단축키 · 기능 설정은 알림 영역 ✦ 오른쪽 클릭 메뉴에도
//   손잡이 · ✦ 를 끌면 창을 옮긴다
const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;
const { getCurrentWindow, LogicalSize, PhysicalPosition } = window.__TAURI__.window;
const win = getCurrentWindow();

const input = document.getElementById('magic-input');
const clearBtn = document.getElementById('magic-clear');
const resultsEl = document.getElementById('magic-results');
const modulesEl = document.getElementById('magic-modules');
const hintEl = document.getElementById('magic-hint');
const box = document.getElementById('magic');

// 기본 순서 = 결과 순서 (계산은 메모 · 파일보다 위). 캡슐을 끌어 바꾼 순서는 magic.order 에
const MODULES = [
  { id: 'memo', chip: '새 메모', name: '새 메모: 쓴 글을 메모킹 새 메모로 저장 (Enter 저장, Ctrl+Enter 저장하고 열기)', memo: true },
  { id: 'schedule', chip: '일정', name: '일정 추가: 날짜가 든 글(내일 3시 치과)을 메모킹 일정 탭에 일정으로 (일정 탭 빠른 추가와 같게)', memo: true },
  { id: 'opms', chip: 'OPMS', name: 'OPMS 검색: 사건번호 · 출원인 · 발명자 · 초성을 쓰면 MagicSystem 으로 찾기 (사내망)', opms: true, defaultOff: true },
  { id: 'calc', chip: '계산', name: '계산기: 1,200 × 3 · 15% * 80000 · 3주 뒤 · 12/25까지 · 9:15부터 18:30까지' },
  { id: 'notes', chip: '메모', name: '메모 검색: 메모킹 메모의 제목 · 내용에서 찾아 메모킹으로 열기 (메모 폴더는 읽기만)', memo: true },
  { id: 'apps', chip: '앱', name: '앱 검색: 시작 메뉴 프로그램을 바로 실행' },
  { id: 'files', chip: '파일', name: '파일 검색: PC 의 파일 · 폴더 이름을 찾아 열기 (내용은 읽지 않음)' },
  { id: 'web', chip: '웹', name: '웹 검색: 검색 사이트에서 찾거나 사이트 주소를 바로 열기' },
  { id: 'ai', chip: 'AI', name: '웹 AI: ChatGPT · Claude · Gemini · Perplexity 에 묻기' },
];
const store = {
  get: (k) => { try { return JSON.parse(localStorage.getItem(k)); } catch { return null; } },
  set: (k, v) => { try { localStorage.setItem(k, JSON.stringify(v)); } catch { /* 기억 못 해도 지금은 된다 */ } },
};
let off = new Set(store.get('magic.off') ?? []); // 캡슐로 꺼 둔 기능 (아직 만지지 않았으면 메모킹 매직키 설정을 따른다 — init 뒤)
let optIn = new Set(store.get('magic.on') ?? []); // 기본값이 꺼짐인 기능(OPMS) 중 켠 것
const DEFAULT_OFF = new Set(MODULES.filter((m) => m.defaultOff).map((m) => m.id));
const isOn = (id) => (DEFAULT_OFF.has(id) ? optIn.has(id) : !off.has(id));
const offList = () => MODULES.map((m) => m.id).filter((id) => !isOn(id));
let order = store.get('magic.order') ?? []; // 캡슐을 끌어 바꾼 순서 (없는 기능은 기본 자리 뒤에)
const rank = (id) => (order.includes(id) ? order.indexOf(id) : 100 + MODULES.findIndex((m) => m.id === id));
// 메모킹이 없으면 '메모' 캡슐, MagicSystem 이 없으면 'OPMS' 캡슐은 없다
const shownModules = () => MODULES.filter((m) => (!m.memo || sites.memo) && (!m.opms || sites.opms)).sort((a, b) => rank(a.id) - rank(b.id));

// 움직임 — 움직임 줄이기 설정이면 바로 그 자리에
const calm = matchMedia('(prefers-reduced-motion: reduce)');
const EASE = 'cubic-bezier(0.22, 1, 0.36, 1)'; // 빨리 출발해 부드럽게 멈춤
const SPRING = 'cubic-bezier(0.34, 1.4, 0.64, 1)'; // 살짝 지나쳤다 돌아옴 (놓을 때 · 켤 때)
// el 을 dx, dy 만큼 떨어진 곳에서 제자리로
function slide(node, dx, dy, easing = EASE) {
  if (calm.matches || (Math.abs(dx) < 0.5 && Math.abs(dy) < 0.5)) return;
  node.animate([{ transform: `translate(${dx}px, ${dy}px)` }, { transform: 'none' }], { duration: 260, easing });
}

let sites = { web: [], ai: [], notice: null, hotkey: '', memo: false, opms: false }; // notice: 단축키를 못 잡았을 때 안내
let res = null; // 마지막 query 결과
// OPMS 저절로 찾기 (사건번호를 온전히 썼거나 찾아 본 번호와 같은 꼴) — 치기를 잠깐 멈추면 한 번만 묻는다
let auto = { query: '', cases: [], total: 0, error: '', loading: false };
let autoTimer = 0;
let rows = [];
let selected = 0;
let activeAct = 0;
let seq = 0;

// ---------- 아래 캡슐 ----------
function renderModules() {
  modulesEl.replaceChildren(...shownModules().map((m) => {
    const chip = el('button', `magic-chip${isOn(m.id) ? ' on' : ''}`);
    chip.type = 'button';
    chip.dataset.mod = m.id;
    chip.title = `${m.name}\n누르면 ${isOn(m.id) ? '꺼요' : '켜요'}, 끌면 순서를 바꿔요`;
    chip.setAttribute('aria-pressed', String(isOn(m.id)));
    chip.append(el('span', 'chip-dot'), m.chip);
    chip.addEventListener('mousedown', (e) => e.preventDefault()); // 입력 칸 포커스 유지
    chip.addEventListener('pointerdown', (e) => dragChip(e, chip));
    chip.addEventListener('mouseenter', () => updateHint([['누르기', isOn(m.id) ? '끄기' : '켜기'], ['끌기', '순서 바꾸기']]));
    chip.addEventListener('mouseleave', () => updateHint());
    chip.addEventListener('click', () => {
      if (chip.dataset.dragged) return; // 끌어 놓은 것은 누른 것이 아님
      setModule(m.id, !isOn(m.id));
      if (!calm.matches) modulesEl.querySelector(`[data-mod="${m.id}"]`)?.animate([{ transform: 'scale(0.9)' }, { transform: 'none' }], { duration: 320, easing: SPRING });
    });
    return chip;
  }));
}

// 캡슐 끌기: 끄는 캡슐은 들려 손을 따라오고, 가리킨 캡슐을 반 넘게 지나면 자리를 바꾼다 (다른 캡슐은 비켜 미끄러짐)
function dragChip(e, chip) {
  if (e.button !== 0 || modulesEl.children.length < 2) return;
  const x0 = e.clientX;
  const y0 = e.clientY;
  let grab = null; // 캡슐 안에서 잡은 곳 (null = 아직 누르기만)
  let last = { x: x0, y: y0 };
  const chips = () => [...modulesEl.children];
  // 제자리(바뀐 순서의 자리)에서 손까지
  const follow = () => {
    chip.style.transform = '';
    const home = chip.getBoundingClientRect();
    chip.style.transform = `translate(${last.x - grab.x - home.left}px, ${last.y - grab.y - home.top}px) scale(1.06)`;
  };
  const move = (ev) => {
    if (!grab) {
      if (Math.hypot(ev.clientX - x0, ev.clientY - y0) < 5) return;
      try {
        chip.setPointerCapture(e.pointerId); // 창 밖으로 나가도 놓을 때까지
      } catch {
        // 붙잡지 못해도 창 안에서는 window 로 받는다
      }
      const r0 = chip.getBoundingClientRect();
      grab = { x: x0 - r0.left, y: y0 - r0.top };
      chip.classList.add('dragging');
      modulesEl.classList.add('sorting');
    }
    last = { x: ev.clientX, y: ev.clientY };
    follow();
    const list = chips();
    const over = list.find((c) => {
      const r = c.getBoundingClientRect();
      return c !== chip && ev.clientX >= r.left && ev.clientX <= r.right && ev.clientY >= r.top - 3 && ev.clientY <= r.bottom + 3;
    });
    if (!over) return;
    const r = over.getBoundingClientRect();
    const after = list.indexOf(over) > list.indexOf(chip);
    if (after ? ev.clientX < r.left + r.width / 2 : ev.clientX > r.left + r.width / 2) return; // 반을 넘어야 (폭이 다른 캡슐끼리 왔다 갔다 하지 않게)
    const before = new Map(list.map((c) => [c, c.getBoundingClientRect()]));
    modulesEl.insertBefore(chip, after ? over.nextSibling : over);
    for (const c of chips()) {
      if (c === chip) continue;
      const a = before.get(c);
      const b = c.getBoundingClientRect();
      slide(c, a.left - b.left, a.top - b.top);
    }
    follow();
  };
  const end = () => {
    removeEventListener('pointermove', move);
    removeEventListener('pointerup', end);
    removeEventListener('pointercancel', end);
    if (!grab) return;
    const from = chip.style.transform; // 놓으면 제자리로 쏙
    chip.style.transform = '';
    chip.classList.remove('dragging');
    modulesEl.classList.remove('sorting');
    if (!calm.matches && from) chip.animate([{ transform: from }, { transform: 'none' }], { duration: 320, easing: SPRING });
    chip.dataset.dragged = '1';
    setTimeout(() => delete chip.dataset.dragged, 0); // 놓을 때 따라오는 click 만 넘긴다
    const ids = chips().map((c) => c.dataset.mod);
    if (ids.join() === order.join()) return;
    order = ids;
    store.set('magic.order', ids);
    render(); // 결과 묶음도 새 순서로
  };
  addEventListener('pointermove', move);
  addEventListener('pointerup', end);
  addEventListener('pointercancel', end);
}

function setModule(id, on) {
  const set = DEFAULT_OFF.has(id) ? optIn : off;
  if (on === DEFAULT_OFF.has(id)) set.add(id);
  else set.delete(id);
  if (DEFAULT_OFF.has(id)) store.set('magic.on', [...optIn]);
  else store.set('magic.off', [...off]);
  invoke('sync_modules', { off: offList() }).catch(() => {}); // 알림 영역 메뉴 체크도 같게
  renderModules();
  search();
}

// ---------- 결과 ----------
// 찾은 낱말을 굵게 (글은 textContent 로만)
function row(r, index, query) {
  const li = el('li', `magic-row kind-${r.kind}`);
  li.setAttribute('role', 'option');
  li.id = `magic-row-${index}`;
  li.dataset.index = String(index);
  li.dataset.mod = r.mod;
  const ico = el('span', 'ico');
  const t = el('div', 't');
  const s = el('div', 's');
  const side = el('span', 'side');
  const txt = el('div', 'txt');
  txt.append(t, s);
  if (r.kind === 'calc') {
    ico.textContent = '=';
    t.textContent = r.value;
    s.textContent = r.detail;
  } else if (r.kind === 'date') {
    ico.append(svg('date'));
    t.textContent = r.value;
    s.textContent = r.detail;
    s.title = r.detail;
  } else if (r.kind === 'new') {
    ico.append(svg('new'));
    t.textContent = '새 메모로 저장';
    s.textContent = query;
  } else if (r.kind === 'remind') {
    ico.append(svg('date')); // 달력 — 일정
    t.textContent = `일정 추가 · ${r.label}`; // 무엇이 저장될지 (메모킹 일정 탭과 같은 해석)
    s.textContent = r.title;
    s.title = '메모킹 일정 탭에 일정으로 넣어요 (알림은 일정 탭에서 고른 기본값)';
  } else if (r.kind === 'more') {
    ico.append(svg('more'));
    t.textContent = `다른 ${r.count.toLocaleString()}건 더 보기`;
    s.textContent = '모두 찾기 창에서 이름 · 경로 · 크기 · 고친 때로 줄 세워 보기';
  } else if (r.kind === 'opms') {
    ico.append(svg('opms'));
    t.textContent = r.more ? `OPMS 다른 ${r.more.toLocaleString()}건 더 보기` : 'OPMS 에서 찾기';
    s.textContent = `'${query.slice(0, 40)}' — 사건번호 · 출원인 · 발명자 · 초성`;
  } else if (r.kind === 'case') {
    ico.append(svg('opms'));
    t.append(highlighted([r.ourref, r.title].filter(Boolean).join(' '), query));
    s.textContent = [r.applicant, r.n_app, r.accepted].filter(Boolean).join(' · ');
    s.title = s.textContent;
  } else if (r.kind === 'memo') {
    ico.append(svg(r.locked ? 'lock' : 'memo'));
    t.append(highlighted(r.title, query));
    s.append(highlighted(r.snippet, query)); // 본문에서 찾은 말도 굵게 (제목처럼)
    s.title = r.snippet;
  } else if (r.kind === 'site') {
    ico.append(svg('web'));
    t.textContent = '사이트 열기';
    s.textContent = r.url;
  } else if (r.kind === 'web' || r.kind === 'ai') {
    ico.append(svg(r.kind));
    t.textContent = r.kind === 'web' ? '웹에서 찾기' : 'AI에게 묻기';
    s.textContent = r.sites.map(siteLabel).join(', ');
  } else {
    if (r.kind === 'app' || r.kind === 'file' || r.kind === 'folder') realIcon(ico, r.kind, r.path); // 실제 아이콘 (못 얻으면 선 그림)
    else ico.append(svg(r.kind));
    t.append(highlighted(r.name, query));
    s.textContent = r.path;
    s.title = r.path;
    if (r.kind === 'app') side.textContent = '프로그램';
  }
  const acts = el('span', 'acts');
  acts.setAttribute('role', 'toolbar');
  actionsFor(r).forEach((a, k) => {
    const b = el('button', 'act-btn');
    b.type = 'button';
    b.tabIndex = -1;
    // 고른 단추는 처음부터 칠해 둔다 — 칠 때마다 줄을 새로 그리는데, 그린 뒤에 칠하면 노란 단추가 색 바뀜으로 깜박였다
    const on = index === selected && k === activeAct;
    b.classList.toggle('on', on);
    b.setAttribute('aria-pressed', String(on));
    b.title = a.key ? `${a.label} (${a.key})` : a.label;
    b.setAttribute('aria-label', a.label);
    b.append(actionIcon(r, a));
    b.append(el('span', 'act-label', a.label));
    b.addEventListener('mousedown', (e) => e.preventDefault());
    b.addEventListener('click', (e) => {
      e.stopPropagation();
      run(index, k);
    });
    acts.append(b);
  });
  li.append(ico, txt, side, acts);
  li.addEventListener('mousemove', (e) => {
    if ((e.movementX || e.movementY) && selected !== index) select(index); // 목록이 바뀌어 생긴 mousemove 는 무시
  });
  li.addEventListener('mousedown', (e) => e.preventDefault());
  if (r.kind === 'file' || r.kind === 'folder') dragOut(li, r.path);
  li.addEventListener('click', () => !li.dataset.dragged && run(index, index === selected ? activeAct : 0));
  return li;
}

function render() {
  const query = input.value.trim();
  clearBtn.hidden = !input.value;
  rows = [];
  const nodes = [];
  // 묶음(캡슐)마다 모아 두었다가 캡슐 순서대로 그린다
  const groups = new Map();
  const add = (mod, it) => (groups.get(mod) ?? groups.set(mod, []).get(mod)).push(it);
  const section = (mod, label, count, sub) => add(mod, { section: [label, count, sub] });
  const note = (mod, text, onClick) => add(mod, { note: text, onClick });
  const put = (mod, r) => add(mod, { row: { mod, ...r } });
  if (query && res) {
    // 모든 묶음에 머리글 (머리글 없는 줄이 앞 묶음에 붙어 어느 기능인지 갈리지 않던 것)
    if (res.newMemo) {
      section('memo', '새 메모');
      put('memo', { kind: 'new' }); // Enter 로 바로 저장
    }
    if (res.schedule) {
      section('schedule', '일정');
      put('schedule', { kind: 'remind', ...res.schedule }); // 내일 3시 치과 → 메모킹 일정 (일정 탭 빠른 추가와 같게, 일정 캡슐)
    }
    if (res.opms) {
      const a = auto.query === query ? auto : null;
      section('opms', 'OPMS', a?.cases.length ?? 0); // 찾은 사건이 없어도 'OPMS 에서 찾기' 위에
      if (a?.cases.length) {
        a.cases.forEach((c) => put('opms', { kind: 'case', ...c }));
      } else if (a?.loading) note('opms', searching('OPMS 에서 찾는 중'));
      else if (a?.error) note('opms', a.error);
      put('opms', { kind: 'opms', more: a && a.total > a.cases.length ? a.total - a.cases.length : 0 });
    }
    if (res.calc) {
      section('calc', '계산');
      put('calc', { ...res.calc, text: query });
    }
    if (res.memos.length) {
      section('notes', '메모', res.memos.length);
      res.memos.forEach((m) => put('notes', { kind: 'memo', ...m }));
    }
    if (res.apps.length) {
      section('apps', '앱', res.apps.length);
      res.apps.forEach((a) => put('apps', { kind: 'app', ...a }));
    }
    // 폴더 · 파일은 한 묶음 (폴더 먼저) — "다른 n건 더 보기"(모두 찾기 창) · 목록을 만드는 중 · 없어요 안내도 이 묶음에
    const more = res.more + res.memoMore;
    const searched = isOn('apps') || isOn('files') || (sites.memo && isOn('notes'));
    const found = res.calc || res.site || res.memos.length || res.apps.length || res.folders.length || res.files.length;
    const filesNote = searched && !res.indexed ? (res.building ? searching('프로그램 · 파일 목록을 처음 만드는 중이에요. 잠시 뒤 찾아져요') : '프로그램 · 파일 목록이 비어 있어요')
      : searched && !found ? `'${query.slice(0, 30)}'와 맞는 ${sites.memo && isOn('notes') ? '메모 · ' : ''}앱 · 파일이 없어요` : null;
    // 파일 캡슐을 껐으면 '폴더 · 파일' 머리글은 없다 — 더 보기는 메모 묶음 끝에, 없어요 안내는 머리글 없이
    if (res.folders.length || res.files.length || (isOn('files') && (more > 0 || filesNote))) {
      section('files', '폴더 · 파일', res.folders.length + res.files.length);
      res.folders.forEach((f) => put('files', { kind: 'folder', ...f }));
      res.files.forEach((f) => put('files', { kind: 'file', ...f }));
      if (more > 0) put('files', { kind: 'more', count: more }); // 고르면 모두 찾기 창 (finder.js)
      if (filesNote) note('files', filesNote);
    } else {
      if (more > 0) put(res.memos.length ? 'notes' : 'rest', { kind: 'more', count: more });
      if (filesNote) note('rest', filesNote);
    }
    // 웹: 주소를 쳤으면 '사이트 열기' 가 맨 위 (이 묶음은 계산 바로 뒤로 — 아래 order), 그 아래 웹에서 찾기
    if (res.site || isOn('web')) section('web', '웹');
    if (res.site) put('web', { kind: 'site', url: res.site });
    if (isOn('web')) put('web', { kind: 'web', sites: sites.web });
    if (isOn('ai')) {
      section('ai', 'AI');
      put('ai', { kind: 'ai', sites: sites.ai });
    }
    if (![...groups.values()].some((g) => g.some((it) => it.row)) && !searched) note('rest', `'${query.slice(0, 30)}'와 맞는 결과가 없어요`);
  } else if (sites.notice) note('top', sites.notice, () => invoke('hotkey_open'));

  // 순서: 캡슐 순서 · 주소를 쳤으면 웹 묶음(사이트 열기)은 계산 바로 뒤 · '결과가 없어요' 는 웹 바로 위 · 묻는 글이면 AI 를 그 자리 다음으로
  const order = ['top', ...shownModules().map((m) => m.id)];
  if (!order.includes('web')) order.push('web'); // 웹 캡슐을 꺼도 주소를 치면 사이트 열기는 보인다
  order.splice(order.indexOf('web'), 0, 'rest');
  const moveAfter = (id, after) => {
    order.splice(order.indexOf(id), 1);
    order.splice(order.indexOf(after) + 1, 0, id); // 뺀 뒤에 자리를 찾는다 (캡슐 순서를 바꿔 웹이 계산보다 앞이어도)
  };
  if (res?.site) moveAfter('web', 'calc');
  if (res?.question && order.includes('ai')) moveAfter('ai', res?.site ? 'web' : 'calc');
  // 묶음(캡슐)은 붙어 있는 줄들 — 머리글(메모 · 앱 · 파일 …)이 있는 묶음 바로 뒤에 머리글 없는 줄(OPMS 에서 찾기 · 더 보기 · 웹 · AI)이
  //   오면 사이를 띄워 따로 묶는다 (예전: 메모 묶음 안에 구분 없이 섞여 들어갔다)
  let prev = null; // 바로 앞 줄의 { mod, titled }
  for (const mod of order) {
    const titled = (groups.get(mod) ?? []).some((it) => it.section);
    for (const it of groups.get(mod) ?? []) {
      if (it.row) {
        if (prev && prev.mod !== mod && (prev.titled || titled)) nodes.push(gap());
        prev = { mod, titled };
        nodes.push(row(it.row, rows.push(it.row) - 1, query));
        continue;
      }
      prev = null;
      const li = el('li', it.section ? `magic-section${it.section[2] ? ' sub' : ''}` : `magic-note${it.onClick ? ' action' : ''}`);
      li.setAttribute('role', 'presentation');
      if (it.section) {
        li.dataset.mod = mod;
        li.append(it.section[0]);
        if (it.section[1]) li.append(el('span', 'count', String(it.section[1])));
      } else li.append(it.note);
      if (it.onClick) {
        li.addEventListener('mousedown', (e) => e.preventDefault());
        li.addEventListener('click', it.onClick);
      }
      nodes.push(li);
    }
  }
  resultsEl.replaceChildren(pill, ...nodes);
  select(Math.min(selected, Math.max(0, rows.length - 1)), false, false);
  fit();
}

function gap() {
  const li = el('li', 'magic-gap');
  li.setAttribute('role', 'presentation');
  return li;
}

// 고른 줄 표시 하나가 줄 사이를 미끄러져 따라간다 (다시 그릴 때는 바로 그 자리에)
const pill = el('li', 'magic-pill');
pill.setAttribute('role', 'presentation');
function select(i, scroll = true, glide = true) {
  if (i !== selected) activeAct = 0;
  selected = i;
  for (const li of resultsEl.querySelectorAll('.magic-row')) li.setAttribute('aria-selected', String(Number(li.dataset.index) === i));
  const li = resultsEl.querySelector(`.magic-row[data-index="${i}"]`);
  pill.hidden = !li;
  pill.classList.toggle('instant', !glide || calm.matches);
  if (li) {
    pill.style.transform = `translateY(${li.offsetTop}px)`;
    pill.style.height = `${li.offsetHeight}px`;
  }
  markAct();
  // 입력칸의 속성은 바뀔 때만 — 칠 때마다 다시 그려도 같은 값이면 건드리지 않는다 (조합 중인 입력칸을 흔들지 않게)
  const active = rows[i] ? `magic-row-${i}` : '';
  if (input.getAttribute('aria-activedescendant') !== active) input.setAttribute('aria-activedescendant', active);
  if (scroll) resultsEl.querySelector(`[data-index="${i}"]`)?.scrollIntoView({ block: 'nearest' });
  updateHint();
}

function markAct() {
  resultsEl.querySelector(`.magic-row[data-index="${selected}"]`)?.querySelectorAll('.act-btn').forEach((b, k) => {
    b.classList.toggle('on', k === activeAct);
    b.setAttribute('aria-pressed', String(k === activeAct));
  });
}

let flashUntil = 0;
let hintKey = '';
function updateHint(parts = keyHint()) {
  if (Date.now() < flashUntil) return;
  const key = JSON.stringify(parts);
  if (key === hintKey && !hintEl.querySelector('.magic-flash')) return; // 같은 안내면 그대로 (aria-live 칸을 칠 때마다 새로 쓰지 않게)
  hintKey = key;
  hintEl.replaceChildren(...parts.map(([k, label]) => {
    const span = el('span');
    span.append(el('kbd', '', k), ` ${label}`);
    return span;
  }));
}
function keyHint() {
  const r = rows[selected];
  const parts = [];
  if (r) {
    const acts = actionsFor(r);
    parts.push(['↵', acts[activeAct]?.label ?? '']);
    if (acts.length > 1) parts.push(['← →', '단추']);
  }
  parts.push(['Esc', input.value ? '지우기' : '닫기']);
  if (rows.length > 1) parts.push(['↑↓', '고르기']);
  return parts;
}

let flashTimer = 0;
function flash(ok, text) {
  hintEl.replaceChildren(el('span', `magic-flash${ok ? '' : ' err'}`, `${ok ? '✓ ' : ''}${text}`));
  flashUntil = Date.now() + 1800;
  clearTimeout(flashTimer);
  flashTimer = setTimeout(updateHint, 1800);
}

// 창 높이를 내용에 맞춘다 (창 그림자 자리 10px 씩)
let winHeight = 0;
// 한글 조합 중(글자 하나를 다 치기 전)에는 창을 줄이지 않는다 — 조합 중에 창이 커졌다 줄었다 하면 Windows 한글 입력기가
//   커서 자리를 잃고 제 창(조합 창 · 도구 모음)을 화면 왼쪽 위에 띄워 타이핑을 가렸다. 커지기는 바로 한다:
//   한글은 음절이 바뀔 때마다 compositionend 바로 뒤에 다음 음절의 compositionstart 가 같은 차례에 와서 치는 동안 거의 늘 조합 중이다.
//   커지기까지 미루면 이어 치는 동안 창이 처음 크기에 머물러 결과 목록이 잘렸다 (1.0.2 ~ 1.0.3)
let composing = false;
let fitLater = false;
input.addEventListener('compositionstart', () => (composing = true));
input.addEventListener('compositionend', () => {
  composing = false;
  if (fitLater) fit();
});
// 조합을 끝내지 못하고 창이 숨거나 포커스를 잃으면 compositionend 가 오지 않을 수 있다 — 줄이기가 영영 멈추지 않게
input.addEventListener('blur', () => {
  composing = false;
  if (fitLater) fit();
});
// 한글 입력기 되살리기: 창을 띄우는 도중 웹뷰로 포커스가 옮겨지면 WebView2 의 입력기 연결이 깨져, 한글을 쳐도 조합이 시작되지 않고
//   조합 창이 입력칸과 떨어져 화면 왼쪽 위에 뜬다 (tauri-apps/wry#1908 — patches/wry 가 먼저 막는다). 입력기 키(keyCode 229)를 쳤는데
//   조합 · 입력이 오지 않으면 포커스를 창에 돌렸다 다시 넣는다 (main.rs ime_refocus, 3초에 한 번까지). 메모킹 shim.js 와 같은 규칙
let imeProbe = 0;
let imeAlive = false;
let imeHealed = 0;
for (const t of ['compositionstart', 'beforeinput', 'input']) {
  input.addEventListener(t, () => {
    imeAlive = true;
    clearTimeout(imeProbe);
  });
}
input.addEventListener('keydown', (e) => {
  if (e.keyCode !== 229 || e.isComposing) return;
  imeAlive = false;
  clearTimeout(imeProbe);
  imeProbe = setTimeout(() => {
    if (imeAlive || Date.now() - imeHealed < 3000) return;
    imeHealed = Date.now();
    invoke('ime_refocus').catch(() => {});
  }, 150);
});

function fit() {
  requestAnimationFrame(() => {
    const h = Math.ceil(box.getBoundingClientRect().height) + 20;
    if (h === winHeight) return;
    if (composing && h < winHeight) { // 줄이기는 이번 조합이 끝나면 (바꾸기 직전 프레임에 다시 본다)
      fitLater = true;
      return;
    }
    fitLater = false;
    winHeight = h;
    win.setSize(new LogicalSize(680, h)).catch(() => {});
  });
}

async function search() {
  pending = false;
  clearTimeout(searchTimer);
  const my = ++seq;
  const text = input.value;
  if (!text.trim()) {
    res = null;
    render();
    return;
  }
  const out = await invoke('query', { text, mods: shownModules().map((m) => m.id).filter(isOn) }).catch(() => null);
  if (my !== seq || !out) return; // 더 새 입력이 있으면 버린다
  res = out;
  render();
  if (out.opmsAuto) askOpms(text.trim());
}

// 저절로 찾기: 같은 글을 다시 묻지 않고, 늦게 온 답은 지금 글과 같을 때만 쓴다
function askOpms(q) {
  if (auto.query === q && !auto.error) return;
  clearTimeout(autoTimer);
  autoTimer = setTimeout(async () => {
    auto = { query: q, cases: [], total: 0, error: '', loading: true };
    render();
    const got = await invoke('opms_auto', { text: q }).then((r) => ({ ...r, error: '' }), (err) => ({ cases: [], total: 0, error: String(err) }));
    if (input.value.trim() !== q) return;
    auto = { query: q, ...got, loading: false };
    render();
  }, 250);
}

const hide = () => invoke('hide');
// 안내를 보인 뒤 조금 있다 숨기기 — 그사이 창을 다시 띄웠거나 글을 치면 그만둔다 (새로 연 창이 저절로 닫히지 않게)
let hideTimer = 0;
const hideSoon = () => {
  clearTimeout(hideTimer);
  hideTimer = setTimeout(hide, 2400);
};

async function run(i, act = 0) {
  const r = rows[i];
  if (!r) return;
  const acts = actionsFor(r);
  const k = acts[act] ? act : 0;
  const a = acts[k];
  const btn = () => resultsEl.querySelectorAll(`.magic-row[data-index="${i}"] .act-btn`)[k];
  try {
    if (r.kind === 'calc' || r.kind === 'date') {
      const text = a.id === 'copyExpr' ? `${r.text} = ${r.value}` : a.id === 'copyIso' ? r.plain : r.kind === 'date' ? r.value : r.plain;
      flash(true, await invoke('copy', { text }));
      markDone(btn());
      return;
    }
    let msg;
    if (r.kind === 'new' || r.kind === 'remind') {
      msg = r.kind === 'remind'
        ? await invoke('new_schedule', { text: input.value })
        : await invoke('new_memo', { text: input.value, open: a.id === 'saveOpen', remind: false });
      input.value = ''; // 저장한 글은 다음에 열 때 남기지 않는다
      grow();
    } else if (r.kind === 'opms') msg = await invoke('open_opms', { text: input.value });
    else if (r.kind === 'case') {
      const ref = r.ourref || r.n_app || r.yourref;
      if (a.id === 'copyRef') {
        flash(true, await invoke('copy', { text: ref }));
        markDone(btn());
        return;
      }
      msg = await invoke('open_opms', { text: ref });
    }
    else if (r.kind === 'memo' && a.id === 'copyMemo') {
      flash(true, await invoke('copy_memo', { id: r.id }));
      markDone(btn());
      return;
    }
    else if (r.kind === 'memo') msg = await invoke('open_memo', { id: r.id });
    else if (r.kind === 'more') msg = await invoke('open_all', { text: input.value, mods: MODULES.map((m) => m.id).filter(isOn) });
    else if (r.kind === 'site') msg = await invoke('open_web', { kind: 'site', site: '', text: r.url });
    else if (r.kind === 'web' || r.kind === 'ai') msg = await invoke('open_web', { kind: r.kind, site: a.id, text: input.value });
    else msg = await invoke('act', { action: a.id, path: r.path });
    if (a.id === 'copyPath' || a.id === 'copyFile') { // 복사는 창을 닫지 않고 ✓ (이어서 붙여 넣을 곳으로)
      flash(true, msg);
      markDone(btn());
      return;
    }
    if (msg) {
      flash(true, msg);
      hideSoon(); // 안내를 읽을 틈을 두고
    } else hide();
  } catch (err) {
    flash(false, String(err));
  }
}

// 입력칸 높이를 글 줄 수에 맞춘다 (6줄까지, 그 위로는 칸 안에서 넘김)
function grow() {
  input.style.height = 'auto';
  input.style.height = `${input.scrollHeight}px`;
}

let searchTimer = 0;
let pending = false; // 친 글을 아직 찾지 않았다 (Enter 가 지난 글의 결과를 실행하지 않게)
input.addEventListener('input', () => {
  clearTimeout(hideTimer);
  grow();
  selected = 0;
  pending = true;
  clearTimeout(searchTimer);
  searchTimer = setTimeout(search, 60);
  clearBtn.hidden = !input.value;
});

function clearText() {
  input.value = '';
  grow();
  selected = 0;
  search();
  input.focus();
}
clearBtn.addEventListener('mousedown', (e) => e.preventDefault());
clearBtn.addEventListener('click', clearText);

// ---------- 창 옮기기 ----------
// 손잡이 · ✦ 를 끌면 창이 따라온다. OS 끌기(startDragging)는 입력 칸의 포커스를 빼앗아 '다른 곳을 눌렀다' 로 보고 창이 숨었다
function dragWindow(e) {
  if (e.button !== 0) return;
  e.preventDefault(); // 입력 칸 포커스 유지
  const handle = e.currentTarget;
  handle.setPointerCapture(e.pointerId);
  const x0 = e.screenX;
  const y0 = e.screenY;
  const dpr = devicePixelRatio;
  let from = null;
  let at = null;
  let queued = false;
  const place = () => {
    queued = false;
    if (from && at) win.setPosition(new PhysicalPosition(Math.round(from.x + (at.x - x0) * dpr), Math.round(from.y + (at.y - y0) * dpr))).catch(() => {});
  };
  win.outerPosition().then((p) => {
    from = p;
    place();
  }, () => {});
  const move = (ev) => {
    at = { x: ev.screenX, y: ev.screenY };
    if (!queued) {
      queued = true;
      requestAnimationFrame(place);
    }
  };
  const end = () => {
    handle.removeEventListener('pointermove', move);
    handle.removeEventListener('pointerup', end);
    handle.removeEventListener('pointercancel', end);
    input.focus();
  };
  handle.addEventListener('pointermove', move);
  handle.addEventListener('pointerup', end);
  handle.addEventListener('pointercancel', end);
}
document.querySelectorAll('[data-drag]').forEach((h) => h.addEventListener('pointerdown', dragWindow));

input.addEventListener('keydown', (e) => {
  if (e.isComposing) return; // 한글 조합 중
  const r = rows[selected];
  const acts = r ? actionsFor(r) : [];
  if (e.key === 'Escape') {
    e.preventDefault();
    if (input.value) clearText();
    else hide();
  } else if (e.ctrlKey && e.shiftKey && /^[ce]$/i.test(e.key)) {
    const id = e.key.toLowerCase() === 'c' ? 'copyPath' : 'reveal';
    const k = acts.findIndex((a) => a.id === id);
    if (k >= 0) {
      e.preventDefault();
      run(selected, k);
    }
  } else if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
    if (!rows.length) return;
    e.preventDefault();
    select((selected + (e.key === 'ArrowDown' ? 1 : rows.length - 1)) % rows.length);
  } else if (e.key === 'ArrowRight' && acts.length > 1 && (activeAct > 0 || input.selectionStart === input.value.length)) {
    e.preventDefault();
    activeAct = Math.min(acts.length - 1, activeAct + 1);
    markAct();
    updateHint();
  } else if (e.key === 'ArrowLeft' && activeAct > 0) {
    e.preventDefault();
    activeAct--;
    markAct();
    updateHint();
  } else if (e.key === 'Enter' && !e.shiftKey) { // Shift+Enter 는 줄 바꿈
    e.preventDefault();
    const act = e.ctrlKey ? 1 : activeAct; // Ctrl+Enter: 두 번째 할 일
    (pending ? search() : Promise.resolve()).then(() => rows.length && run(selected, act));
  }
});

// 창이 떠오를 때마다: 지난 글은 남겨 두고 통째로 골라 둔다 (이어서 찾으려면 그대로, 새로 찾으려면 바로 치면 바뀐다)
function onShow() {
  // 켤 때 키를 못 잡았다는 안내는, 그 뒤 메모킹이 키를 넘겨줬으면 지워졌다 — 열 때마다 다시 받는다
  invoke('init').then((s) => {
    if (s.notice !== sites.notice || s.hotkey !== sites.hotkey) {
      Object.assign(sites, { notice: s.notice, hotkey: s.hotkey });
      render();
    }
  }).catch(() => {});
  clearTimeout(hideTimer);
  composing = false; // 지난번에 조합하다 숨었으면 (compositionend 를 못 받았을 수 있다)
  grow();
  flashUntil = 0;
  selected = 0;
  activeAct = 0;
  search();
  input.focus();
  input.select();
}

(async () => {
  sites = await invoke('init').catch(() => sites);
  if (store.get('magic.off') == null && sites.memokingOff) off = new Set(sites.memokingOff); // 저장하지 않는다: 캡슐을 누르기 전까지 메모킹을 따라간다
  renderModules();
  render();
  invoke('sync_modules', { off: offList() }).catch(() => {});
  await listen('magic:module', (e) => setModule(...e.payload)); // 알림 영역 메뉴 '설정 › 기능'
  await listen('magic:show', onShow);
  await listen('magic:index', () => input.value.trim() && search()); // 파일 목록을 다시 훑었으면 (새 파일 · 지운 파일) 쓴 글로 다시 찾는다
})();
