// stdio MCP 를 띄워 tools/call 을 차례로 보낸다: node mcp-call.mjs <server.cjs> '<name>' '<json args>' ...
import { spawn } from 'node:child_process';
const [server, ...rest] = process.argv.slice(2);
const p = server.endsWith('.cjs') ? spawn('node', [server], { stdio: ['pipe', 'pipe', 'inherit'] }) : spawn(server, [], { stdio: ['pipe', 'pipe', 'inherit'] });
let buf = ''; const waiters = new Map();
p.stdout.on('data', (d) => { buf += d; let i; while ((i = buf.indexOf('\n')) >= 0) { const line = buf.slice(0, i); buf = buf.slice(i + 1); if (!line.trim()) continue; const m = JSON.parse(line); waiters.get(m.id)?.(m); } });
let id = 0;
const rpc = (method, params) => new Promise((res) => { const n = ++id; waiters.set(n, res); p.stdin.write(JSON.stringify({ jsonrpc: '2.0', id: n, method, params }) + '\n'); });
const init = await rpc('initialize', { protocolVersion: '2025-06-18', capabilities: {}, clientInfo: { name: 'rig', version: '0' } });
console.log('serverInfo', JSON.stringify(init.result.serverInfo));
p.stdin.write(JSON.stringify({ jsonrpc: '2.0', method: 'notifications/initialized' }) + '\n');
const list = await rpc('tools/list', {});
console.log('tools', list.result.tools.map((t) => t.name).join(','));
for (let i = 0; i < rest.length; i += 2) {
  const t0 = Date.now();
  const r = await rpc('tools/call', { name: rest[i], arguments: JSON.parse(rest[i + 1] ?? '{}') });
  const c = r.result?.content ?? [];
  console.log(`\n== ${rest[i]} (${Date.now() - t0}ms) isError=${!!r.result?.isError}`);
  for (const x of c) console.log(x.type === 'text' ? x.text : `[image ${x.mimeType} ${x.data.length}b64]`);
  if (r.error) console.log('rpc error', JSON.stringify(r.error));
}
p.kill();
