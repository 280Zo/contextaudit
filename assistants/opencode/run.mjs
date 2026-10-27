// Trial-only launcher: no shell expansion, host configuration or credentials.
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { copyFile, mkdir, readFile } from 'node:fs/promises';
import { createInterface } from 'node:readline';

const configDir = `${process.env.XDG_CONFIG_HOME}/opencode`;
await mkdir(configDir, { recursive: true, mode: 0o700 });
await copyFile('.ctxy/opencode.json', `${configDir}/opencode.json`);
const prompt = await readFile('.ctxy/prompt.txt', 'utf8');
const forward = spawn(process.execPath, ['.ctxy/forward.mjs'], { stdio: ['ignore', 'ignore', 'pipe'] });
let child;
let timer;
let session;
try {
  const lines = createInterface({ input: forward.stderr });
  const ready = once(lines, 'line');
  const stopped = once(forward, 'exit').then(() => { throw new Error('model forwarder stopped'); });
  const timeout = new Promise((_, reject) => { timer = setTimeout(() => reject(new Error('model forwarder timed out')), 10000); });
  const [line] = await Promise.race([ready, stopped, timeout]);
  clearTimeout(timer);
  if (!line.startsWith('CTXY-FORWARD-READY ')) throw new Error('model forwarder not ready');
  child = spawn('/usr/local/bin/opencode', [
    'run', '--standalone', '--format', 'json', '--title', 'context-yield trial', '--model', `ollama/${process.env.CTXY_MODEL}`,
  ], { stdio: ['pipe', 'pipe', 'inherit'] });
  const completed = once(child, 'close');
  const events = createInterface({ input: child.stdout });
  events.on('line', (line) => {
    process.stdout.write(`${line}\n`);
    try {
      const event = JSON.parse(line);
      if (typeof event.sessionID === 'string' && /^ses_[A-Za-z0-9_-]{1,128}$/.test(event.sessionID)) session = event.sessionID;
    } catch {}
  });
  child.stdin.on('error', () => {});
  child.stdin.end(prompt);
  const [code] = await completed;
  process.exitCode = code ?? 1;
  if (code === 0) {
    if (!session) throw new Error('OpenCode did not report a session ID');
    child = spawn('/usr/local/bin/opencode', ['session', 'export', '--standalone', session], { stdio: ['ignore', 'pipe', 'inherit'] });
    const exported = once(child, 'close');
    const chunks = [];
    let size = 0;
    for await (const chunk of child.stdout) {
      size += chunk.length;
      if (size > 8 * 1024 * 1024) throw new Error('OpenCode session export exceeded the size limit');
      chunks.push(chunk);
    }
    const [exportCode] = await exported;
    if (exportCode !== 0) throw new Error('OpenCode session export failed');
    let data;
    try { data = JSON.parse(Buffer.concat(chunks).toString('utf8')); }
    catch { throw new Error('OpenCode session export was not valid JSON'); }
    if (!data.info || !Array.isArray(data.messages)) throw new Error('OpenCode session export had an unknown shape');
    process.stdout.write(`${JSON.stringify({ type: 'ctxy_usage', outcome: data.info.outcome, tokens: data.info.tokens,
      turns: data.messages.filter((message) => message.type === 'assistant').length })}\n`);
  }
} catch (error) {
  console.error(error.message);
  process.exitCode = 1;
} finally {
  clearTimeout(timer);
  if (child && child.exitCode === null && child.signalCode === null) child.kill();
  if (forward.exitCode === null && forward.signalCode === null) {
    const stopped = once(forward, 'exit');
    forward.kill();
    await stopped;
  }
}
