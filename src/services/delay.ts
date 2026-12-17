import {
  delayProxyByName,
  healthcheckNodeInProvider,
  type ProxyDelay,
} from 'tauri-plugin-mihomo-api'

import {
  memberDetails,
  providerNameOf,
  type InteractableProxyMember,
  type ResolvedProxyMember,
} from '@/types/proxy-view'
import { debugLog } from '@/utils/debug'
import { classifyDelay, DEFAULT_DELAY_TIMEOUT } from '@/utils/delay'
import { isValidUrl } from '@/utils/network'

export type DelaySnapshot = {
  of: (member: ResolvedProxyMember) => number
}

const hashKey = (name: string, group: string) => `${group ?? ''}::${name}`

export interface DelayUpdate {
  delay: number
  elapsed?: number
  updatedAt: number
}

const CACHE_TTL = 30 * 60 * 1000

// Batch concurrency bounds: a sensible default for typical subscription
// groups, capped so very large lists do not flood the core at once.
export const DEFAULT_DELAY_CONCURRENCY = 16
export const MAX_DELAY_CONCURRENCY = 32

class DelayManager {
  private cache = new Map<string, DelayUpdate>()
  private urlMap = new Map<string, string>()

  // Multiple views may subscribe to the same (name, group); a Set keeps every
  // callback alive instead of letting the latest subscriber overwrite others.
  private listenerMap = new Map<string, Set<(update: DelayUpdate) => void>>()

  private groupListenerMap = new Map<string, Set<() => void>>()
  // Consumers compare snapshot identity; replace it only when the group settles.
  private groupSnapshots = new Map<string, DelaySnapshot>()
  private groupSetSnapshots = new Map<
    string,
    ReadonlyMap<string, DelaySnapshot>
  >()
  // Suppress sort notifications until every measurement in a group batch settles.
  private activeBatches = new Map<string, number>()

  private pendingItemUpdates = new Map<string, DelayUpdate[]>()
  private pendingGroupUpdates = new Set<string>()
  private itemFlushScheduled = false
  private groupFlushScheduled = false

  private scheduleOnNextFrame(run: () => void): void {
    if (typeof window !== 'undefined') {
      if (typeof window.requestAnimationFrame === 'function') {
        window.requestAnimationFrame(run)
        return
      }
      if (typeof window.setTimeout === 'function') {
        window.setTimeout(run, 0)
        return
      }
    }

    Promise.resolve().then(run)
  }

  private scheduleItemFlush() {
    if (this.itemFlushScheduled) return
    this.itemFlushScheduled = true

    this.scheduleOnNextFrame(() => {
      this.itemFlushScheduled = false
      const updates = this.pendingItemUpdates
      this.pendingItemUpdates = new Map()

      updates.forEach((queue, key) => {
        const listeners = this.listenerMap.get(key)
        if (!listeners) return

        queue.forEach((update) => {
          // Copied before iterating: a listener is free to unsubscribe as it runs.
          for (const listener of [...listeners]) {
            try {
              listener(update)
            } catch (error) {
              console.error(
                `[DelayManager] Failed to notify item delay listener: ${key}`,
                error,
              )
            }
          }
        })
      })
    })
  }

  private scheduleGroupFlush() {
    if (this.groupFlushScheduled) return
    this.groupFlushScheduled = true

    this.scheduleOnNextFrame(() => {
      this.groupFlushScheduled = false
      const groups = this.pendingGroupUpdates
      this.pendingGroupUpdates = new Set()

      groups.forEach((group) => {
        const listeners = this.groupListenerMap.get(group)
        if (!listeners) return
        // Copied before iterating: a listener is free to unsubscribe as it runs.
        for (const listener of [...listeners]) {
          try {
            listener()
          } catch (error) {
            console.error(
              `[DelayManager] Failed to notify group delay listener: ${group}`,
              error,
            )
          }
        }
      })
    })
  }

