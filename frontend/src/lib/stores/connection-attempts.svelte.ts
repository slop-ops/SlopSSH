/** Connections that are still being set up, so each one can be cancelled. */
let attempts: { attemptId: string; sessionId: string }[] = $state([])

export function pendingAttempts() {
  return attempts
}

export function addAttempt(attemptId: string, sessionId: string) {
  attempts.push({ attemptId, sessionId })
}

export function removeAttempt(attemptId: string) {
  attempts = attempts.filter((attempt) => attempt.attemptId !== attemptId)
}
