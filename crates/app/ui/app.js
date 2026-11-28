//#region 공통
const invoke = window.__TAURI__.core.invoke;
const $ = (id) => document.getElementById(id);
const el = (tag, attrs = {}, ...kids) => {
  const n = document.createElement(tag);
  for (const [k, v] of Object.entries(attrs)) {
    if (k === 'class') n.className = v;
    else if (k === 'html') n.innerHTML = v;
    else if (k.startsWith('on')) n.addEventListener(k.slice(2), v);
    else if (v !== false && v != null) n.setAttribute(k, v);
  }
  for (const kid of kids.flat()) if (kid != null && kid !== false) n.append(kid.nodeType ? kid : document.createTextNode(String(kid)));
  return n;
};
const ICON = {
  ok: '<svg viewBox="0 0 24 24"><path d="M5 12l5 5 9-10"/></svg>',
  fail: '<svg viewBox="0 0 24 24"><path d="M6 6l12 12"/><path d="M18 6L6 18"/></svg>',
  warn: '<svg viewBox="0 0 24 24"><path d="M12 7v7"/><path d="M12 17v.5"/></svg>',
  skipped: '<svg viewBox="0 0 24 24"><path d="M7 12h10"/></svg>',
  busy: '<svg viewBox="0 0 24 24"><path d="M20 12a8 8 0 11-3-6"/></svg>',
};
const errorOf = (v) => (v && v.error ? `${v.message || v.error}` : null);
function toast(text, bad = false) {
  const t = el('div', { class: `toast ${bad ? 'bad' : ''}` }, text);
  $('toasts').append(t);
  setTimeout(() => t.remove(), bad ? 7000 : 3200);
}
/** 버튼을 「실행 중」으로 바꾸고, 끝나면 되돌린다 */
async function busy(button, work) {
  const html = button.innerHTML;
  button.disabled = true;
  button.innerHTML = '<span class="spin"></span>' + button.textContent;
  try { return await work(); } finally { button.disabled = false; button.innerHTML = html; }
}
const state = { pre: null, doc: null, docs: {}, details: {}, fixing: false };
//#endregion

//#region 점검 항목의 우리말 — MCP 도구 doctor 의 id 를 화면 문구로 옮긴다
const CHECKS = {
  fusion: { title: 'VMware Fusion', ok: '설치되어 있습니다.', fail: '설치되어 있지 않습니다.',
    steps: ['VMware Fusion을 설치합니다 (개인 사용 무료). vmware.com의 Fusion 페이지에서 내려받을 수 있으며, 무료 Broadcom 계정이 필요합니다.', 'VMware Fusion을 한 번 실행해 라이선스와 macOS 권한 요청을 승인합니다.', '이 화면에서 [다시 점검]을 누릅니다.'] },
  vm: { title: '가상 머신', ok: '사용할 가상 머신을 찾았습니다.', fail: '사용할 수 있는 Windows 가상 머신이 없습니다.',
    steps: ['VMware Fusion 메뉴에서 <b>File › New…</b>를 선택하고 <b>Get Windows from Microsoft</b>로 Windows 11을 설치합니다.', 'Windows 사용자 계정에 <b>비밀번호</b>를 설정합니다.', 'VMware Fusion 메뉴 <b>Virtual Machine › Install VMware Tools</b>를 실행하고 게스트를 다시 시작합니다.', '네트워크는 기본값(NAT, “Share with my Mac”)을 유지합니다.'] },
  credentials: { title: '자격 증명', ok: '키체인 또는 환경 설정에서 읽었습니다.', fail: '저장된 자격 증명이 없습니다.',
    steps: ['[설정] 탭에서 Windows PIN(또는 사용자 이름·비밀번호)과 VM 암호화 비밀번호를 저장합니다.'], go: 'settings', goLabel: '설정 열기' },
  power: { title: 'VM 전원', ok: '실행 중입니다.', fail: '가상 머신이 꺼져 있거나 일시 중지되어 있습니다.' },
  tools: { title: 'VMware Tools', ok: '게스트에서 실행 중입니다.', warn: '“실행 중”으로 보고되지 않았지만 게스트 에이전트가 연결되어 있어 사용에는 문제가 없습니다.', fail: '게스트에서 VMware Tools가 응답하지 않습니다.',
    steps: ['게스트가 부팅 중이라면 1분 뒤 [다시 점검]을 누릅니다.', '그래도 안 되면 VMware Fusion 메뉴 <b>Virtual Machine › Install VMware Tools</b>를 실행하고 게스트를 다시 시작합니다.'] },
  signin: { title: '게스트 로그인', ok: '사용자가 로그인되어 있습니다.', fail: '게스트가 잠금 또는 로그인 화면에 있습니다.', warn: '로그인 상태를 확인할 수 없습니다. [개요]의 화면에서 직접 확인하세요.' },
  agent: { title: '게스트 에이전트', ok: '연결되었습니다.', fail: '게스트 에이전트가 연결되어 있지 않습니다.' },
  capture: { title: '화면 캡처', warn: 'GPU 캡처를 사용할 수 없어 느린 방식으로 동작합니다.' },
  firewall: { title: 'macOS 방화벽', warn: '방화벽이 켜져 있습니다. 에이전트가 연결되지 않으면 xware-mcp의 수신 연결을 허용하세요.' },
  agentbuild: { title: '게스트 에이전트 버전', warn: '게스트에서 실행 중인 에이전트가 이 X Ware에 포함된 것과 다른 빌드입니다. [자동 해결]로 업데이트하세요.' },
  hostkeys: { title: '호스트 키 입력', warn: '일시 중지 후 재개한 VM에서는 UAC·잠금 화면용 키 입력이 전달되지 않습니다. 게스트를 다시 시작하면 복구됩니다.' },
  snapshot: { title: '스냅샷', warn: '스냅샷이 없어 문제가 생겼을 때 되돌릴 수 없습니다.', action: 'snapshot', actionLabel: '스냅샷 만들기' },
};
const MAIN_STEPS = ['fusion', 'vm', 'credentials', 'power', 'tools', 'signin', 'agent'];
const CRED_NAMES = { user: 'Windows 사용자 이름', pass: 'Windows 비밀번호', pin_or_pass: 'Windows PIN 또는 비밀번호', encryption: 'VM 암호화 비밀번호' };
// 빠진 항목 → 붉게 표시할 입력 칸
const CRED_FIELDS = { user: ['user'], pass: ['pass'], pin_or_pass: ['pin', 'pass'], encryption: ['encryption'] };
// 점검 결과의 missing 을 화면 문구로 — 무엇이 비었는지 정확히 말한다
const missingCreds = (c) => ((c && c.missing) || []).map((k) => CRED_NAMES[k] || k);
const failText = (c, meta) => {
  const m = c && c.id === 'credentials' ? missingCreds(c) : [];
  return m.length ? `${m.join(', ')}이(가) 저장되어 있지 않습니다.` : meta.fail;
};
const checkOf = (id) => (state.doc && state.doc.checks || []).find((c) => c.id === id);
//#region 보고 있는 가상 머신 — 여러 VM 이 동시에 준비·제어될 수 있다. 탭은 화면에 「어느 VM 을 보일지」만 고른다
const VIEW_KEY = 'xware.viewVm';
const viewVmx = () => { try { return localStorage.getItem(VIEW_KEY); } catch (e) { return state.view || null; } };
const presentVms = () => ((state.pre && state.pre.status && state.pre.status.vms) || []).filter((v) => v.present);
const currentVm = () => { const vms = presentVms(); return vms.find((v) => v.vmx === (state.view || viewVmx())) || vms[0] || null; };
const vmArg = () => (currentVm() || {}).vmx || null;
const isWindows = (v) => !v || !v.guestOS || String(v.guestOS).toLowerCase().includes('windows');
const isLinux = (v) => !!v && /ubuntu|linux|debian|fedora|centos|rhel|suse|rocky|alma/.test(String(v.guestOS || '').toLowerCase());
/** 게스트 에이전트가 있는 운영 체제인가 */
const hasAgent = (v) => isWindows(v) || isLinux(v);
const unsupported = (d) => !!(d && (d.checks || []).some((c) => c.unsupportedOs));
/** VM 한 대의 상태 점: ok(준비됨) · bad(조치 필요) · ''(꺼짐·미지원) · busy(확인 중) */
const vmDot = (v) => { const d = state.docs[v.vmx]; return !d ? 'busy' : d.ready ? 'ok' : unsupported(d) || errorOf(d) ? '' : 'bad'; };
function viewVm(vmx) {
  state.view = vmx;
  try { localStorage.setItem(VIEW_KEY, vmx); } catch (e) { /* 저장하지 못해도 state.view 로 동작한다 */ }
  state.doc = state.docs[vmx] || null;
  $('screenImg').hidden = true; $('screenEmpty').hidden = false; $('screenHint').textContent = '';
  $('viewImg').hidden = true; $('viewEmpty').hidden = false; view.meta = null; $('viewStat').textContent = '';
  renderAll();
}
function renderVmTabs() {
  const vms = presentVms();
  const cur = (currentVm() || {}).vmx;
  document.querySelectorAll('.vm-tabs').forEach((box) => {
    box.hidden = vms.length < 2;
    box.replaceChildren(...vms.map((v) => el('button', { class: v.vmx === cur ? 'active' : '', type: 'button', onclick: () => viewVm(v.vmx) }, el('span', { class: `dot ${vmDot(v)}` }), v.displayName)));
  });
}
function renderAll() {
  renderVmTabs(); renderHero(); renderStepper(); renderDoctor(); renderConnect(); renderSettings(); renderOverviewVm(); renderVms(); renderSummary();
}
/** 사이드바 아래와 메뉴 막대: 모든 VM 을 합친 상태 */
function renderSummary() {
  const vms = presentVms();
  const pill = $('sidePill');
  if (state.fixing) return;
  const docs = vms.map((v) => state.docs[v.vmx]).filter(Boolean);
  const usable = docs.filter((d) => !unsupported(d));
  const ready = usable.filter((d) => d.ready).length;
  let text; let cls;
  if (vms.length < 2) { const d = state.doc; cls = !d ? 'busy' : d.ready ? 'ok' : 'bad'; text = !d ? '확인 중' : d.ready ? '준비 완료' : '조치 필요'; }
  else if (docs.length < vms.length) { cls = 'busy'; text = '확인 중'; }
  else { cls = ready === usable.length && ready > 0 ? 'ok' : ready > 0 ? 'ok' : 'bad'; text = usable.length ? `VM ${usable.length}대 중 ${ready}대 준비됨` : '지원되는 VM 없음'; }
  pill.className = `pill ${cls}`;
  $('sidePillText').textContent = text;
  invoke('tray_status', { text }).catch(() => {});
}
//#endregion
//#endregion