  private queueGroupNotification(group: string) {
    if ((this.activeBatches.get(group) ?? 0) > 0) return
    // Invalidate the set wrapper while retaining unaffected per-group identities.
    this.groupSnapshots.delete(group)
    this.groupSetSnapshots.clear()
    this.pendingGroupUpdates.add(group)
    this.scheduleGroupFlush()
  }

  /** Cached set snapshot for `useSyncExternalStore` identity comparisons. */
  groupsDelays(groupKey: string): ReadonlyMap<string, DelaySnapshot> {
    const cached = this.groupSetSnapshots.get(groupKey)
    if (cached) return cached

    const names = groupKey ? groupKey.split('\0') : []
    const snapshots = new Map(
      names.map((name) => [name, this.groupDelays(name)]),
    )
    this.groupSetSnapshots.set(groupKey, snapshots)
    return snapshots
  }

  /** Cached group snapshot whose identity changes only when that group settles. */
  groupDelays(group: string): DelaySnapshot {
    const existing = this.groupSnapshots.get(group)
    if (existing) return existing

    const snapshot: DelaySnapshot = {
      of: (member) => this.getDelayFix(member, group),
    }
    this.groupSnapshots.set(group, snapshot)
    return snapshot
  }

  setUrl(group: string, url: string) {
    if (!isValidUrl(url)) {
      debugLog(
        `[DelayManager] Rejected invalid test URL, group: ${group}, URL: ${url}`,
      )
      this.urlMap.delete(group)
      return
    }
    debugLog(`[DelayManager] Set test URL, group: ${group}, URL: ${url}`)
    this.urlMap.set(group, url)
  }

  getUrl(group: string) {
    const url = this.urlMap.get(group)
    debugLog(
      `[DelayManager] Get test URL, group: ${group}, URL: ${url || 'unset'}`,
    )
    return url || 'http://cp.cloudflare.com/generate_204'
  }

  /** Subscribes one callback; several callbacks may coexist on the same
   * (name, group). Returns a cleanup function that removes only this callback. */
  setListener(
    name: string,
    group: string,
    listener: (update: DelayUpdate) => void,
  ): () => void {
    const key = hashKey(name, group)
    const listeners = this.listenerMap.get(key) ?? new Set()
    listeners.add(listener)
    this.listenerMap.set(key, listeners)

    return () => {
      const current = this.listenerMap.get(key)
      if (!current) return
      current.delete(listener)
      if (current.size === 0) this.listenerMap.delete(key)
    }
  }

  /** Without `listener`, clears every callback for the (name, group) pair;
   * with `listener`, removes only that callback and keeps the rest alive. */
  removeListener(
    name: string,
    group: string,
    listener?: (update: DelayUpdate) => void,
  ) {
    const key = hashKey(name, group)
    if (!listener) {
      this.listenerMap.delete(key)
      return
    }
    const current = this.listenerMap.get(key)
    if (!current) return
    current.delete(listener)
    if (current.size === 0) this.listenerMap.delete(key)
  }

  /** Multiple views may subscribe independently; notifications occur only after settle. */
  addGroupListener(group: string, listener: () => void): () => void {
    const listeners = this.groupListenerMap.get(group) ?? new Set()
    listeners.add(listener)
    this.groupListenerMap.set(group, listeners)

    return () => {
      const current = this.groupListenerMap.get(group)
      if (!current) return
      current.delete(listener)
      if (current.size === 0) this.groupListenerMap.delete(group)
    }
  }

  setDelay(
    name: string,
    group: string,
    delay: number,
    meta?: { elapsed?: number },
  ): DelayUpdate {
    const key = hashKey(name, group)
    debugLog(
      `[DelayManager] Set delay, proxy: ${name}, group: ${group}, delay: ${delay}`,
    )
    const update: DelayUpdate = {
      delay,
      elapsed: meta?.elapsed,
      updatedAt: Date.now(),
    }

    this.cache.set(key, update)

    const queue = this.pendingItemUpdates.get(key)
    if (queue) {
      queue.push(update)
    } else {
      this.pendingItemUpdates.set(key, [update])
    }
    this.scheduleItemFlush()

    return update
  }

