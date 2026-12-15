import { expect, it, vi } from 'vitest'

import { revalidateQueries } from '@/services/query-client'

import { mutate } from './mutate'

vi.mock('@/services/notice-service', () => ({
  showNotice: { error: vi.fn(), warning: vi.fn(), success: vi.fn() },
}))
vi.mock('@/services/query-client', () => ({ revalidateQueries: vi.fn() }))

it('executes every queued setting write even when its predecessor fails', async () => {
  let reject!: (error: Error) => void
  const first = mutate(
    () =>
      new Promise<void>((_resolve, rejectFirst) => {
        reject = rejectFirst
      }),
    { id: 'patch-verge-config', errorNotice: false },
  ).catch((error) => error)
  const writeSecond = vi.fn().mockResolvedValue(undefined)
  const onFulfilled = vi.fn()
  const second = mutate(writeSecond, {
    id: 'patch-verge-config',
    onFulfilled,
    errorNotice: false,
  })
  expect(writeSecond).not.toHaveBeenCalled()
  const error = new Error('first write failed')
  reject(error)
  expect(await first).toBe(error)
  expect(await second).toEqual({ ok: true, value: undefined })
  expect(writeSecond).toHaveBeenCalledOnce()
  expect(onFulfilled).toHaveBeenCalledOnce()
})

it('does not reject the mutation when revalidation fails', async () => {
  vi.mocked(revalidateQueries).mockRejectedValueOnce(
    new Error('revalidate boom'),
  )
  const result = await mutate(async () => 'value', {
    id: 'revalidate-fails',
    revalidate: [['some-key']],
  })
  expect(result).toEqual({ ok: true, value: 'value' })
})

it('queue wait times out and rejects instead of running concurrently', async () => {
  vi.useFakeTimers()
  try {
    let releaseFirst!: () => void
    const first = mutate(
      () =>
        new Promise<void>((resolve) => {
          releaseFirst = resolve
        }),
      { id: 'queue-timeout', errorNotice: false },
    )
    const secondInvoke = vi.fn().mockResolvedValue('second')
    const second = mutate(secondInvoke, {
      id: 'queue-timeout',
      errorNotice: false,
    })
    const secondResult = second.catch((error: Error) => error)

    // The second mutation is blocked until the queue wait times out (30s),
    // then rejects instead of running concurrently with the stalled first.
    await vi.advanceTimersByTimeAsync(30_000)
    expect(await secondResult).toEqual(
      new Error(
        '[mutate] queue wait for "queue-timeout" timed out after 30000ms',
      ),
    )
    expect(secondInvoke).not.toHaveBeenCalled()

    // The queue slot is released cleanly once both settle: a later
    // mutation can acquire the queue again without stalling.
    releaseFirst!()
    await first
    const thirdInvoke = vi.fn().mockResolvedValue('third')
    await expect(
      mutate(thirdInvoke, { id: 'queue-timeout', errorNotice: false }),
    ).resolves.toEqual({ ok: true, value: 'third' })
  } finally {
    vi.useRealTimers()
  }
})

it('holds the queue slot after a timeout so a later waiter cannot race the stalled predecessor', async () => {
  vi.useFakeTimers()
  try {
    // A stalls indefinitely until the test releases it.
    let releaseFirst!: () => void
    const first = mutate(
      () =>
        new Promise<void>((resolve) => {
          releaseFirst = resolve
        }),
      { id: 'chained-timeout', errorNotice: false },
    )

    // B waits for A, times out after 30s, and rejects without invoking.
    const secondInvoke = vi.fn().mockResolvedValue('second')
    const second = mutate(secondInvoke, {
      id: 'chained-timeout',
      errorNotice: false,
    })
    const secondResult = second.catch((error: Error) => error)

    await vi.advanceTimersByTimeAsync(30_000)
    expect(await secondResult).toEqual(
      new Error(
        '[mutate] queue wait for "chained-timeout" timed out after 30000ms',
      ),
    )
    expect(secondInvoke).not.toHaveBeenCalled()

    // C queues behind B while A is still pending: the slot must stay held
    // so C cannot invoke concurrently with the stalled A.
    const thirdInvoke = vi.fn().mockResolvedValue('third')
    const third = mutate(thirdInvoke, {
      id: 'chained-timeout',
      errorNotice: false,
    })
    await vi.advanceTimersByTimeAsync(10_000)
    expect(thirdInvoke).not.toHaveBeenCalled()

    // Once A settles, the held slot releases and C runs cleanly.
    releaseFirst!()
    await first
    await expect(third).resolves.toEqual({ ok: true, value: 'third' })
    expect(thirdInvoke).toHaveBeenCalledOnce()
  } finally {
    vi.useRealTimers()
  }
})
