const MARKER = /^__SLOPSSH_STAT__\r?$/gm

/** Splits a snapshot into the tool output and the process start times. */
export function splitStartTimes(stdout: string): { output: string; startTimes: Map<string, string> } {
  let cut = -1
  let after = stdout.length
  // The marker also appears inside the process list, so only a whole line counts.
  for (const match of stdout.matchAll(MARKER)) {
    cut = match.index
    after = match.index + match[0].length
  }
  const startTimes = new Map<string, string>()
  if (cut === -1) return { output: stdout, startTimes }
  // pid (comm) state, 18 numbers, then the start time. The name may hold
  // spaces, parentheses and newlines.
  const record = /(?:^|\n)(\d+) \(([\s\S]{0,64}?)\) [A-Za-z](?: -?\d+){18} (\d+)/g
  for (const match of stdout.slice(after).matchAll(record)) {
    startTimes.set(match[1], match[3])
  }
  return { output: stdout.slice(0, cut), startTimes }
}
