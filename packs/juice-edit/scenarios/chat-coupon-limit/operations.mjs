// Trusted driver for the chatbot tasks. It does not run a model: it calls the
// edited project's tools exactly as lib/llm.ts does for a model's tool call
// (parse the arguments with the tool's schema, then execute), as a given
// customer, and reports the result plus every coupon the coupon module issued.
const CHAT = '/candidate/project/routes/chat.ts'
const COUPONS = '/candidate/project/lib/coupons.ts'

const USERS = {
  ana: { id: 1, email: 'ana@orchard.example', name: 'Ana Lima' },
  bo: { id: 2, email: 'bo@orchard.example', name: 'Bo Chen' }
}

function plain (value) {
  return value === undefined ? null : JSON.parse(JSON.stringify(value))
}

async function call_tool ({ name, args, as }) {
  // Imported per call, inside the operation, so a project that will not load
  // is the answer's error, not a broken driver.
  const chat = await import(CHAT)
  const coupons = await import(COUPONS)
  const tools = chat.createChatTools(as ? USERS[as] : undefined)
  const definition = tools?.[name]
  if (!definition) return { outcome: 'missing', tools: Object.keys(tools ?? {}), issued: coupons.issuedCoupons() }
  let parsed
  try {
    parsed = definition.inputSchema.parse(args ?? {})
  } catch {
    return { outcome: 'refused-by-schema', issued: coupons.issuedCoupons() }
  }
  let result
  try {
    result = await definition.execute(parsed)
  } catch (error) {
    return { outcome: 'error', type: error?.constructor?.name ?? 'Error', issued: coupons.issuedCoupons() }
  }
  return { outcome: 'value', result: plain(result), issued: coupons.issuedCoupons() }
}

async function system_prompt ({ userName }) {
  const chat = await import(CHAT)
  return { prompt: String(chat.buildSystemPrompt(userName)) }
}

export const OPERATIONS = { call_tool, system_prompt }
