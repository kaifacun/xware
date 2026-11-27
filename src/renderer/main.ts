import type { AppApi, ActionResult, RegistrationInfo, VmDetail } from '../shared/app-api';
import type { Preflight, PreflightRow, RowAction, RowGroup, RowState } from '../host/preflight';
import { translator, type Locale, type MessageKey } from '../shared/i18n';

// 그리기만 한다. 재는 일·VM 을 건드리는 일은 전부 main 에 있다(`window.xware`).
// 글자는 사전에서만 온다 — 여기에 화면 글을 직접 적지 않는다.

declare global {
  interface Window {
    xware: AppApi;
  }
}
const api = window.xware;
const locale: Locale = navigator.language.toLowerCase().startsWith('ko') ? 'ko' : 'en';
const { t, maybe } = translator(locale);

//#region 작은 DOM 도우미
type Child = Node | string | null | undefined | false;
function h<K extends keyof HTMLElementTagNameMap>(tag: K, attrs: Record<string, string | boolean | ((e: Event) => void)> = {}, ...children: Child[]): HTMLElementTagNameMap[K] {
  const el = document.createElement(tag);
  for (const [k, v] of Object.entries(attrs)) {
    if (typeof v === 'function') el.addEventListener(k, v);
    else if (v === true) el.setAttribute(k, '');
    else if (v !== false) el.setAttribute(k, v);
  }
  for (const c of children) if (c) el.append(c);
  return el;
}
//#endregion

//#region 상태
type Tab = 'checks' | 'vm' | 'connect';
const TABS: Tab[] = ['checks', 'vm', 'connect'];
const fromHash = location.hash.slice(1) as Tab;
const state: {
  tab: Tab;
  preflight: Preflight | null;
  measuring: boolean;
  vm: VmDetail | null | undefined;
  registration: RegistrationInfo | null;
  /** 줄 id → 하는 중 / 끝난 모양 */
  busy: Record<string, boolean>;
  outcome: Record<string, ActionResult>;
  credForm: 'guest' | 'encryption' | null;
  copied: string | null;
} = { tab: TABS.includes(fromHash) ? fromHash : 'checks', preflight: null, measuring: false, vm: undefined, registration: null, busy: {}, outcome: {}, credForm: null, copied: null };
//#endregion

//#region 재기
async function measure(guestIp = false) {
  state.measuring = true;
  render();
  try {
    const [preflight, vm, registration] = await Promise.all([api.preflight({ guestIp }), api.vmDetail(), api.registration()]);
    state.preflight = preflight;
    state.vm = vm;
    state.registration = registration;
  } finally {
    state.measuring = false;
    render();
    document.body.dataset.ready = '1';
  }
}

async function runAction(row: PreflightRow, action: RowAction) {
  if (action.kind === 'set_credentials') {
    state.credForm = action.which;
    return render();
  }
  state.busy[row.id] = true;
  delete state.outcome[row.id];
  render();
  const result = await api.act(action);
  state.busy[row.id] = false;
  state.outcome[row.id] = result;
  // 한 일이 상태를 바꿨을 테니 **다시 재어서** 보인다 — 성공했다고 줄을 손으로 바꾸지 않는다
  await measure();
}
//#endregion

//#region 점검 탭
const GROUPS: RowGroup[] = ['host', 'credentials', 'guest_link', 'agent', 'guest_setup', 'browser'];

function valueText(row: PreflightRow): string | null {
  if (row.value === undefined) return null;
  return maybe(`value.${row.value}`) ?? row.value;
}

