// In-container loopback -> model gate. No network destination is configurable.
import net from 'node:net';

const socket = process.env.CTXY_GATE_SOCKET || '/gate/ollama.sock';
const rawPort = process.env.CTXY_FORWARD_PORT || '11434';
if (!/^\d{1,5}$/.test(rawPort) || Number(rawPort) > 65535) {
  throw new Error('invalid forwarder port');
}
const parent = process.ppid;
const clients = new Set();
const server = net.createServer({ allowHalfOpen: true }, (client) => {
  if (clients.size >= 64) {
    client.destroy();
    return;
  }
  clients.add(client);
  const upstream = net.connect({ path: socket });
  client.on('error', () => upstream.destroy());
  upstream.on('error', () => client.destroy());
  client.on('close', () => {
    clients.delete(client);
    upstream.destroy();
  });
  client.pipe(upstream).pipe(client);
});
function stop() {
  clearInterval(watchParent);
  server.close();
  for (const client of clients) client.destroy();
}
const watchParent = setInterval(() => {
  if (process.ppid !== parent) stop();
}, 500);
watchParent.unref();
process.on('SIGTERM', stop);
process.on('SIGINT', stop);
server.on('error', () => {
  stop();
  process.exitCode = 1;
});
server.listen(Number(rawPort), '127.0.0.1', () => {
  console.error(`CTXY-FORWARD-READY ${server.address().port}`);
});