  getDelayUpdate(name: string, group: string) {
    const key = hashKey(name, group)
    const entry = this.cache.get(key)
    if (!entry) return undefined

    if (Date.now() - entry.updatedAt > CACHE_TTL) {
      this.cache.delete(key)
      return undefined
    }

    return { ...entry }
  }

  /** Drops cache entries past their TTL in one pass. Entries for nodes that
   * vanished from a subscription are never read again, so without this sweep
   * the map only grows across profile switches and provider refreshes. */
  private sweepExpiredCacheEntries() {
    const now = Date.now()
    for (const [key, entry] of this.cache) {
      if (now - entry.updatedAt > CACHE_TTL) {
        this.cache.delete(key)
      }
    }
  }

  getDelay(name: string, group: string) {
    const update = this.getDelayUpdate(name, group)
    return update ? update.delay : -1
  }

  getDelayFix(member: ResolvedProxyMember, group: string) {
    if (member.kind === 'unresolved') return -1
    const details = memberDetails(member)
    const name = member.ref.name
    const update = this.getDelayUpdate(name, group)
    if (update && (update.delay >= 0 || update.delay === -2)) {
      return update.delay
    }

    if (details?.history && details.history.length > 0) {
      return details.history[details.history.length - 1].delay || 1e6
    }
    return -1
  }

  async unifiedDelayCheck(
    name: string,
    url: string,
    timeout: number,
    providerName?: string,
  ) {
    if (providerName)
      return healthcheckNodeInProvider(providerName, name, url, timeout)
    return delayProxyByName(name, url, timeout)
  }

  /** A single test may notify immediately; a batch defers notification until it settles. */
  async checkDelay(
    member: InteractableProxyMember,
    group: string,
    timeout: number,
  ): Promise<DelayUpdate> {
    // Entry points own the pending mark; measureDelay only writes results.
    this.setDelay(member.ref.name, group, -2)
    const update = await this.measureDelay(member, group, timeout)
    this.queueGroupNotification(group)
    return update
  }

  private async measureDelay(
    member: InteractableProxyMember,
    group: string,
    timeout: number,
  ): Promise<DelayUpdate> {
    const name = member.ref.name
    const providerName =
      member.kind === 'node' ? providerNameOf(member.node) : undefined
    const apiName =
      member.kind === 'node' && member.node.source.kind === 'provider'
        ? member.node.source.proxyName
        : name
    debugLog(
      `[DelayManager] Starting delay check, proxy: ${name}, group: ${group}, timeout: ${timeout}ms`,
    )

    const startTime = Date.now()

    try {
      const url = this.getUrl(group)
      debugLog(`[DelayManager] Invoking delay API, proxy: ${name}, URL: ${url}`)

      // The invoke keeps running when the client-side timeout wins the race;
      // attach a no-op catch so its later rejection (IPC error, dead node)
      // cannot surface as an unhandled rejection during batch checks.
      const invokePromise = this.unifiedDelayCheck(
        apiName,
        url,
        timeout,
        providerName,
      )
      invokePromise.catch(() => {})

      type RaceResult =
        | { timedOut: true }
        | { timedOut: false; result: ProxyDelay }

      let timeoutHandle: ReturnType<typeof setTimeout> | undefined
      const timeoutPromise = new Promise<RaceResult>((resolve) => {
        timeoutHandle = setTimeout(() => resolve({ timedOut: true }), timeout)
      })

      try {
        const outcome = await Promise.race([
          invokePromise.then(
            (result): RaceResult => ({ timedOut: false, result }),
          ),
          timeoutPromise,
        ])

        // Report the real RTT immediately; no artificial pacing floor so
        // fast local/LAN/proxy nodes surface their true latency at once.
        const elapsed = Date.now() - startTime
        // `0` is the shared timeout sentinel expected by `classifyDelay` in `@/utils/delay`.
        const delay = outcome.timedOut ? 0 : outcome.result.delay
        debugLog(
          outcome.timedOut
            ? `[DelayManager] Delay check timed out after ${timeout}ms, proxy: ${name}`
            : `[DelayManager] Delay check completed, proxy: ${name}, result: ${delay}ms`,
        )

        return this.setDelay(name, group, delay, { elapsed })
      } finally {
        if (timeoutHandle !== undefined) clearTimeout(timeoutHandle)
      }
    } catch (error) {
      console.error(`[DelayManager] Delay check error, proxy: ${name}`, error)
      const delay = 1e6 // error
      const elapsed = Date.now() - startTime

      return this.setDelay(name, group, delay, { elapsed })
    }
  }

