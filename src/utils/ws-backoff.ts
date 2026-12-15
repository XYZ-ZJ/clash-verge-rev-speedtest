export interface WsBackoffOptions {
  /** Initial reconnect delay in milliseconds (default 1000). */
  baseMs?: number
  /** Upper bound for the exponential growth (default 30000). */
  maxMs?: number
  /** Fraction of the exponential delay added as random jitter (default 0.25). */
  jitterRatio?: number
}

export interface WsBackoff {
  /** Delay for the next reconnect attempt; grows exponentially with jitter. */
  nextDelayMs: () => number
  /** Reset the growth after a successful connection. */
  reset: () => void
}

/** Exponential backoff (1s -> 2s -> 4s -> ... -> 30s cap) with random jitter
 * so concurrent supervisors never reconnect in lockstep. */
export const createWsBackoff = (options: WsBackoffOptions = {}): WsBackoff => {
  const baseMs = options.baseMs ?? 1_000
  const maxMs = options.maxMs ?? 30_000
  const jitterRatio = options.jitterRatio ?? 0.25
  let attempt = 0

  return {
    nextDelayMs: () => {
      const exponential = Math.min(baseMs * 2 ** attempt, maxMs)
      attempt += 1
      const jitter = exponential * jitterRatio * Math.random()
      return Math.round(exponential + jitter)
    },
    reset: () => {
      attempt = 0
    },
  }
}