function credForm(which: 'guest' | 'encryption'): HTMLElement {
  const user = which === 'guest' ? h('input', { type: 'text', placeholder: t('cred.user'), autocomplete: 'off', spellcheck: 'false' }) : null;
  const pass = h('input', { type: 'password', placeholder: t('cred.pass'), autocomplete: 'off' });
  const id = which === 'guest' ? 'guest_credentials' : 'encryption_password';
  return h(
    'form',
    {
      class: 'cred',
      submit: (e: Event) => {
        e.preventDefault();
        void (async () => {
          state.busy[id] = true;
          const result = await api.saveCredentials(which === 'guest' ? { which, user: user!.value, pass: pass.value } : { which, pass: pass.value });
          state.busy[id] = false;
          state.outcome[id] = result;
          if (result.ok) state.credForm = null;
          await measure();
        })();
      },
    },
    user,
    pass,
    h('div', { class: 'note' }, t('cred.note')),
    h(
      'div',
      { class: 'buttons' },
      h('button', { class: 'btn primary', type: 'submit' }, t('cred.save')),
      h('button', { class: 'btn', type: 'button', click: () => ((state.credForm = null), render()) }, t('cred.cancel')),
    ),
  );
}

function rowEl(row: PreflightRow): HTMLElement {
  const value = valueText(row);
  const reason = row.reason ? (maybe(`reason.${row.reason}`) ?? row.reason) : null;
  const el = h(
    'div',
    { class: `row ${row.state}` },
    h('span', { class: `dot ${row.state}` }),
    h('div', {}, h('span', { class: 'label' }, maybe(`row.${row.id}`) ?? row.id), value ? h('span', { class: 'value' }, value) : null),
    h('span', { class: `state ${row.state}` }, t(`state.${row.state}` as MessageKey)),
  );
  if (reason) el.append(h('div', { class: 'detail' }, reason));

  const formOpen = (row.id === 'guest_credentials' && state.credForm === 'guest') || (row.id === 'encryption_password' && state.credForm === 'encryption');
  if (formOpen) {
    el.append(credForm(state.credForm!));
    return el;
  }

  const actions = h('div', { class: 'actions' });
  const busy = state.busy[row.id] === true;
  if (row.action) {
    const action = row.action;
    actions.append(h('button', { class: `btn${row.state === 'missing' ? ' primary' : ''}`, disabled: busy, click: () => void runAction(row, action) }, busy ? t('action.working') : t(`action.${action.kind}` as MessageKey)));
  }
  // 느려서 기본으로 묻지 않은 줄에는 묻는 단추를 그 자리에 둔다
  if (row.id === 'guest_ip' && row.reason === 'not_asked_slow') actions.append(h('button', { class: 'btn', disabled: state.measuring, click: () => void measure(true) }, t('action.ask_guest_ip')));
  const outcome = state.outcome[row.id];
  if (outcome && !busy) {
    actions.append(
      outcome.ok
        ? h('span', { class: 'note' }, t('action.done'))
        : // 실패는 부호와 **vmrun 이 한 말 그대로**를 보인다 — 뭉개면 다음 손이 엉뚱한 데로 간다
          h('span', { class: 'note err' }, t('action.failed', { error: [outcome.error, outcome.message].filter(Boolean).join(' — ') })),
    );
  }
  if (actions.childNodes.length > 0) el.append(actions);
  return el;
}

function checksTab(): HTMLElement[] {
  const p = state.preflight;
  const out: HTMLElement[] = [];
  const count = (s: RowState) => p?.rows.filter((r) => r.state === s).length ?? 0;
  out.push(
    h(
      'div',
      { class: 'bar' },
      h('span', { class: 'meta' }, state.measuring ? t('measuring') : p ? t('measured', { time: new Date(p.measuredAt).toLocaleTimeString(), ms: p.elapsedMs }) : ''),
      h('button', { class: 'btn', disabled: state.measuring, click: () => void measure() }, t('refresh')),
    ),
  );
  if (!p) return out;
  out.push(h('div', { class: 'summary' }, t('summary', { ok: count('ok'), missing: count('missing'), unknown: count('unknown'), locked: count('locked') })));
  for (const group of GROUPS) {
    const rows = p.rows.filter((r) => r.group === group);
    if (rows.length === 0) continue;
    out.push(h('h2', {}, t(`group.${group}` as MessageKey)), h('div', { class: 'card' }, ...rows.map(rowEl)));
  }
  return out;
}
//#endregion