  async checkListDelay(
    proxies: InteractableProxyMember[],
    group: string,
    timeout: number,
    concurrency = DEFAULT_DELAY_CONCURRENCY,
  ) {
    debugLog(
      `[DelayManager] Batch delay check started, group: ${group}, count: ${proxies.length}, concurrency: ${concurrency}`,
    )
    const names = proxies.map((member) => member.ref.name)
    this.activeBatches.set(group, (this.activeBatches.get(group) ?? 0) + 1)
    names.forEach((name) => {
      this.setDelay(name, group, -2)
    })

    let index = 0
    const startTime = Date.now()

    const help = async (): Promise<void> => {
      const currMember = proxies[index++]
      if (!currMember) return
      const currName = currMember.ref.name

      try {
        // Do not reorder a list around the pointer while batch results are arriving.
        await this.measureDelay(currMember, group, timeout)
      } catch (error) {
        console.error(
          `[DelayManager] Batch delay check failed for proxy: ${currName}`,
          error,
        )
        this.setDelay(currName, group, 1e6)
      }

      return help()
    }

    const actualConcurrency = Math.min(
      Math.max(1, concurrency),
      names.length,
      MAX_DELAY_CONCURRENCY,
    )
    debugLog(`[DelayManager] Effective concurrency: ${actualConcurrency}`)

    // Stagger only worker slot startup (once per worker) so a batch does not
    // hit the core all at once, without adding per-item sleep overhead.
    const promiseList: Promise<void>[] = []
    for (let i = 0; i < actualConcurrency; i++) {
      if (i === 0) {
        promiseList.push(help())
      } else {
        promiseList.push(
          new Promise<void>((resolve) =>
            setTimeout(() => resolve(help()), i * 15),
          ),
        )
      }
    }

    try {
      await Promise.all(promiseList)
    } finally {
      // Always release the batch and notify; otherwise failures leave stale sort state.
      const remaining = (this.activeBatches.get(group) ?? 1) - 1
      if (remaining > 0) {
        this.activeBatches.set(group, remaining)
      } else {
        this.activeBatches.delete(group)
        this.queueGroupNotification(group)
      }
      // Cache entries for nodes that disappeared from subscriptions are only
      // evicted lazily on read; sweep expired entries per batch so long
      // sessions with rotating node lists cannot grow the map forever.
      this.sweepExpiredCacheEntries()
    }
    const totalTime = Date.now() - startTime
    debugLog(
      `[DelayManager] Batch delay check completed, group: ${group}, elapsed: ${totalTime}ms`,
    )
  }

  formatDelay(delay: number, timeout = DEFAULT_DELAY_TIMEOUT) {
    switch (classifyDelay(delay, timeout)) {
      case 'untested':
        return '-'
      case 'testing':
        return 'testing'
      case 'timeout':
        return 'Timeout'
      case 'error':
        return 'Error'
      case 'measured':
        return `${delay}`
    }
  }

  formatDelayColor(delay: number, timeout = DEFAULT_DELAY_TIMEOUT) {
    switch (classifyDelay(delay, timeout)) {
      case 'untested':
      case 'testing':
        return ''
      case 'timeout':
      case 'error':
        return 'error.main'
      case 'measured':
        // Colour and signal bars intentionally use different grading thresholds.
        if (delay >= 400) return 'warning.main'
        if (delay >= 250) return 'primary.main'
        return 'success.main'
    }
  }
}

export default new DelayManager()