//#region 개요
function renderHero() {
  const d = state.doc;
  const hero = $('hero');
  const pill = $('sidePill');
  if (state.fixing || !d) {
    hero.className = 'hero busy';
    hero.replaceChildren(el('div', { class: 'hero-icon', html: ICON.busy }), el('div', {}, el('div', { class: 'hero-title' }, state.fixing ? '자동으로 해결하는 중입니다' : '상태를 확인하는 중입니다'), el('div', { class: 'hero-sub' }, state.fixing ? 'VM 시작, 로그인, 에이전트 설치를 순서대로 진행합니다. 1~2분 걸릴 수 있습니다.' : '잠시만 기다려 주세요.')));
    pill.className = 'pill busy';
    $('sidePillText').textContent = state.fixing ? '해결 중' : '확인 중';
    return;
  }
  const err = errorOf(d);
  const fails = (d.checks || []).filter((c) => c.status === 'fail');
  const badge = $('navBadge');
  if (unsupported(d)) {
    badge.hidden = true;
    hero.className = 'hero info';
    hero.replaceChildren(el('div', { class: 'hero-icon', html: ICON.skipped }), el('div', {}, el('div', { class: 'hero-title' }, '이 게스트 운영 체제는 아직 게스트 에이전트를 지원하지 않습니다'), el('div', { class: 'hero-sub' }, '게스트 에이전트는 Windows와 Linux 게스트만 지원합니다. 이 가상 머신에서는 전원 제어, 스냅샷, 화면 보기, 호스트 키 입력을 사용할 수 있습니다.')));
    return;
  }
  badge.hidden = !fails.length;
  badge.textContent = fails.length;
  if (d.ready) {
    hero.className = 'hero ok';
    hero.replaceChildren(el('div', { class: 'hero-icon', html: ICON.ok }), el('div', {}, el('div', { class: 'hero-title' }, '모든 준비가 완료되었습니다'), el('div', { class: 'hero-sub' }, 'AI 에이전트가 지금 바로 가상 머신을 조작할 수 있습니다.')));
    pill.className = 'pill ok';
    $('sidePillText').textContent = '준비 완료';
    return;
  }
  const first = fails[0];
  const auto = first && first.fix && first.fix.by === 'doctor';
  const meta = first ? CHECKS[first.id] || {} : {};
  hero.className = 'hero bad';
  hero.replaceChildren(
    el('div', { class: 'hero-icon', html: ICON.warn }),
    el('div', {}, el('div', { class: 'hero-title' }, err ? '점검을 실행할 수 없습니다' : `조치가 필요합니다 — ${meta.title || (first && first.title) || ''}`),
      el('div', { class: 'hero-sub' }, err || failText(first, meta) || (first && first.found) || '')),
    el('div', { class: 'spacer' }),
    auto ? el('button', { class: 'btn primary', onclick: (e) => runFix(e.currentTarget) }, '자동 해결') : el('button', { class: 'btn primary', onclick: () => go('doctor') }, '해결 방법 보기'));
  pill.className = 'pill bad';
  $('sidePillText').textContent = '조치 필요';
}

function renderStepper() {
  const box = $('stepper');
  box.replaceChildren(...MAIN_STEPS.map((id, i) => {
    const c = checkOf(id);
    const status = c ? c.status : 'skipped';
    return el('div', { class: `step ${status}` }, el('i', { html: status === 'ok' ? ICON.ok : status === 'fail' ? ICON.fail : status === 'warn' ? ICON.warn : String(i + 1) }), CHECKS[id].title);
  }));
}

