import { showNotice } from '@/services/notice-service'
import { revalidateQueries } from '@/services/query-client'

/** Anything a notice call accepts: translation key, ReactNode, or failure payload. */
type MutateNoticeInput = Parameters<typeof showNotice.error>[0]

export interface MutateOptions<T> {
  /** Commands with the same identity execute in request order. If the queue
   * wait exceeds the timeout, the mutation aborts with an error instead of
   * risking concurrent execution of the same `id`. */
  id: string
  /** Runs after a fulfilled (non-busy) result, e.g. cache merges. */
  onFulfilled?: (value: T) => void
  /** SWR keys revalidated after a fulfilled result. */
  revalidate?: readonly (readonly unknown[] | string)[]
  /** Shown after a fulfilled result (most flows leave this to backend notices). */
  successNotice?: MutateNoticeInput
  /** `false` suppresses the default error toast. */
  errorNotice?: false
}

export type MutateResult<T> = { ok: true; value: T } | { ok: false; value: T }

/** ValidationOutcome-shaped results report backend-side Busy rejection this way. */
const isBusyOutcome = (value: unknown): boolean =>
  typeof value === 'object' &&
  value !== null &&
  (value as { status?: unknown }).status === 'busy'

/** Upper bound for waiting on a queued predecessor; a stalled command must
 * never deadlock every later mutation sharing the same `id`. When the wait
 * exceeds this bound the mutation aborts and rejects rather than risking
 * concurrent execution of the same mutation ID. */
const QUEUE_TIMEOUT_MS = 30_000

const inFlight = new Map<string, Promise<void>>()
export async function mutate<T>(
  invoke: () => Promise<T>,
  options: MutateOptions<T>,
): Promise<MutateResult<T>> {
  const { id } = options
  const previous = inFlight.get(id)
  let release!: () => void
  const settled = new Promise<void>((resolve) => {
    release = resolve
  })
  inFlight.set(id, settled)
  let timedOut = false
  try {
    if (previous) {
      let timeoutHandle: ReturnType<typeof setTimeout> | undefined
      const timeoutPromise = new Promise<boolean>((resolve) => {
        timeoutHandle = setTimeout(() => resolve(false), QUEUE_TIMEOUT_MS)
      })
      const completed = await Promise.race([
        previous.then(() => true),
        timeoutPromise,
      ])
      if (timeoutHandle !== undefined) clearTimeout(timeoutHandle)
      if (!completed) {
        // Abandon instead of running concurrently with the stalled
        // predecessor: reject, but keep the queue slot held until the
        // stalled predecessor itself settles so later waiters can never
        // race with it.
        timedOut = true
        throw new Error(
          `[mutate] queue wait for "${id}" timed out after ${QUEUE_TIMEOUT_MS}ms`,
        )
      }
    }

    const value = await invoke()
    if (isBusyOutcome(value)) {
      return { ok: false, value }
    }
    options.onFulfilled?.(value)
    if (options.revalidate?.length) {
      try {
        await revalidateQueries([...options.revalidate])
      } catch (err) {
        // The backend mutation already succeeded; a revalidation failure must
        // not reject the mutation result.
        console.warn('[mutate] revalidate failed:', err)
      }
    }
    if (options.successNotice !== undefined) {
      showNotice.success(options.successNotice)
    }
    return { ok: true, value }
  } catch (error) {
    if (options.errorNotice !== false) {
      showNotice.error(error)
    }
    throw error
  } finally {
    if (timedOut) {
      // The queue wait timed out: hold this slot until the stalled
      // predecessor (`previous`) itself finishes, so a later waiter queued
      // behind this mutation cannot invoke while the predecessor is still
      // pending.
      previous!
        .catch(() => {})
        .finally(() => {
          release()
          if (inFlight.get(id) === settled) inFlight.delete(id)
        })
    } else {
      release()
      if (inFlight.get(id) === settled) inFlight.delete(id)
    }
  }
}
