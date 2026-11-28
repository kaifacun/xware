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
const state = { pre: null, doc: null, details: {}, fixing: false };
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
    steps: ['Windows가 부팅 중이라면 1분 뒤 [다시 점검]을 누릅니다.', '그래도 안 되면 VMware Fusion 메뉴 <b>Virtual Machine › Install VMware Tools</b>를 실행하고 게스트를 다시 시작합니다.'] },
  signin: { title: 'Windows 로그인', ok: '사용자가 로그인되어 있습니다.', fail: 'Windows가 잠금 또는 로그인 화면에 있습니다.', warn: '로그인 상태를 확인할 수 없습니다. [개요]의 화면에서 직접 확인하세요.' },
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
//#region 다룰 가상 머신 고르기 — 라이브러리에 VM 이 여럿이면 사용자가 고른 것, 고른 적이 없으면 첫 번째
const SELECTED_KEY = 'xware.selectedVm';
const selectedVmx = () => { try { return localStorage.getItem(SELECTED_KEY); } catch (e) { return null; } };
const currentVm = () => {
  const vms = ((state.pre && state.pre.status && state.pre.status.vms) || []).filter((v) => v.present);
  return vms.find((v) => v.vmx === selectedVmx()) || vms[0] || null;
};
const vmArg = () => (currentVm() || {}).vmx || null;
function selectVm(vmx) {
  try { localStorage.setItem(SELECTED_KEY, vmx); } catch (e) { /* 저장하지 못해도 이번 실행에서는 아래 state 로 동작한다 */ }
  refresh();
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
  return el('div', { class: 'facts' }, rows);
}

function vmChips(v, d) {
  const power = (d.state || {}).power || (v.running ? 'running' : 'off');
  const connected = isConnected(v);
  return [
    el('span', { class: `chip ${power === 'running' ? 'ok' : 'warn'}` }, { running: '실행 중', suspended: '일시 중지됨', off: '꺼짐' }[power] || power),
    el('span', { class: `chip ${connected ? 'ok' : 'bad'}` }, connected ? '에이전트 연결됨' : v.agentTokenPresent ? '에이전트 연결 안 됨' : '에이전트 미설치'),
  ];
}
const isConnected = (v) => (((state.pre.status || {}).hub || {}).agents || []).some((a) => a.vm === v.vmKey);

function renderOverviewVm() {
  const v = currentVm();
  const box = $('overviewVm');
  if (!v) { box.replaceChildren(el('div', { class: 'empty' }, el('b', {}, '가상 머신이 없습니다'), '[진단] 탭에서 준비 방법을 확인하세요.')); return; }
  const d = state.details[v.vmx] || {};
  box.replaceChildren(el('div', { class: 'vm-title', style: 'margin-bottom:12px' }, v.displayName, vmChips(v, d)), vmFacts(v, d));
}
//#endregion

//#region 라이브 화면
let liveBusy = false;
async function tickLive() {
  const v = currentVm();
  // 에이전트가 없어도 VM 이 켜져 있으면 보인다(호스트 캡처) — 로그인 화면인지 바탕 화면인지 사람이 확인할 수 있어야 한다
  const on = $('liveToggle').checked && v && state.pre && (isConnected(v) || v.running) && document.querySelector('#page-overview.active') && !state.fixing;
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
      : keyboard ? ['[개요]의 화면에서 가상 머신 상태를 확인합니다.', 'Windows <b>로그인 화면</b>이 보이면 [PIN으로 로그인]을 누릅니다.', 'Windows <b>바탕 화면</b>이 보이면 [키보드로 설치]를 누릅니다. 실행 창(Win+R)에 명령 한 줄을 자동으로 입력해 게스트 에이전트를 설치합니다. 약 30초 걸리며, 그동안 가상 머신의 키보드를 사용하지 마세요.', '입력이 한글로 들어가면 실패합니다. Windows 입력기를 영문(A)으로 바꾼 뒤 다시 시도하세요.']
      : meta.steps;
    if (c.status === 'fail' && !auto && steps) body.append(el('ol', {}, steps.map((s) => el('li', { html: s }))));
    if (c.status === 'fail' && auto) body.append(el('div', { class: 'check-found', style: 'margin-top:6px' }, '[자동 해결]로 바로 해결할 수 있습니다.'));
    if (c.status !== 'skipped' && c.status !== 'ok' && c.found) body.append(el('details', {}, el('summary', {}, '세부 정보'), el('div', { class: 'mono', style: 'margin-top:6px' }, c.found, c.fix && !meta.steps ? ' ' + (c.fix.steps || []).join(' ') : '')));
    let side = el('span');
    if (keyboard) side = el('div', { class: 'row-gap' }, el('button', { class: 'btn small', onclick: (e) => vmAction('login', e.currentTarget) }, 'PIN으로 로그인'), el('button', { class: 'btn primary small', onclick: (e) => runFix(e.currentTarget, true) }, '키보드로 설치'));
    else if (c.status === 'fail' && auto) side = el('button', { class: 'btn primary small', onclick: (e) => runFix(e.currentTarget) }, '자동 해결');
    else if ((c.status === 'fail' || c.status === 'warn') && meta.go) side = el('button', { class: 'btn small', onclick: () => go(meta.go) }, meta.goLabel);
    else if ((c.status === 'fail' || c.status === 'warn') && meta.action) side = el('button', { class: 'btn small', onclick: (e) => vmAction(meta.action, e.currentTarget) }, meta.actionLabel);
    return el('div', { class: `check ${c.status}` }, el('div', { class: 'ico', html: ICON[c.status] || ICON.skipped }), body, side);
  }));
  $('doctorFix').disabled = !(d.checks || []).some((c) => c.status === 'fail' && c.fix && c.fix.by === 'doctor');
}