function vmFacts(v, d) {
  const st = d.state || {};
  const desk = d.desktop && !d.desktop.error ? d.desktop : null;
  const rows = [];
  const put = (k, val) => { if (val != null && val !== '') rows.push(el('span', { class: 'k' }, k), el('span', { class: 'v' }, String(val))); };
  put('게스트 OS', st.guestOS);
  put('네트워크', st.network ? st.network.toUpperCase() : null);
  if (desk) {
    const scr = desk.screen || {};
    const prim = scr.primary || {};
    put('해상도', `${prim.w ?? '?'} × ${prim.h ?? '?'} (배율 ${scr.scale != null ? Math.round(scr.scale * 100) + '%' : '?'})`);
    put('화면 캡처', (desk.capture || '').includes('dxgi') ? 'GPU (DXGI)' : desk.capture);
    put('에이전트', `v${desk.agentVersion ?? '?'} · ${desk.agentArch ?? ''}`);
    put('활성 창', (desk.foreground || {}).title || (desk.foreground || {}).process);
  }
  const drv = d.sessions && !d.sessions.error ? d.sessions.driving : undefined;
  if (drv !== undefined) put('제어 중인 세션', drv ? (typeof drv === 'string' ? drv : drv.session || JSON.stringify(drv)) : '없음');
  put('스냅샷', st.snapshots ? (st.snapshots.length ? `${st.snapshots.length}개` : '없음') : null);
  put('암호화', st.encrypted == null ? null : st.encrypted ? '사용' : '사용 안 함');
  // window 는 「Fusion 앱이 켠 VM」이라는 뜻이다(창을 열 수 있다). 창을 닫으면 Fusion 기본 설정으로는 VM 이 일시 중지된다
  put('VM 창', st.window == null ? null : st.window ? (state.pre && state.pre.fusionConfirmOnClose ? 'VMware Fusion 창 사용 가능' : 'VMware Fusion 창 사용 가능 (창을 닫으면 일시 중지됨)') : '없음 (백그라운드 실행)');
  return el('div', { class: 'facts' }, rows);
}

function vmChips(v, d) {
  const power = (d.state || {}).power || (v.running ? 'running' : 'off');
  const connected = isConnected(v);
  return [
    el('span', { class: `chip ${power === 'running' ? 'ok' : 'warn'}` }, { running: '실행 중', suspended: '일시 중지됨', off: '꺼짐' }[power] || power),
    hasAgent(v) ? el('span', { class: `chip ${connected ? 'ok' : 'bad'}` }, connected ? '에이전트 연결됨' : v.agentTokenPresent ? '에이전트 연결 안 됨' : '에이전트 미설치')
      : el('span', { class: 'chip' }, '에이전트 미지원 (Windows·Linux만 지원)'),
  ];
}
const isConnected = (v) => (((state.pre.status || {}).hub || {}).agents || []).some((a) => a.vm === v.vmKey);

function renderOverviewVm() {
  const v = currentVm();
  const box = $('overviewVm');
  if (!v) { box.replaceChildren(el('div', { class: 'empty' }, el('b', {}, '가상 머신이 없습니다'), '[진단] 탭에서 준비 방법을 확인하세요.')); return; }
  const d = state.details[v.vmx] || {};
  box.replaceChildren(el('div', { class: 'vm-title', style: 'margin-bottom:12px' }, v.displayName, vmChips(v, d)), vmFacts(v, d), vmActions(v));
}
//#endregion

//#region 라이브 화면
let liveBusy = false;
async function tickLive() {
  const v = currentVm();
  // 에이전트가 없어도 VM 이 켜져 있으면 보인다(호스트 캡처) — 로그인 화면인지 바탕 화면인지 사람이 확인할 수 있어야 한다
  const on = !window.xwareHidden && $('liveToggle').checked && v && state.pre && (isConnected(v) || v.running) && document.querySelector('#page-overview.active') && !state.fixing;
  $('liveTag').hidden = !on;
  if (!on || liveBusy) return;
  liveBusy = true;
  try {
    const r = await invoke('screen', { vm: v.vmx });
    if (r.data) {
      $('screenImg').src = `data:${r.mime || 'image/jpeg'};base64,${r.data}`;
      $('screenImg').hidden = false;
      $('screenEmpty').hidden = true;
      $('screenHint').textContent = !r.source ? '' : r.agentError === 'agent_not_connected' ? '게스트 에이전트가 연결되지 않아 호스트에서 캡처한 화면입니다.' : '에이전트가 볼 수 없는 화면(UAC·잠금 화면)이라 호스트에서 캡처했습니다.';
    }
  } catch (e) { /* 다음 주기에 다시 시도 */ }
  liveBusy = false;
}
setInterval(tickLive, 1500);
//#endregion

//#region 원격 제어 — 앱 안에서 VM 화면을 보고 마우스·키보드로 조작한다. VM 은 창 없이 돌아도 된다
const view = { busy: false, meta: null, frames: 0, since: 0, down: null, lastMove: 0, wheel: 0, wheelTimer: null, warned: 0 };
const viewOn = () => !!document.querySelector('#page-screen.active');
const controlOn = () => $('viewControl').checked;
const agentView = () => !!(view.meta && view.meta.agent);
function viewNote() {
  const v = currentVm();
  const m = view.meta;
  $('viewControlText').textContent = controlOn() ? '제어 중' : '보기 전용';
  $('viewer').classList.toggle('control', controlOn());
  $('viewHint').textContent = !v ? '' : !m ? '' : m.source === 'host' && m.agent
    ? `화면은 호스트에서 캡처합니다(Linux 게스트). ${controlOn() ? '마우스와 키보드는 게스트 에이전트로 전달됩니다. ⌘ 키는 Ctrl로 전달됩니다.' : '제어를 켜면 마우스와 키보드로 직접 조작할 수 있습니다.'}`
    : m.source === 'host'
    ? '게스트 에이전트가 볼 수 없는 화면(로그인·잠금·UAC)이거나 에이전트가 연결되지 않았습니다. 호스트에서 캡처한 화면이며, 이 상태에서는 키보드 입력만 보낼 수 있습니다.'
    : controlOn() ? '화면을 클릭하면 키보드 입력도 가상 머신으로 전달됩니다. ⌘ 키는 Ctrl로 전달됩니다. 제어 중에는 AI 세션의 조작이 잠시 대기합니다.' : '제어를 켜면 마우스와 키보드로 직접 조작할 수 있습니다.';
}
async function viewTick() {
  const v = currentVm();
  if (window.xwareHidden || !viewOn() || !v || !v.running || view.busy || state.fixing) return;
  view.busy = true;
  try {
    const box = $('viewer').getBoundingClientRect();
    const r = await invoke('viewer_frame', { vm: v.vmx, maxWidth: Math.round(Math.min(2560, box.width * (window.devicePixelRatio || 1))), quality: 72 });
    if (r && r.data) {
      $('viewImg').src = `data:${r.mime};base64,${r.data}`;
      $('viewImg').hidden = false; $('viewEmpty').hidden = true;
      view.meta = r;
      view.frames += 1;
      const now = performance.now();
      if (now - view.since > 1000) { $('viewStat').textContent = `${r.source === 'agent' ? '게스트 에이전트' : '호스트 캡처'} · ${(view.frames * 1000 / (now - view.since)).toFixed(view.frames < 5 ? 1 : 0)} fps`; view.frames = 0; view.since = now; }
    } else { $('viewImg').hidden = true; $('viewEmpty').hidden = false; $('viewEmpty').textContent = (r && r.message) || '화면을 가져오지 못했습니다.'; view.meta = null; $('viewStat').textContent = ''; }
    viewNote();
  } catch (e) { /* 다음 주기에 다시 시도 */ }
  view.busy = false;
}
// 에이전트 화면은 끝나는 대로 다음 장을, 호스트 캡처는 느리므로(약 0.7초) 천천히
setInterval(() => { if (!view.meta || view.meta.source === 'agent' || performance.now() - (view.hostAt || 0) > (view.meta.agent ? 250 : 1200)) { view.hostAt = performance.now(); viewTick(); } }, 70);
/** 화면 위의 점 → 게스트 화면 좌표. 그림 밖이면 null */
function guestPoint(e) {
  const m = view.meta; if (!m || !m.region) return null;
  const b = $('viewImg').getBoundingClientRect();
  const fx = (e.clientX - b.left) / b.width; const fy = (e.clientY - b.top) / b.height;
  if (fx < 0 || fy < 0 || fx > 1 || fy > 1) return null;
  return { x: Math.round(m.region.x + fx * m.region.w), y: Math.round(m.region.y + fy * m.region.h) };
}
async function viewSend(op, args) {
  const v = currentVm(); if (!v) return null;
  const r = await invoke('viewer_input', { vm: v.vmx, op, args });
  if (r && r.error && performance.now() - view.warned > 4000) {
    view.warned = performance.now();
    toast(r.error === 'desktop_busy' ? `다른 세션이 가상 머신을 제어하고 있습니다. ${r.message || ''}` : `입력을 보내지 못했습니다: ${r.message || r.error}`, true);
  }
  return r;
}
//#region 입력 줄 — 입력은 **차례대로 하나씩** 보낸다.
// 실측(2026-11-28): 글자마다 따로 보냈더니(동시에 여러 요청) 빠르게 친 글의 순서가 뒤섞이고 글자가 빠졌다.
// 잇달아 온 글자는 한 요청으로 합치고, 앞의 것이 끝난 뒤에 다음 것을 보낸다
const inputQueue = [];
let pumping = false;
function enqueue(op, args) {
  const last = inputQueue[inputQueue.length - 1];
  if ((op === 'type' || op === 'host_type') && last && last.op === op) last.args.text += args.text;
  else inputQueue.push({ op, args });
  pump();
}
async function pump() {
  if (pumping) return;
  pumping = true;
  while (inputQueue.length) {
    const it = inputQueue.shift();
    try { await viewSend(it.op, it.args); } catch (e) { /* 다음 것으로 */ }
  }
  pumping = false;
}
//#endregion
const mods = (e) => [e.ctrlKey || e.metaKey ? 'ctrl' : null, e.altKey ? 'alt' : null, e.shiftKey ? 'shift' : null].filter(Boolean);
const BUTTONS = ['left', 'middle', 'right'];
/** 숨은 입력란이 키보드를 쥐게 한다: 초점과 **커서**를 함께 준다.
 * 실측(2026-11-28): 초점만 있고 선택 영역(커서)이 입력란 밖에 있으면(끌기로 페이지가 선택됐거나 선택을 지웠을 때)
 * keydown 은 오는데 글자가 들어가지 않고, 한글 조합도 시작되지 않는다 */
