/** A sign-in question. `name`, `instructions` and keyboard-interactive prompt
 * text come from the server: show them as plain text only. */
export interface AuthChallenge {
  host: string
  port: number
  hop: number | null
  username: string
  kind: 'password' | 'passphrase' | 'keyboard_interactive' | 'proxy_password'
  name: string
  instructions: string
  prompts: { text: string; echo: boolean }[]
  retry: boolean
  key_path: string | null
}

export interface AuthPromptEvent {
  id: string
  challenge: AuthChallenge
}

interface PendingAuthPrompt extends AuthPromptEvent {
  attemptId: string
  /** `null` cancels the login. */
  answer: (answers: string[] | null, save: boolean) => Promise<void>
}

let queue: PendingAuthPrompt[] = $state([])

export function currentAuthPrompt() {
  return queue[0]
}

export function addAuthPrompt(prompt: PendingAuthPrompt) {
  queue.push(prompt)
}

export function clearAuthPrompts(attemptId: string) {
  queue = queue.filter((prompt) => prompt.attemptId !== attemptId)
}

export async function answerAuthPrompt(id: string, answers: string[] | null, save = false) {
  const prompt = queue.find((item) => item.id === id)
  queue = queue.filter((item) => item.id !== id)
  await prompt?.answer(answers, save)
}
