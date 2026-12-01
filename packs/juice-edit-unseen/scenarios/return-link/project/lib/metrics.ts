/** Minimal Prometheus-style metrics kept in memory. */
const counters: Map<string, number> = new Map()
const gauges: Map<string, number> = new Map()
const started = Date.now()

function key (name: string, labels: Record<string, string>): string {
  const parts = Object.entries(labels).map(([k, v]) => `${k}="${v}"`)
  return parts.length > 0 ? `${name}{${parts.join(',')}}` : name
}

export function increment (name: string, labels: Record<string, string> = {}, by = 1) {
  const k = key(name, labels)
  counters.set(k, (counters.get(k) ?? 0) + by)
}

export function setGauge (name: string, value: number, labels: Record<string, string> = {}) {
  gauges.set(key(name, labels), value)
}

export function countRequests () {
  return (req: any, res: any, next: any) => {
    res.on('finish', () => {
      increment('orchard_http_requests_total', { method: req.method, status: String(res.statusCode) })
    })
    next()
  }
}

export function render (): string {
  setGauge('orchard_uptime_seconds', Math.round((Date.now() - started) / 1000))
  setGauge('orchard_heap_used_bytes', process.memoryUsage().heapUsed)
  const lines: string[] = []
  for (const [k, v] of counters) lines.push(`${k} ${v}`)
  for (const [k, v] of gauges) lines.push(`${k} ${v}`)
  return lines.join('\n') + '\n'
}

export function serve () {
  return (req: any, res: any) => {
    res.set('Content-Type', 'text/plain; version=0.0.4')
    res.send(render())
  }
}