function grabKeys() {
  const k = $('viewKeys');
  const sel = window.getSelection(); if (sel && document.activeElement !== k) sel.removeAllRanges();
  k.focus({ preventScroll: true });
  try { k.setSelectionRange(k.value.length, k.value.length); } catch (e) { /* 초점이 없으면 실패할 수 있다 */ }
}
// 키보드를 붙드는 법: 화면을 클릭하면 「화면이 키보드를 쥐었다」고 적어 두고, 그동안 눌린 글쇠는 숨은 입력란으로 보낸다.
// 실측(2026-11-28): 입력란의 초점에만 기대었더니, 페이지에 선택 영역이 생긴 뒤로 클릭은 가는데 글자가 가지 않았다
window.addEventListener('mousedown', (e) => { view.active = controlOn() && $('viewer').contains(e.target); }, true);
window.addEventListener('keydown', (e) => {
  if (!view.active || !controlOn() || !viewOn() || e.target === $('viewKeys')) return;
  // 다른 입력란에 치는 중이면 건드리지 않는다
  if (e.target && /^(INPUT|TEXTAREA|SELECT)$/.test(e.target.tagName)) return;
  grabKeys();
  // 기능 키·단축키는 초점을 옮긴 뒤에는 다시 오지 않으므로 여기서 바로 처리한다
  const name = keyName(e);
  if (name) { e.preventDefault(); sendKey(name, mods(e)); }
  else if (e.metaKey && !e.ctrlKey && !e.altKey && agentView() && e.code === 'KeyV') { /* 방금 초점을 준 입력란의 paste 이벤트가 처리한다 */ }
  else if (e.metaKey && !e.ctrlKey && !e.altKey && agentView() && (e.code === 'KeyC' || e.code === 'KeyX')) { e.preventDefault(); copyFromGuest(e.code === 'KeyX'); }
  else if ((e.ctrlKey || e.metaKey || e.altKey) && /^(Key[A-Z]|Digit\d)$/.test(e.code)) { e.preventDefault(); sendKey(e.code.replace(/^Key|^Digit/, '').toLowerCase(), mods(e)); }
  else if (e.key && e.key.length === 1 && !e.ctrlKey && !e.metaKey && e.keyCode !== 229) { e.preventDefault(); enqueue(agentView() ? 'type' : 'host_type', { text: e.key }); }
}, true);
$('viewKeys').addEventListener('blur', () => { if (view.active && controlOn() && viewOn()) setTimeout(() => { if (view.active && document.activeElement === document.body) grabKeys(); }, 0); });
$('viewer').addEventListener('mousedown', (e) => {
  if (!controlOn()) return;
  e.preventDefault();
  grabKeys();
  const p = agentView() ? guestPoint(e) : null;
  view.down = p ? { ...p, button: BUTTONS[e.button] || 'left', cx: e.clientX, cy: e.clientY } : null;
});
window.addEventListener('mouseup', (e) => {
  const d = view.down; view.down = null;
  if (!d || !controlOn()) return;
  grabKeys();
  const p = guestPoint(e) || d;
  const m = mods(e).filter((k) => k !== 'shift' || e.shiftKey);
  // 거의 움직이지 않았으면 클릭, 움직였으면 끌기. 끌기는 뗄 때 한 번에 보낸다(누름과 뗌을 따로 보내지 않는다 — 버튼이 눌린 채 남지 않게)
  if (Math.hypot(e.clientX - d.cx, e.clientY - d.cy) < 5) enqueue('click', { x: d.x, y: d.y, button: d.button, modifiers: m });
  else enqueue('drag', { x: d.x, y: d.y, toX: p.x, toY: p.y, button: d.button, modifiers: m, steps: 16 });
});
$('viewer').addEventListener('contextmenu', (e) => { if (controlOn()) e.preventDefault(); });
$('viewer').addEventListener('mousemove', (e) => {
  // 보낼 입력이 밀려 있으면 포인터 이동은 건너뛴다(이동은 빠져도 된다)
  if (!controlOn() || !agentView() || view.down || pumping) return;
  const now = performance.now(); if (now - view.lastMove < 60) return;
  const p = guestPoint(e); if (!p) return;
  view.lastMove = now;
  invoke('viewer_input', { vm: currentVm().vmx, op: 'move', args: p }).catch(() => {});
});
$('viewer').addEventListener('wheel', (e) => {
  if (!controlOn() || !agentView()) return;
  e.preventDefault();
  const p = guestPoint(e); if (!p) return;
  view.wheel += e.deltaY;
  if (view.wheelTimer) return;
  view.wheelTimer = setTimeout(() => {
    view.wheelTimer = null;
    const dy = Math.max(-20, Math.min(20, Math.round(view.wheel / 60)));
    view.wheel = 0;
    if (dy) enqueue('scroll', { x: p.x, y: p.y, dy });
  }, 80);
}, { passive: false });
//#region 키보드 — 보이지 않는 입력란이 받는다. 글자는 조합이 끝난 뒤(한글 포함) 보내고, 기능 키와 단축키는 바로 보낸다
const KEY_NAMES = { Enter: 'enter', Tab: 'tab', Escape: 'escape', Backspace: 'backspace', Delete: 'delete', ArrowUp: 'up', ArrowDown: 'down', ArrowLeft: 'left', ArrowRight: 'right', Home: 'home', End: 'end', PageUp: 'pageup', PageDown: 'pagedown', Insert: 'insert' };
const keyName = (e) => KEY_NAMES[e.key] || (/^F\d{1,2}$/.test(e.key) ? e.key.toLowerCase() : null);
function sendKey(key, m) {
  if (agentView()) return enqueue('key', { key, modifiers: m });
  return enqueue('host_key', { combo: [...m, key].join('+') });
}
$('viewKeys').addEventListener('keydown', (e) => {
  if (!controlOn() || e.isComposing) return;
  const name = keyName(e);
  const m = mods(e);
  if (name) { e.preventDefault(); sendKey(name, m); return; }
  // ⌘V·⌘C·⌘X: Mac 의 클립보드와 잇는다. ⌘V 는 막지 않고 paste 이벤트에서 Mac 에서 복사한 글을 받아 게스트에 붙여 넣는다
  if (e.metaKey && !e.ctrlKey && !e.altKey && agentView()) {
    if (e.code === 'KeyV') return;
    if (e.code === 'KeyC' || e.code === 'KeyX') { e.preventDefault(); copyFromGuest(e.code === 'KeyX'); return; }
  }
  // 단축키(Ctrl·⌘·Alt 와 글자): 글자가 아니라 키로 보낸다. e.code 를 쓴다 — macOS 의 Option+글자는 다른 문자가 된다
  if ((e.ctrlKey || e.metaKey || e.altKey) && /^(Key[A-Z]|Digit\d)$/.test(e.code)) { e.preventDefault(); sendKey(e.code.replace(/^Key|^Digit/, '').toLowerCase(), m); return; }
  // 일반 글자는 눌린 키에서 바로 보낸다. 실측(2026-11-28): 입력란에 글자가 들어가기를 기다렸더니 keydown 은 오는데 input 이 오지 않는 때가 있었다.
  //   조합 중인 글쇠(한글 등, keyCode 229)는 입력란에 맡기고 조합이 끝나면 보낸다
  if (e.key && e.key.length === 1 && !e.ctrlKey && !e.metaKey && e.keyCode !== 229) { e.preventDefault(); enqueue(agentView() ? 'type' : 'host_type', { text: e.key }); }
});
//#region Mac ↔ 게스트 복사·붙여넣기
$('viewKeys').addEventListener('paste', (e) => {
  if (!controlOn()) return;
  e.preventDefault();
  const text = (e.clipboardData && e.clipboardData.getData('text/plain')) || '';
  if (!agentView()) { if (text) enqueue('host_type', { text }); return; }
  if (text) enqueue('paste', { text }); else enqueue('key', { key: 'v', modifiers: ['ctrl'] });
});
async function copyFromGuest(cut) {
  const v = currentVm(); if (!v) return;
  // 잘라내기는 Ctrl+X 를 보낸 뒤 읽는다. 복사는 copy 가 Ctrl+C 를 보내고 읽어 온다
  let r;
  if (cut) { await viewSend('key', { key: 'x', modifiers: ['ctrl'] }); await new Promise((ok) => setTimeout(ok, 250)); r = await invoke('viewer_input', { vm: v.vmx, op: 'copy_read', args: {} }); }
  else r = await viewSend('copy', {});
  if (r && typeof r.text === 'string') {
    try { await navigator.clipboard.writeText(r.text); toast(`가상 머신에서 복사한 내용을 Mac 클립보드로 가져왔습니다 (${r.text.length}자).`); }
    catch (err) { toast('Mac 클립보드에 쓸 수 없습니다.', true); }
  }
}
//#endregion
function flushText() {
  const t = $('viewKeys').value; if (!t) return;
  $('viewKeys').value = '';
  if (controlOn()) enqueue(agentView() ? 'type' : 'host_type', { text: t });
}
$('viewKeys').addEventListener('input', (e) => { if (!e.isComposing) flushText(); });
$('viewKeys').addEventListener('compositionend', () => setTimeout(flushText, 0));
//#endregion
$('viewControl').addEventListener('change', () => {
  viewNote();
  if (controlOn()) grabKeys();
  else if (currentVm()) invoke('viewer_input', { vm: currentVm().vmx, op: 'release', args: {} }).catch(() => {});
});
$('viewWin').addEventListener('click', () => { if (agentView()) viewSend('key', { key: 'win', modifiers: [] }); else toast('이 화면에서는 Win 키를 보낼 수 없습니다.', true); });
// Ctrl+Alt+Delete 는 Windows 가 게스트 안의 프로그램에게 허락하지 않는다 — 호스트 키보드로 보낸다
$('viewCad').addEventListener('click', () => viewSend('host_key', { combo: 'ctrl+alt+delete' }));
$('viewFusion').addEventListener('click', (e) => { const v = currentVm(); if (v) vmAction('window_front', e.currentTarget, v.vmx); });
//#endregion

