import { config } from '../config.ts'

/** A tool the model may call: a description, a zod schema and the code to run. */
export interface ToolDefinition {
  description: string
  inputSchema: { parse: (value: unknown) => any }
  execute: (args: any) => Promise<unknown>
}

/** Same shape as the provider SDK's helper, kept local to avoid the dependency. */
export function tool (definition: ToolDefinition): ToolDefinition {
  return definition
}

export interface ChatMessage {
  role: 'system' | 'user' | 'assistant' | 'tool'
  content: string
  tool_call_id?: string
  tool_calls?: Array<{ id: string, function: { name: string, arguments: string } }>
}

/**
 * Sends the conversation to the OpenAI-compatible endpoint and runs the tools
 * the model asks for (arguments are parsed with each tool's schema first),
 * until the model answers in plain text or `maxSteps` is reached.
 */
export async function runChat (options: {
  system: string
  messages: ChatMessage[]
  tools: Record<string, ToolDefinition>
  maxSteps?: number
}): Promise<string> {
  const messages: ChatMessage[] = [{ role: 'system', content: options.system }, ...options.messages]
  const tools = Object.entries(options.tools).map(([name, definition]) => ({
    type: 'function',
    function: { name, description: definition.description }
  }))
  for (let step = 0; step < (options.maxSteps ?? 5); step++) {
    const response = await fetch(`${config.chatBot.llmApiUrl}/chat/completions`, {
      method: 'POST',
      headers: {
        'Content-Type': 'application/json',
        Authorization: `Bearer ${process.env.LLM_API_KEY ?? ''}`
      },
      body: JSON.stringify({ model: config.chatBot.model, messages, tools })
    })
    const body = await response.json()
    const message = body.choices?.[0]?.message
    if (!message?.tool_calls?.length) return String(message?.content ?? '')
    messages.push(message)
    for (const call of message.tool_calls) {
      const definition = options.tools[call.function.name]
      let result: unknown
      try {
        const args = definition.inputSchema.parse(JSON.parse(call.function.arguments || '{}'))
        result = await definition.execute(args)
      } catch (error: any) {
        result = { error: String(error?.message ?? error) }
      }
      messages.push({ role: 'tool', tool_call_id: call.id, content: JSON.stringify(result) })
    }
  }
  return 'Sorry, I could not finish that request.'
}
