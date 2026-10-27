// Trusted real-engine probe. All arguments come from this test harness.
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import http from 'node:http';
import net from 'node:net';
import os from 'node:os';
import { Resolver } from 'node:dns/promises';

const plan = JSON.parse(process.argv[2]);
const forward = spawn(process.execPath, ['.ctxy/forward.mjs'], { stdio: ['ignore', 'ignore', 'pipe'] });
try {
  const [line] = await once(forward.stderr, 'data');
  if (!line.toString().startsWith('CTXY-FORWARD-READY ')) throw new Error('forwarder not ready');
  const statuses = [];
  for (const [path, model] of plan.requests || []) {
    const body = JSON.stringify({ model, messages: [{ role: 'user', content: 'hi' }] });
    statuses.push(await new Promise((resolve, reject) => {
      const req = http.request({ host: '127.0.0.1', port: 11434, method: 'POST', path,
        headers: { 'Content-Length': Buffer.byteLength(body), 'Content-Type': 'application/json' }, timeout: 5000 },
      (res) => { res.resume(); res.on('end', () => resolve(res.statusCode)); });
      req.on('error', reject);
      req.on('timeout', () => req.destroy(new Error('request timed out')));
      req.end(body);
    }));
  }
  const direct = [];
  for (const [host, port] of plan.direct || []) {
    direct.push(await new Promise((resolve) => {
      const socket = net.connect({ host, port });
      let done = false;
      const finish = (value) => { if (!done) { done = true; socket.destroy(); resolve(value); } };
      socket.on('connect', () => finish(true));
      socket.on('error', () => finish(false));
      socket.setTimeout(1000, () => finish(false));
    }));
  }
  const resolver = new Resolver({ timeout: 500, tries: 1 });
  resolver.setServers(['1.1.1.1']);
  let dns = false;
  try { dns = (await resolver.resolve4('example.com')).length > 0; } catch {}
  const externalInterfaces = Object.values(os.networkInterfaces()).flat().filter((a) => !a.internal).length;
  console.log(JSON.stringify({ statuses, direct, dns, externalInterfaces }));
} finally {
  const exited = once(forward, 'exit');
  forward.kill();
  await exited;
}