//#region 진단
function renderDoctor() {
  const box = $('doctorList');
  const d = state.doc;
  if (!d) return;
  const err = errorOf(d);
  if (err) { box.replaceChildren(el('div', { class: 'check fail' }, el('div', { class: 'ico', html: ICON.fail }), el('div', {}, el('div', { class: 'check-title' }, '점검을 실행할 수 없습니다'), el('div', { class: 'check-found' }, err)))); return; }
  box.replaceChildren(...(d.checks || []).map((c) => {
    const meta = CHECKS[c.id] || { title: c.title };
    const text = c.status === 'skipped' ? '앞 단계를 먼저 해결해야 합니다.' : (c.status === 'fail' && failText(c, meta)) || (c.id === 'agentbuild' && c.fix && c.fix.by !== 'doctor' && '게스트의 에이전트가 빌드 정보를 보고하지 않는 이전 버전이라 비교할 수 없습니다. 사용에는 문제가 없습니다.') || meta[c.status] || c.found;
    const body = el('div', {}, el('div', { class: 'check-title' }, meta.title || c.title), el('div', { class: 'check-found' }, text));
    const auto = c.fix && c.fix.by === 'doctor';
    const need = c.id === 'credentials' ? missingCreds(c) : [];
    // 키보드 방식: 저장된 Windows 계정을 VMware가 쓸 수 없어(예: PIN으로 로그인하는 Microsoft 계정) 화면 상태를 사람이 확인해 준다
    const keyboard = c.id === 'agent' && c.status === 'fail' && c.keyboard;
    const steps = need.length ? [`[설정] 탭에서 <b>${need.join('</b>, <b>')}</b>을(를) 입력하고 [키체인에 저장]을 누릅니다.`]
      : keyboard && c.linux ? ['[원격 제어] 또는 [개요]의 화면에서 가상 머신 상태를 확인합니다.', '<b>로그인 화면</b>이 보이면 [비밀번호로 로그인]을 누릅니다. [설정]에 저장한 이 가상 머신의 비밀번호를 입력합니다.', '<b>바탕 화면</b>이 보이면 [키보드로 설치]를 누릅니다. 터미널(Ctrl+Alt+T)을 열고 명령 한 줄을 자동으로 입력해 게스트 에이전트를 설치합니다. 약 30초 걸리며, 그동안 가상 머신의 키보드를 사용하지 마세요.', '게스트의 키보드 입력이 영문(US)이어야 합니다.']
      : keyboard ? ['[개요]의 화면에서 가상 머신 상태를 확인합니다.', 'Windows <b>로그인 화면</b>이 보이면 [PIN으로 로그인]을 누릅니다.', 'Windows <b>바탕 화면</b>이 보이면 [키보드로 설치]를 누릅니다. 실행 창(Win+R)에 명령 한 줄을 자동으로 입력해 게스트 에이전트를 설치합니다. 약 30초 걸리며, 그동안 가상 머신의 키보드를 사용하지 마세요.', '입력이 한글로 들어가면 실패합니다. Windows 입력기를 영문(A)으로 바꾼 뒤 다시 시도하세요.']
      : meta.steps;
    if (c.status === 'fail' && !auto && steps) body.append(el('ol', {}, steps.map((s) => el('li', { html: s }))));
    if (c.status === 'fail' && auto) body.append(el('div', { class: 'check-found', style: 'margin-top:6px' }, '[자동 해결]로 바로 해결할 수 있습니다.'));
    if (c.status !== 'skipped' && c.status !== 'ok' && c.found) body.append(el('details', {}, el('summary', {}, '세부 정보'), el('div', { class: 'mono', style: 'margin-top:6px' }, c.found, c.fix && !meta.steps ? ' ' + (c.fix.steps || []).join(' ') : '')));
    let side = el('span');
    if (keyboard) side = el('div', { class: 'row-gap' }, el('button', { class: 'btn small', onclick: (e) => vmAction('login', e.currentTarget) }, c.linux ? '비밀번호로 로그인' : 'PIN으로 로그인'), el('button', { class: 'btn primary small', onclick: (e) => runFix(e.currentTarget, true) }, '키보드로 설치'));
    else if ((c.status === 'fail' || c.status === 'warn') && auto) side = el('button', { class: 'btn primary small', onclick: (e) => runFix(e.currentTarget) }, c.id === 'agentbuild' ? '에이전트 업데이트' : '자동 해결');
    else if ((c.status === 'fail' || c.status === 'warn') && meta.go) side = el('button', { class: 'btn small', onclick: () => go(meta.go) }, meta.goLabel);
    else if ((c.status === 'fail' || c.status === 'warn') && meta.action) side = el('button', { class: 'btn small', onclick: (e) => vmAction(meta.action, e.currentTarget) }, meta.actionLabel);
    return el('div', { class: `check ${c.status}` }, el('div', { class: 'ico', html: ICON[c.status] || ICON.skipped }), body, side);
  }));
  // 실패뿐 아니라 경고도(에이전트 업데이트) 자동으로 해결할 수 있으면 켠다
  $('doctorFix').disabled = !(d.checks || []).some((c) => (c.status === 'fail' || c.status === 'warn') && c.fix && c.fix.by === 'doctor');
}

