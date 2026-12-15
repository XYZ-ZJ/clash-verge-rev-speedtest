import { useCallback, useEffect, useRef, useState } from 'react'
import { type Message, type MihomoWebSocket } from 'tauri-plugin-mihomo-api'

import { setCacheData, useQuery } from '@/services/query-client'
import { type WsBackoff, createWsBackoff } from '@/utils/ws-backoff'

interface SharedSubscriptionOwner {
  handleMessage: (data: string) => void
  onConnected?: (ws: MihomoWebSocket) => Promise<void> | void
  cleanup?: () => void
  isMounted: () => boolean
}

interface SharedSubscriptionEntry {
  refs: number
  ws: MihomoWebSocket | null
  reconnectTimer: ReturnType<typeof setTimeout> | null
  connecting: boolean
  owners: Set<SharedSubscriptionOwner>
  activeOwner: SharedSubscriptionOwner | null
  closed: boolean
  backoff: WsBackoff
  connectWs: () => Promise<void>
  scheduleReconnect: () => Promise<void>
}

const sharedSubscriptions = new Map<string, SharedSubscriptionEntry>()
const subscriptionSnapshots = new Map<string, unknown>()

const getSubscriptionSnapshot = <T>(key: string) =>
  subscriptionSnapshots.get(key) as T | undefined

const writeSubscriptionSnapshot = <T>(key: string, data: T) => {
  subscriptionSnapshots.set(key, data)
  void setCacheData<T>([key], data)
}

const pickActiveOwner = (entry: SharedSubscriptionEntry) => {
  if (entry.activeOwner?.isMounted()) return entry.activeOwner

  for (const owner of entry.owners) {
    if (owner.isMounted()) {
      entry.activeOwner = owner
      return owner
    }
  }

  entry.activeOwner = null
  return null
}

const closeSharedSocket = async (entry: SharedSubscriptionEntry) => {
  const ws = entry.ws
  if (!ws) return

  entry.ws = null
  await ws.close()
}

const createSharedSubscriptionEntry = (
  connect: () => Promise<MihomoWebSocket>,
): SharedSubscriptionEntry => {
  const entry: SharedSubscriptionEntry = {
    refs: 0,
    ws: null,
    reconnectTimer: null,
    connecting: false,
    owners: new Set(),
    activeOwner: null,
    closed: false,
    backoff: createWsBackoff(),
    connectWs: async () => {},
    scheduleReconnect: async () => {},
  }

  const clearReconnectTimer = () => {
    if (entry.reconnectTimer) {
      clearTimeout(entry.reconnectTimer)
      entry.reconnectTimer = null
    }
  }

  entry.connectWs = async () => {
    if (entry.closed || entry.connecting || entry.ws) return

    entry.connecting = true
    // Keep the socket reachable from the catch path: if `onConnected` throws
    // (e.g. an initial invoke failing right after a core restart) the socket
    // is neither registered in `entry.ws` nor closed, so every reconnect tick
    // used to leak one open connection until the fault cleared.
    let connected: MihomoWebSocket | null = null
    try {
      const ws = await connect()
      connected = ws
      if (entry.closed) {
        await ws.close()
        return
      }

      const owner = pickActiveOwner(entry)
      await owner?.onConnected?.(ws)
      if (entry.closed) {
        await ws.close()
        return
      }

      ws.addListener((msg: Message) => {
        if (entry.closed || msg.type !== 'Text') return
        const activeOwner = pickActiveOwner(entry)
        if (!activeOwner) return

        activeOwner.handleMessage(msg.data)
      })

      entry.ws = ws
      connected = null
      clearReconnectTimer()
      entry.backoff.reset()
    } catch (ignoreError) {
      if (connected && !entry.ws) {
        await connected.close().catch(() => {})
      }
      if (!entry.closed && !entry.ws) {
        clearReconnectTimer()
        entry.reconnectTimer = setTimeout(
          entry.connectWs,
          entry.backoff.nextDelayMs(),
        )
      }
    } finally {
      entry.connecting = false
    }
  }

  entry.scheduleReconnect = async () => {
    if (entry.closed) return

    clearReconnectTimer()
    await closeSharedSocket(entry)
    if (!entry.closed) {
      entry.reconnectTimer = setTimeout(
        entry.connectWs,
        entry.backoff.nextDelayMs(),
      )
    }
  }

  return entry
}

type Updater<T> = (current?: T) => T

/**
 * Pass either a plain value or a functional updater; the updater is resolved
 * against the current subscription snapshot before the cache is written.
 */
type NextFn<T> = (data: T | Updater<T>) => void

interface HandlerContext<T> {
  next: NextFn<T>
  scheduleReconnect: () => Promise<void>
  isMounted: () => boolean
}

interface HandlerResult {
  handleMessage: (data: string) => void
  onConnected?: (ws: MihomoWebSocket) => Promise<void> | void
  cleanup?: () => void
}

interface UseMihomoWsSubscriptionOptions<T> {
  subscriptionKey: string | null
  fallbackData: T
  connect: () => Promise<MihomoWebSocket>
  /**
   * When > 0, coalesce rapid WebSocket messages by wrapping the `next`
   * function passed to `setupHandlers`.  Only the most recent value is
   * flushed, at most once per `throttleMs` milliseconds.
   *
   * Uses `setTimeout` (not `requestAnimationFrame`) so it keeps working
   * when the window is backgrounded or minimized.
   */
  throttleMs?: number
  setupHandlers: (ctx: HandlerContext<T>) => HandlerResult
}