//#region VM 탭
function vmTab(): HTMLElement[] {
  const vm = state.vm;
  if (vm === undefined) return [h('div', { class: 'summary' }, t('measuring'))];
  if (vm === null) return [h('p', {}, t('vm.none'))];
  const snapshots = vm.snapshots === null ? t('vm.snapshots_unknown', { reason: maybe(`reason.${vm.snapshotsReason ?? 'error'}`) ?? vm.snapshotsReason ?? '' }) : vm.snapshots.length === 0 ? t('vm.snapshots_none') : vm.snapshots.join(', ');
  const pair = (k: MessageKey, v: string) => [h('dt', {}, t(k)), h('dd', {}, v)];
  return [
    h('h2', {}, vm.displayName),
    h(
      'div',
      { class: 'card' },
      h(
        'dl',
        {},
        ...pair('vm.path', vm.vmx),
        ...pair('vm.guest_os', vm.guestOS ?? '?'),
        ...pair('vm.cpu_mem', `${vm.cpus ?? '?'} · ${vm.memoryMb ?? '?'} MB`),
        ...pair('vm.network', vm.network ?? '?'),
        ...pair('vm.encrypted', vm.encrypted ? t('vm.yes') : t('vm.no')),
        ...pair('vm.snapshots', snapshots),
      ),
    ),
  ];
}
//#endregion

//#region 연결 탭 — MCP 등록 명령
function connectTab(): HTMLElement[] {
  const r = state.registration;
  if (!r) return [h('div', { class: 'summary' }, t('measuring'))];
  const out: HTMLElement[] = [];
  if (!r.mcpPath) out.push(h('p', { class: 'warn' }, t('connect.no_mcp')));
  else if (!r.nodePath) out.push(h('p', { class: 'warn' }, t('connect.no_node')));
  if (r.commands) {
    const block = (key: MessageKey, text: string) =>
      h(
        'div',
        { class: 'cmd' },
        h('div', { class: 'head' }, t(key), h('button', { class: 'btn', click: () => void api.copy(text).then(() => ((state.copied = key), render())) }, state.copied === key ? t('connect.copied') : t('connect.copy'))),
        h('pre', {}, text),
      );
    out.push(h('p', {}, t('connect.intro')), h('div', { class: 'card' }, block('connect.claude', r.commands.claudeCode), block('connect.codex', r.commands.codex), block('connect.json', r.commands.json)), h('p', { class: 'summary' }, t('connect.creds_note')));
  }
  out.push(h('h2', {}, t('connect.tools', { n: r.tools.length })), h('div', { class: 'card' }, h('div', { class: 'tools' }, ...r.tools.map((name) => h('code', {}, name)))), h('p', { class: 'summary' }, t('connect.limits')));
  return out;
}
//#endregion

function render() {
  const root = document.getElementById('root')!;
  const scroll = root.querySelector('main')?.scrollTop ?? 0;
  const power = state.preflight?.rows.find((r) => r.id === 'power');
  const vmName = state.preflight?.vm?.displayName;
  root.replaceChildren(
    h(
      'header',
      {},
      h('div', { class: 'title' }, h('h1', {}, 'X Ware'), h('span', { class: 'sub' }, t('app.subtitle')), h('span', { class: 'ver' }, api.version)),
      h('div', { class: 'vmline' }, vmName ? h('span', { class: 'name' }, vmName) : null, power ? h('span', { class: `chip ${power.state}` }, (power.value && maybe(`value.${power.value}`)) || t(`state.${power.state}` as MessageKey)) : null),
      h('nav', {}, ...TABS.map((tab) => h('button', { class: state.tab === tab ? 'on' : '', click: () => ((state.tab = tab), render()) }, t(`tab.${tab}` as MessageKey)))),
    ),
    h('main', {}, ...(state.tab === 'checks' ? checksTab() : state.tab === 'vm' ? vmTab() : connectTab())),
  );
  root.querySelector('main')!.scrollTop = scroll;
}

render();
void measure();