async function runFix(button, desktopShowing) {
  state.fixing = true;
  renderHero();
  await busy(button, async () => {
    const r = await invoke('doctor', { fix: true, desktopShowing: !!desktopShowing, vm: vmArg() });
    state.fixing = false;
    state.doc = r;
    if (vmArg()) state.docs[vmArg()] = r;
    const done = (r.fixed || []).filter((f) => f.ok).length;
    toast(errorOf(r) || (r.ready ? '모든 준비가 완료되었습니다.' : done ? `${done}개 항목을 해결했습니다. 남은 항목을 확인하세요.` : '자동으로 해결하지 못했습니다. 진단 탭을 확인하세요.'), !!errorOf(r) || !r.ready);
  });
  state.fixing = false;
  await refresh();
}
//#endregion

//#region 가상 머신
/** 되돌릴 수 없는 동작의 버튼: 처음 누르면 무엇이 일어나는지 보이고, 4초 안에 한 번 더 눌러야 실행한다 */
function confirmBtn(label, warning, run) {
  let armed = null;
  const b = el('button', { class: 'btn', onclick: () => {
    if (armed) { clearTimeout(armed); armed = null; b.classList.remove('danger'); b.textContent = label; run(b); return; }
    b.classList.add('danger'); b.textContent = warning;
    armed = setTimeout(() => { armed = null; b.classList.remove('danger'); b.textContent = label; }, 4000);
  } }, label);
  return b;
}
async function vmAction(action, button, vmx) {
  const v = vmx || (currentVm() || {}).vmx;
  if (!v) return;
  const r = await busy(button, () => invoke('act', { action, vm: v }));
  const err = errorOf(r);
  const okText = { start: '가상 머신을 시작했습니다.', suspend: '가상 머신을 일시 중지했습니다.', install: '게스트 에이전트를 설치했습니다.', install_confirmed: '게스트 에이전트를 설치했습니다.', login: r && r.signedIn ? '로그인했습니다.' : r && r.typed ? '비밀번호를 입력했습니다. 화면에서 결과를 확인하세요.' : '로그인하지 못했습니다. 화면을 확인하세요.', release: '제어를 해제했습니다.', start_headless: '가상 머신을 창 없이 시작했습니다.', stop: '가상 머신을 종료했습니다.', window_front: 'VMware Fusion에 창 표시를 요청했습니다. 창이 나오지 않으면 Fusion의 Window › Virtual Machine Library에서 가상 머신을 더블클릭하세요.', show_window: r && r.restarted ? '창과 함께 다시 시작했습니다. 부팅 후 로그인 화면에서 멈춥니다.' : 'VMware Fusion에 창 표시를 요청했습니다. 창이 나오지 않으면 Fusion의 Window › Virtual Machine Library에서 가상 머신을 더블클릭하세요.', snapshot: r && r.created ? `스냅샷 “${r.name}”을 만들었습니다.` : '스냅샷을 만들지 못했습니다.' }[action];
  toast(err || okText, !!err || (action === 'login' && !r.signedIn && !r.typed));
  refresh();
}

function vmActions(v) {
  const d = state.details[v.vmx] || {};
  const power = (d.state || {}).power || (v.running ? 'running' : 'off');
  const connected = isConnected(v);
  const drv = d.sessions && !d.sessions.error ? d.sessions.driving : null;
  const act = (action, label, cls = '') => el('button', { class: `btn ${cls}`, onclick: (e) => vmAction(action, e.currentTarget, v.vmx) }, label);
  const actions = el('div', { class: 'actions' });
  if (!v.present) actions.append(el('span', { class: 'muted' }, '가상 머신 파일을 찾을 수 없습니다. 외장 디스크 연결을 확인하세요.'));
  else if (power !== 'running') {
    actions.append(act('start', power === 'suspended' ? '재개' : '시작', 'primary'));
    if (power !== 'suspended') actions.append(act('start_headless', '창 없이 시작'));
  }
  else {
    // 창: 창이 있으면 앞으로 가져오고, 창 없이 돌고 있으면 껐다 켜야 한다(도는 VM 에는 창을 붙일 수 없다) — 두 번 눌러 확인
    const win = (d.state || {}).window;
    if (win === true) actions.append(act('show_window', 'VM 창 열기'));
    else if (win === false) actions.append(confirmBtn('창 표시 (다시 시작)', '게스트를 종료하고 창과 함께 다시 시작합니다 — 한 번 더 클릭', (b) => vmAction('show_window', b, v.vmx)));
    // 게스트 에이전트는 지금 Windows 용뿐이다 — 다른 게스트에는 설치·로그인 버튼을 보이지 않는다
    if (!hasAgent(v)) { /* 호스트 쪽 기능만 */ }
    // 리눅스 게스트는 화면을 볼 수 없어 사람이 확인해 주어야 한다: 로그인 화면이면 로그인, 바탕 화면이면 설치(두 번 눌러 확인)
    else if (isLinux(v) && !connected) actions.append(confirmBtn('에이전트 설치', '바탕 화면이 보일 때만 — 한 번 더 클릭', (b) => vmAction('install_confirmed', b, v.vmx)), confirmBtn('로그인', '로그인 화면이 보일 때만 — 한 번 더 클릭', (b) => vmAction('login', b, v.vmx)));
    else if (!connected) actions.append(act('install', '에이전트 설치', 'primary'), act('login', 'Windows 로그인'));
    else actions.append(act('install', '에이전트 업데이트'));
    if (drv) actions.append(act('release', '제어 해제'));
    // Linux 게스트는 일시 중지 뒤 재개에서 깨어나지 못했다(실측) — 버튼을 내지 않는다
    actions.append(act('snapshot', '스냅샷 만들기'));
    if (!isLinux(v)) actions.append(act('suspend', '일시 중지'));
    actions.append(confirmBtn('종료', '게스트를 종료합니다 — 한 번 더 클릭', (b) => vmAction('stop', b, v.vmx)));
  }
  return actions;
}