export const useMihomoWsSubscription = <T>(
  options: UseMihomoWsSubscriptionOptions<T>,
) => {
  const { subscriptionKey, fallbackData, connect, throttleMs, setupHandlers } =
    options
  const connectRef = useRef(connect)
  connectRef.current = connect
  const setupHandlersRef = useRef(setupHandlers)
  setupHandlersRef.current = setupHandlers
  const fallbackDataRef = useRef(fallbackData)
  fallbackDataRef.current = fallbackData

  const subscriptionCacheKey = subscriptionKey
    ? `$sub$${subscriptionKey}`
    : null
  const lastSubscriptionCacheKeyRef = useRef<string | null>(null)
  if (subscriptionCacheKey) {
    lastSubscriptionCacheKeyRef.current = subscriptionCacheKey
  }
  const responseCacheKey =
    subscriptionCacheKey ?? lastSubscriptionCacheKeyRef.current

  // Bumping the epoch re-runs the subscription effect, rebuilding the shared
  // entry (and its captured `connect`/handler closures) under the same key.
  const [refreshEpoch, setRefreshEpoch] = useState(0)

  const response = useQuery<T>({
    queryKey: responseCacheKey ? [responseCacheKey] : ['$sub$__disabled__'],
    queryFn: () =>
      getSubscriptionSnapshot<T>(responseCacheKey!) ?? fallbackData,
    initialData: () =>
      getSubscriptionSnapshot<T>(responseCacheKey ?? '$sub$__disabled__') ??
      fallbackData,
    staleTime: Infinity,
    enabled: subscriptionCacheKey !== null,
  })

  useEffect(() => {
    if (!subscriptionCacheKey) return

    let isMounted = true
    let entry = sharedSubscriptions.get(subscriptionCacheKey)
    if (!entry) {
      entry = createSharedSubscriptionEntry(() => connectRef.current())
      sharedSubscriptions.set(subscriptionCacheKey, entry)
    }

    entry.refs += 1

    let throttleCleanup: (() => void) | undefined
    let wrappedNext: NextFn<T>

    const baseNext: NextFn<T> = (data) => {
      const resolved =
        typeof data === 'function'
          ? (data as Updater<T>)(
              getSubscriptionSnapshot<T>(subscriptionCacheKey),
            )
          : (data as T)
      writeSubscriptionSnapshot(subscriptionCacheKey, resolved)
    }

    if (throttleMs && throttleMs > 0) {
      let pendingQueue: Array<T | Updater<T>> = []
      let timerId: ReturnType<typeof setTimeout> | null = null

      const flush = () => {
        timerId = null
        if (pendingQueue.length > 0) {
          const queue = pendingQueue
          pendingQueue = []
          for (const item of queue) {
            baseNext(item)
          }
        }
      }

      wrappedNext = (data) => {
        if (!timerId) {
          baseNext(data)
          timerId = setTimeout(flush, throttleMs)
        } else if (typeof data === 'function') {
          pendingQueue.push(data)
        } else {
          pendingQueue = [data]
        }
      }

      throttleCleanup = () => {
        if (timerId) {
          clearTimeout(timerId)
          timerId = null
        }
        // Flush any throttled buffered message before disconnecting so the
        // last update is never dropped on unmount.
        flush()
      }
    } else {
      wrappedNext = baseNext
    }

    const {
      handleMessage: handleTextMessage,
      onConnected,
      cleanup,
    } = setupHandlersRef.current({
      next: wrappedNext,
      scheduleReconnect: entry.scheduleReconnect,
      isMounted: () => isMounted,
    })

    const owner: SharedSubscriptionOwner = {
      handleMessage: handleTextMessage,
      onConnected,
      cleanup: () => {
        throttleCleanup?.()
        cleanup?.()
      },
      isMounted: () => isMounted,
    }

    entry.owners.add(owner)
    if (!entry.activeOwner) {
      entry.activeOwner = owner
    }
    void entry.connectWs()

    return () => {
      isMounted = false
      entry.owners.delete(owner)
      owner.cleanup?.()

      if (entry.activeOwner === owner) {
        entry.activeOwner = null
        const nextOwner = pickActiveOwner(entry)
        if (entry.ws && nextOwner?.onConnected) {
          // Hand the live socket to the next owner without an unhandled
          // rejection when its onConnected invoke fails.
          void Promise.resolve(nextOwner.onConnected(entry.ws)).catch(() => {})
        }
      }

      entry.refs -= 1
      if (entry.refs <= 0) {
        entry.closed = true
        if (entry.reconnectTimer) {
          clearTimeout(entry.reconnectTimer)
          entry.reconnectTimer = null
        }
        sharedSubscriptions.delete(subscriptionCacheKey)
        void closeSharedSocket(entry)
      }
    }
    // eslint-disable-next-line react-compiler/react-compiler
    // eslint-disable-next-line react-hooks/exhaustive-deps, @eslint-react/exhaustive-deps
  }, [subscriptionCacheKey, refreshEpoch])

  const refresh = useCallback(() => {
    if (subscriptionCacheKey) {
      writeSubscriptionSnapshot(subscriptionCacheKey, fallbackDataRef.current)
      const entry = sharedSubscriptions.get(subscriptionCacheKey)
      if (entry && !entry.closed && entry.refs > 1) {
        void entry.scheduleReconnect()
      }
    }
    setRefreshEpoch((epoch) => epoch + 1)
  }, [subscriptionCacheKey])

  const setData = useCallback(
    (data: T) => {
      if (responseCacheKey) {
        writeSubscriptionSnapshot(responseCacheKey, data)
      }
    },
    [responseCacheKey],
  )

  return { response, refresh, setData }
}
