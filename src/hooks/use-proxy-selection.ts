import { useCallback, useRef } from 'react'
import {
  closeConnection,
  getConnections,
  selectNodeForGroup,
  unfixedProxy,
} from 'tauri-plugin-mihomo-api'

import {
  useForgetSelection,
  useRecordSelection,
} from '@/hooks/use-record-selection'
import { useVerge } from '@/hooks/use-verge'
import { syncTrayProxySelection } from '@/services/cmds'
import { mutate } from '@/services/mutate'
import { showNotice } from '@/services/notice-service'
import { debugLog } from '@/utils/debug'

const cleanupConnections = async (previousProxy: string) => {
  try {
    const { connections } = await getConnections()
    const cleanupPromises = (connections ?? [])
      .filter((conn) => conn.chains.includes(previousProxy))
      .map((conn) => closeConnection(conn.id))

    if (cleanupPromises.length > 0) {
      await Promise.allSettled(cleanupPromises)
      debugLog(
        `[ProxySelection] Cleaned up ${cleanupPromises.length} connections`,
      )
    }
  } catch (error) {
    console.warn('[ProxySelection] Connection cleanup failed:', error)
  }
}

interface ProxySelectionOptions {
  onSuccess?: () => void
  onError?: (error: unknown) => void
}

interface ProxyChangeRequest {
  groupName: string
  proxyName: string
  previousProxy?: string
  fixed?: string
}

export const useProxySelection = (options: ProxySelectionOptions = {}) => {
  const recordSelection = useRecordSelection()
  const forgetSelection = useForgetSelection()
  const { verge } = useVerge()
  const pendingRequestsRef = useRef<Map<string, ProxyChangeRequest>>(new Map())
  const isProcessingRef = useRef(false)

  const { onSuccess, onError } = options

  const autoCloseConnection = verge?.auto_close_connection ?? false

  const syncTraySelection = useCallback(() => {
    mutate(() => syncTrayProxySelection(), {
      id: 'sync-tray-selection',
      errorNotice: false,
    }).catch((error) => {
      console.error('[ProxySelection] Tray state sync failed:', error)
    })
  }, [])

  const executeChange = useCallback(
    async (request: ProxyChangeRequest) => {
      const { groupName, proxyName, previousProxy, fixed } = request
      const isFixedProxy = fixed === proxyName
      if (isFixedProxy) {
        debugLog(
          `[ProxySelection] Unfixing proxy: ${groupName} -> ${proxyName}`,
        )
      } else {
        debugLog(
          `[ProxySelection] Selecting proxy: ${groupName} -> ${proxyName}`,
        )
      }

      try {
        const result = await mutate(
          () =>
            isFixedProxy
              ? unfixedProxy(groupName)
              : selectNodeForGroup(groupName, proxyName),
          { id: `select-proxy-node:${groupName}`, errorNotice: false },
        )
        if (!result.ok) {
          showNotice.info('shared.feedback.notifications.common.busy', 2000)
          return
        }
        onSuccess?.()
        syncTraySelection()
        if (isFixedProxy) {
          await forgetSelection(groupName)
          debugLog(`[ProxySelection] Proxy and state synced: ${groupName}`)
        } else {
          await recordSelection(groupName, proxyName)
          debugLog(
            `[ProxySelection] Proxy and state synced: ${groupName} -> ${proxyName}`,
          )
        }

        if (autoCloseConnection && previousProxy) {
          void cleanupConnections(previousProxy)
        }
      } catch (error) {
        console.error(
          `[ProxySelection] Failed to switch proxy: ${groupName} -> ${proxyName}`,
          error,
        )
        onError?.(error)
      }
    },
    [
      autoCloseConnection,
      forgetSelection,
      onError,
      onSuccess,
      recordSelection,
      syncTraySelection,
    ],
  )

  const flushChangeQueue = useCallback(async () => {
    if (isProcessingRef.current) return
    isProcessingRef.current = true

    try {
      while (pendingRequestsRef.current.size > 0) {
        const nextEntry = pendingRequestsRef.current.entries().next().value
        if (!nextEntry) break
        const [groupKey, request] = nextEntry
        pendingRequestsRef.current.delete(groupKey)
        await executeChange(request)
      }
    } finally {
      isProcessingRef.current = false
      if (pendingRequestsRef.current.size > 0) {
        void flushChangeQueue()
      }
    }
  }, [executeChange])

  const select = useCallback(
    (
      groupName: string,
      proxyName: string,
      previousProxy?: string,
      fixed?: string,
    ) => {
      pendingRequestsRef.current.set(groupName, {
        groupName,
        proxyName,
        previousProxy,
        fixed,
      })
      void flushChangeQueue()
    },
    [flushChangeQueue],
  )

  return { select }
}