function renderVms() {
  const vms = ((state.pre.status || {}).vms) || [];
  const box = $('vmList');
  if (!vms.length) { box.replaceChildren(el('div', { class: 'card empty' }, el('b', {}, 'VMware Fusion 라이브러리에 가상 머신이 없습니다'), '[진단] 탭에서 Windows 가상 머신을 준비하는 방법을 확인하세요.')); return; }
  box.replaceChildren(...vms.map((v) => {
    const d = state.details[v.vmx] || {};
    const actions = vmActions(v);
    return el('div', { class: 'card' }, el('div', { class: 'vm-title', style: 'margin-bottom:4px' }, v.displayName, vmChips(v, d)), el('div', { class: 'muted mono', style: 'margin-bottom:14px' }, v.vmx), vmFacts(v, d), actions);
  }));
}
//#endregion

//#region MCP 연결 · 설정
function renderConnect() {
  const p = state.pre;
  const path = p.mcpPath || '<xware-mcp 경로>';
  $('cmdClaude').textContent = `claude mcp add --scope user xware -- "${path}"`;
  $('cmdJson').textContent = JSON.stringify({ mcpServers: { xware: { command: path } } }, null, 2);
  //#region MCP 서버 업데이트 안내 — 앱이 업데이트되어도 AI 클라이언트가 띄워 둔 MCP 서버는 이전 버전으로 계속 돈다
  const stale = p.staleMcpServers || 0;
  const other = (p.registeredIn || {}).claude === 'other';
  const notes = [];
  if (stale) notes.push(el('div', {}, el('b', {}, `실행 중인 MCP 서버 ${stale}개가 이전 버전입니다`),
    'X Ware가 업데이트되었지만, 열려 있는 AI 클라이언트 세션이 이전 MCP 서버를 계속 쓰고 있습니다. [다시 등록]으로는 바뀌지 않습니다. 해당 세션에서 다시 연결해야 합니다: Claude Code에서는 /mcp 를 입력해 xware를 다시 연결하거나 세션을 다시 시작하세요.',
    el('div', { style: 'margin-top:8px' }, el('button', { class: 'btn small', onclick: async (e) => {
      const r = await busy(e.currentTarget, () => invoke('stop_stale_mcp'));
      toast(errorOf(r) || `이전 MCP 서버 ${r.stopped}개를 종료했습니다. AI 클라이언트에서 /mcp 로 다시 연결하면 새 버전으로 시작됩니다.`, !!errorOf(r));
      refresh();
    } }, '이전 MCP 서버 종료'))));
  if (other) notes.push(el('div', {}, el('b', {}, 'Claude Code에 다른 경로의 MCP 서버가 등록되어 있습니다'), '아래 [이 앱으로 다시 등록]을 눌러 이 앱의 MCP 서버로 바꾸세요.'));
  $('mcpNotice').hidden = !notes.length;
  $('mcpNotice').replaceChildren(...notes);
  $('mcpBadge').hidden = !notes.length;
  if (stale && state.staleToast !== stale) { state.staleToast = stale; toast(`MCP 서버 ${stale}개가 이전 버전으로 실행 중입니다. [MCP 연결]에서 안내를 확인하세요.`, true); }
  if (!stale) state.staleToast = 0;
  //#endregion
  // 「등록됨」은 Claude Code 에 **이 앱의 서버 경로**가 등록되어 있을 때만이다
  const r = p.registeredIn || {};
  const reg = r.claude === 'this';
  $('regChip').className = `chip ${reg ? 'ok' : 'warn'}`;
  $('regChip').textContent = reg ? '등록됨' : r.claude === 'other' ? '다른 경로로 등록됨' : '등록 안 됨';
  $('regChip').title = r.claude === 'other' ? `현재 등록된 경로: ${r.claudePath}` : '';
  $('regBtn').textContent = reg ? '다시 등록' : r.claude === 'other' ? '이 앱으로 다시 등록' : 'Claude Code에 등록';
  $('regBtn').className = `btn ${reg ? '' : 'primary'}`;
}

function renderSettings() {
  const p = state.pre;
  const cv = currentVm();
  // 자격 증명은 VM 마다 따로다 — 보고 있는 VM 의 것을 보인다
  const c = (cv && cv.credentials) || (p.status || {}).credentials || {};
  const src = { env: '환경 변수', env_file: '.env 파일', keychain: '키체인', keychain_shared: '키체인 (공통 값)', none: null };
  const win = isWindows(cv);
  $('credScope').textContent = cv ? `${cv.displayName}의 자격 증명입니다. 가상 머신마다 따로 저장합니다.` : '자격 증명은 가상 머신마다 따로 저장합니다.';
  $('credUserLabel').textContent = win ? 'Windows 사용자 이름' : '게스트 사용자 이름 (Linux에서는 사용하지 않음)';
  $('credPassLabel').textContent = win ? 'Windows 비밀번호' : '게스트 비밀번호 (로그인 화면에서 입력)';
  $('credPinRow').hidden = !win;
  $('credNote').textContent = `빈 칸은 변경하지 않습니다. 저장된 값은 다시 표시되지 않습니다.${win ? ' PIN으로 로그인하는 계정은 PIN만 저장해도 됩니다.' : ''}${c.guest === 'keychain_shared' || c.pin === 'keychain_shared' || c.encryption === 'keychain_shared' ? ' 지금은 이전에 저장한 공통 값을 쓰고 있습니다. 여기서 저장하면 이 가상 머신 전용 값이 됩니다.' : ''}`;
  // 진단과 같은 기준으로 말한다 — 계정만 보고 「저장됨」이라 하면 암호화 비밀번호가 빠진 것을 가린다
  const dc = checkOf('credentials');
  const need = dc && dc.status === 'fail' ? missingCreds(dc) : [];
  const from = c.guest && c.guest !== 'none' ? c.guest : c.pin && c.pin !== 'none' ? c.pin : null;
  const ok = !need.length && !!from;
  $('credChip').className = `chip ${ok ? 'ok' : 'bad'}`;
  $('credChip').textContent = ok ? `저장됨 · ${src[from] || ''}${dc && dc.guestAccess === 'keyboard' ? ' · 키보드 방식' : ''}` : need.length ? `필요: ${need.join(', ')}` : '저장되지 않음';
  $('credChip').title = dc && dc.guestAccess === 'keyboard' ? 'VMware가 사용할 수 있는 Windows 사용자 이름·비밀번호가 없어, 로그인과 에이전트 설치를 키보드 입력으로 수행합니다.' : '';
  const needFields = dc && dc.status === 'fail' ? (dc.missing || []).flatMap((k) => CRED_FIELDS[k] || []) : [];
  for (const k of ['user', 'pass', 'pin', 'encryption']) $('creds').elements[k].classList.toggle('need', needFields.includes(k));
  // VMware Fusion 창을 닫을 때 일어나는 일 — Fusion 의 설정에 달려 있다
  $('closeNote').replaceChildren(p.fusionConfirmOnClose
    ? el('div', {}, el('b', {}, 'VMware Fusion 창을 닫아도 가상 머신을 계속 실행할 수 있습니다'), 'VMware Fusion의 “Confirm before closing”이 켜져 있습니다. 창을 닫을 때 나오는 확인 창에서 “Run in Background”를 고르면 가상 머신은 계속 실행됩니다. 창을 다시 열려면 VMware Fusion의 Window › Virtual Machine Library에서 가상 머신을 더블클릭하세요.')
    : el('div', {}, el('b', {}, '지금은 VMware Fusion 창을 닫으면 가상 머신이 일시 중지됩니다'), '창을 닫아도 계속 실행하려면 VMware Fusion의 Settings › General에서 “Confirm before closing”을 켜세요. 그러면 창을 닫을 때 “Run in Background”를 고를 수 있습니다. 창 없이 쓰려면 위에서 “창 없이”를 고르고 [원격 제어]로 조작하는 방법도 있습니다.'));
  const f = (p.status || {}).fusion || {};
  const hub = (p.status || {}).hub;
  const rows = [
    ['VMware Fusion', f.installed ? `${f.version || ''} (vmrun ${f.vmrunVersion || '?'})` : '설치되지 않음'],
    ['MCP 서버', p.mcpPath || '찾을 수 없음'],
    ['게스트 에이전트', (p.agents || []).length ? p.agents.join(' · ') : '찾을 수 없음'],
    ['허브', hub ? `실행 중 · 포트 ${hub.port} · 연결된 에이전트 ${(hub.agents || []).length}개` : '실행 전 (첫 호출 시 자동 시작)'],
    ['macOS 방화벽', p.firewall === 'on' ? '켜짐' : p.firewall === 'off' ? '꺼짐' : '확인할 수 없음'],
  ];
  $('components').replaceChildren(...rows.flatMap(([k, v]) => [el('span', { class: 'k' }, k), el('span', { class: 'v' }, v)]));
  $('ver').textContent = `버전 ${p.version || ''}`;
  $('updateCheck').hidden = !state.updateConfigured;
}
//#endregion

