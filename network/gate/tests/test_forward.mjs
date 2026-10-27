import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { mkdtemp, rm } from 'node:fs/promises';
import net from 'node:net';
import path from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';

test('forwarder round-trips bytes through the Unix socket', { timeout: 5000 }, async (t) => {
  const dir = await mkdtemp(path.join(process.cwd(), '.forward-test-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const socket = path.join(dir, 'test.sock');
  const server = net.createServer((client) => client.pipe(client));
  t.after(() => server.close());
  server.listen(socket);
  await once(server, 'listening');
  const child = spawn(process.execPath, [fileURLToPath(new URL('../forward.mjs', import.meta.url))], {
    env: { ...process.env, CTXY_GATE_SOCKET: socket, CTXY_FORWARD_PORT: '0' },
    stdio: ['ignore', 'ignore', 'pipe'],
  });
  t.after(async () => {
    if (child.exitCode === null) {
      const exit = once(child, 'exit');
      child.kill();
      await exit;
    }
  });
  const ready = await Promise.race([
    once(child.stderr, 'data').then(([data]) => data.toString()),
    once(child, 'exit').then(([code]) => { throw new Error(`forwarder exited: ${code}`); }),
  ]);
  assert.match(ready, /^CTXY-FORWARD-READY \d+\n$/);
  const client = net.connect({ host: '127.0.0.1', port: Number(ready.trim().split(' ')[1]) });
  t.after(() => client.destroy());
  await once(client, 'connect');
  const bytes = Buffer.from('hello\0\n\xff', 'latin1');
  client.end(bytes);
  const parts = [];
  for await (const part of client) parts.push(part);
  assert.deepEqual(Buffer.concat(parts), bytes);
});