async function runFix(button, desktopShowing) {
  state.fixing = true;
  renderHero();
  await busy(button, async () => {
    const r = await invoke('doctor', { fix: true, desktopShowing: !!desktopShowing, vm: vmArg() });
    state.fixing = false;
    state.doc = r;
    const done = (r.fixed || []).filter((f) => f.ok).length;
    toast(errorOf(r) || (r.ready ? '모든 준비가 완료되었습니다.' : done ? `${done}개 항목을 해결했습니다. 남은 항목을 확인하세요.` : '자동으로 해결하지 못했습니다. 진단 탭을 확인하세요.'), !!errorOf(r) || !r.ready);
  });
  state.fixing = false;
  await refresh();
}
//#endregion

//#region 가상 머신
async function vmAction(action, button, vmx) {
  const v = vmx || (currentVm() || {}).vmx;
  if (!v) return;
  const r = await busy(button, () => invoke('act', { action, vm: v }));
  const err = errorOf(r);
  const okText = { start: '가상 머신을 시작했습니다.', suspend: '가상 머신을 일시 중지했습니다.', install: '게스트 에이전트를 설치했습니다.', login: r && r.signedIn ? 'Windows에 로그인했습니다.' : '로그인하지 못했습니다. 화면을 확인하세요.', release: '제어를 해제했습니다.', snapshot: r && r.created ? `스냅샷 “${r.name}”을 만들었습니다.` : '스냅샷을 만들지 못했습니다.' }[action];
  toast(err || okText, !!err || (action === 'login' && !r.signedIn));
  refresh();
}

function renderVms() {
  const vms = ((state.pre.status || {}).vms) || [];
  const box = $('vmList');
  if (!vms.length) { box.replaceChildren(el('div', { class: 'card empty' }, el('b', {}, 'VMware Fusion 라이브러리에 가상 머신이 없습니다'), '[진단] 탭에서 Windows 가상 머신을 준비하는 방법을 확인하세요.')); return; }
  box.replaceChildren(...vms.map((v) => {
    const d = state.details[v.vmx] || {};
    const power = (d.state || {}).power || (v.running ? 'running' : 'off');
    const connected = isConnected(v);
    const drv = d.sessions && !d.sessions.error ? d.sessions.driving : null;
    const act = (action, label, cls = '') => el('button', { class: `btn ${cls}`, onclick: (e) => vmAction(action, e.currentTarget, v.vmx) }, label);
    const actions = el('div', { class: 'actions' });
    const current = (currentVm() || {}).vmx === v.vmx;
    if (v.present && vms.filter((x) => x.present).length > 1) actions.append(current ? el('span', { class: 'chip ok' }, '선택됨') : el('button', { class: 'btn', onclick: () => selectVm(v.vmx) }, '이 가상 머신 선택'));
    if (!v.present) actions.append(el('span', { class: 'muted' }, '가상 머신 파일을 찾을 수 없습니다. 외장 디스크 연결을 확인하세요.'));
    else if (power !== 'running') actions.append(act('start', power === 'suspended' ? '재개' : '시작', 'primary'));
    else {
      if (!connected) actions.append(act('install', '에이전트 설치', 'primary'), act('login', 'Windows 로그인'));
      else actions.append(act('install', '에이전트 업데이트'));
      if (drv) actions.append(act('release', '제어 해제'));
      actions.append(act('snapshot', '스냅샷 만들기'), act('suspend', '일시 중지'));
    }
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
  const c = (p.status || {}).credentials || {};
  const src = { env: '환경 변수', env_file: '.env 파일', keychain: '키체인', none: null };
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
  const f = (p.status || {}).fusion || {};
  const hub = (p.status || {}).hub;
  const rows = [
    ['VMware Fusion', f.installed ? `${f.version || ''} (vmrun ${f.vmrunVersion || '?'})` : '설치되지 않음'],
    ['MCP 서버', p.mcpPath || '찾을 수 없음'],
    ['게스트 에이전트 (Windows)', (p.agents || []).length ? p.agents.join(' · ') : '찾을 수 없음'],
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
    // 점검은 다룰 VM 을 알아야 하므로 목록을 먼저 읽는다
    const pre = await invoke('preflight');
    state.pre = pre;
    state.doc = await invoke('doctor', { fix: false, desktopShowing: false, vm: vmArg() });
    renderHero(); renderStepper(); renderDoctor(); renderConnect(); renderSettings(); renderOverviewVm(); renderVms();
    // 메뉴 막대 메뉴의 첫 줄 — 창을 닫아 두어도 상태를 알 수 있게
    const bad = errorOf(state.doc) ? null : ((state.doc && state.doc.checks) || []).find((c) => c.status === 'fail');
    invoke('tray_status', { text: errorOf(state.doc) ? '점검을 실행할 수 없음' : bad ? `조치 필요 — ${(CHECKS[bad.id] || {}).title || bad.title}` : '준비됨' }).catch(() => {});
    const vms = ((pre.status || {}).vms || []).filter((v) => v.present);
    await Promise.all(vms.map(async (v) => { state.details[v.vmx] = await invoke('vm_detail', { vm: v.vmx }); }));
    renderOverviewVm(); renderVms();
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
$('creds').addEventListener('submit', async (e) => {
  e.preventDefault();
  const f = new FormData(e.target);
  const r = await busy(e.target.querySelector('button'), () => invoke('save_credentials', { user: f.get('user'), pass: f.get('pass'), pin: f.get('pin'), encryption: f.get('encryption') }));
  const err = errorOf(r);
  toast(err || (r.saved.length ? '키체인에 저장했습니다.' : '변경 사항이 없습니다.'), !!err);
  e.target.reset();
  refresh();
});
refresh();
setInterval(refresh, 20000);
//#endregion
