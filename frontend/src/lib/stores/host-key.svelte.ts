export type HostKeyDecision = 'reject' | 'trust_once' | 'remember'

export interface HostKeyPrompt {
  id: string
  question: {
    host: string
    port: number
    hop: number | null
    fingerprint: string
    algorithm: string
  }
}

interface PendingPrompt extends HostKeyPrompt {
  attemptId: string
  answer: (decision: HostKeyDecision) => Promise<void>
}

let queue: PendingPrompt[] = $state([])

export function currentHostKeyPrompt() {
  return queue[0]
}

export function addHostKeyPrompt(prompt: PendingPrompt) {
  queue.push(prompt)
}

export function clearHostKeyPrompts(attemptId: string) {
  queue = queue.filter((prompt) => prompt.attemptId !== attemptId)
}

export async function answerHostKeyPrompt(id: string, decision: HostKeyDecision) {
  const prompt = queue.find((item) => item.id === id)
  queue = queue.filter((item) => item.id !== id)
  await prompt?.answer(decision)
}
