import { readFile } from 'node:fs/promises';
import { createConnection } from 'node:net';

try {
  const task = await readFile('.ctxy/prompt.txt', 'utf8');
  const instructions = await readFile('AGENTS.md', 'utf8').catch(error => {
    if (error.code === 'ENOENT') return '';
    throw error;
  });
  const prompt = instructions
    ? `Project instructions (AGENTS.md):\n${instructions}\n\nTask:\n${task}`
    : task;
  const socket = createConnection('/gate/hosted.sock');
  socket.on('connect', () => socket.end(JSON.stringify({ prompt }) + '\n'));
  for await (const chunk of socket) {
    if (!process.stdout.write(chunk)) {
      await new Promise(resolve => process.stdout.once('drain', resolve));
    }
  }
} catch {
  console.error('Hosted OpenCode trial could not read its inputs or reach its model bridge.');
  process.exitCode = 1;
}