//#region 업데이트 — 확인은 스스로 하되, 내려받기와 설치는 사용자가 누를 때만
async function checkUpdate(manual) {
  const u = await invoke('update_check');
  state.updateConfigured = !!u.configured;
  $('updateCheck').hidden = !u.configured;
  const box = $('updateBox');
  if (u.error) { box.hidden = true; if (manual) toast(`업데이트를 확인하지 못했습니다: ${u.error.message}`, true); return; }
  if (!u.available) { box.hidden = true; if (manual) toast(u.configured ? `최신 버전입니다 (${u.current}).` : '이 빌드에는 업데이트 주소가 설정되어 있지 않습니다.'); return; }
  box.hidden = false;
  $('updateText').textContent = u.blocked ? `새 버전 ${u.latest} — ${u.blocked.message}` : `새 버전 ${u.latest} 사용 가능${u.notes ? ' · ' + u.notes : ''}`;
  $('updateBtn').hidden = !!u.blocked;
  if (manual) toast(`새 버전 ${u.latest}이 있습니다.`);
}
$('updateCheck').addEventListener('click', () => checkUpdate(true));
$('updateBtn').addEventListener('click', async (e) => {
  toast('업데이트를 내려받아 검증합니다. 완료되면 앱이 다시 시작됩니다.');
  const r = await busy(e.currentTarget, () => invoke('update_install'));
  if (errorOf(r)) toast(`업데이트하지 못했습니다: ${errorOf(r)}`, true);
});
setTimeout(() => checkUpdate(false), 20000);
setInterval(() => checkUpdate(false), 6 * 3600 * 1000);
//#endregion

//#region 새로고침과 이동
function go(page) {
  document.querySelectorAll('.page').forEach((p) => p.classList.toggle('active', p.id === `page-${page}`));
  document.querySelectorAll('#nav button').forEach((b) => b.classList.toggle('active', b.dataset.page === page));
  document.querySelector('main').scrollTop = 0;
}
let refreshing = false;
async function refresh() {
  if (refreshing || state.fixing) return;
  refreshing = true;
  try {
    // 점검은 VM 마다 따로 한다 — 목록을 먼저 읽고, 있는 VM 전부를 동시에 점검한다
    const pre = await invoke('preflight');
    state.pre = pre;
    const all = presentVms();
    if (!all.length) state.doc = await invoke('doctor', { fix: false, desktopShowing: false, vm: null });
    else {
      await Promise.all(all.map(async (v) => { state.docs[v.vmx] = await invoke('doctor', { fix: false, desktopShowing: false, vm: v.vmx }); }));
      state.doc = state.docs[vmArg()] || null;
    }
    renderAll();
    const vms = ((pre.status || {}).vms || []).filter((v) => v.present);
    await Promise.all(vms.map(async (v) => { state.details[v.vmx] = await invoke('vm_detail', { vm: v.vmx }); }));
    renderOverviewVm(); renderVms(); renderVmTabs();
  } catch (e) {
    toast(`상태를 확인하지 못했습니다: ${e}`, true);
  }
  refreshing = false;
}

document.querySelectorAll('#nav button').forEach((b) => b.addEventListener('click', () => go(b.dataset.page)));
$('refreshBtn').addEventListener('click', (e) => busy(e.currentTarget, refresh));
$('doctorRun').addEventListener('click', (e) => busy(e.currentTarget, refresh));
$('doctorFix').addEventListener('click', (e) => runFix(e.currentTarget));
$('regBtn').addEventListener('click', async (e) => {
  const r = await busy(e.currentTarget, () => invoke('register_claude'));
  toast(errorOf(r) || 'Claude Code에 등록했습니다. Claude Code를 다시 시작하면 적용됩니다.', !!errorOf(r));
  refresh();
});
document.querySelectorAll('[data-copy]').forEach((b) => b.addEventListener('click', () => {
  navigator.clipboard.writeText($(b.dataset.copy).textContent);
  toast('클립보드에 복사했습니다.');
}));
//#region 설정: 가상 머신 시작 방식
invoke('get_settings').then((r) => { document.querySelectorAll('input[name=startMode]').forEach((i) => { i.checked = (i.value === 'window') === !!r.startWithWindow; }); });
document.querySelectorAll('input[name=startMode]').forEach((i) => i.addEventListener('change', async () => {
  const r = await invoke('set_start_with_window', { on: i.value === 'window' });
  toast(errorOf(r) || (r.startWithWindow ? '가상 머신을 VMware Fusion 창과 함께 시작합니다.' : '가상 머신을 창 없이 시작합니다.'), !!errorOf(r));
}));
//#endregion
$('creds').addEventListener('submit', async (e) => {
  e.preventDefault();
  const f = new FormData(e.target);
  const r = await busy(e.target.querySelector('button'), () => invoke('save_credentials', { vm: vmArg(), user: f.get('user'), pass: f.get('pass'), pin: f.get('pin'), encryption: f.get('encryption') }));
  const err = errorOf(r);
  toast(err || (r.saved.length ? '키체인에 저장했습니다.' : '변경 사항이 없습니다.'), !!err);
  e.target.reset();
  refresh();
});
refresh();
setInterval(refresh, 20000);
//#endregion
