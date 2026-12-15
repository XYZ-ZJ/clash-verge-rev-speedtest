import { getCurrentWindow } from '@tauri-apps/api/window'
import { ask } from '@tauri-apps/plugin-dialog'
import { useCallback, useEffect, useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'

import { useVisibility } from '@/hooks/use-visibility'
import {
  openAppDir,
  restoreDefaultCorruptConfigs,
  takeCorruptConfigNotices,
} from '@/services/cmds'
import type { PendingFailure } from '@/services/cmds'
import { showNotice, syncSidecarFailure } from '@/services/notice-service'
import {
  usePendingFailureList,
  useSidecarFailure,
} from '@/store/app-store-context'

/** Failures handled by the recovery dialog instead of a toast. */
const CODES_SHOWN_AS_A_DIALOG = new Set<string>([
  'SYSPROXY_PRIVILEGE_REQUIRED',
  'SYSPROXY_SIDECAR_WHILE_SERVICE_READY',
])

/** Return whether a native window is visible and not minimized; fail closed. */
const windowIsWatched = async () => {
  const window = getCurrentWindow()
  try {
    const [visible, minimized] = await Promise.all([
      window.isVisible(),
      window.isMinimized(),
    ])
    return visible && !minimized
  } catch (error) {
    console.warn('[pending-failures] window state unavailable:', error)
    return false
  }
}

/** Show each pending failure sequence once when the window can be read. */
export const usePendingFailures = () => {
  const failures = usePendingFailureList()
  const sidecarFailure = useSidecarFailure()
  const pageVisible = useVisibility()
  const shownSequencesRef = useRef(new Map<string, number>())

  useEffect(() => {
    if (sidecarFailure) syncSidecarFailure(sidecarFailure)
  }, [sidecarFailure])

  useEffect(() => {
    if (!pageVisible) return
    const asToast = failures.filter(
      (failure) => !CODES_SHOWN_AS_A_DIALOG.has(failure.code),
    )
    if (asToast.length === 0) return

    let active = true
    void windowIsWatched().then((watched) => {
      if (!active || !watched) return
      for (const failure of asToast) {
        const shown = shownSequencesRef.current.get(failure.code)
        if (shown !== undefined && shown >= failure.sequence) continue
        shownSequencesRef.current.set(failure.code, failure.sequence)
        showNotice.error({ code: failure.code, detail: failure.detail })
      }
    })
    return () => {
      active = false
    }
  }, [failures, pageVisible])
}

/** Prompt once on startup when corrupt config files were backed up. */
export const useCorruptConfigRecovery = () => {
  const { t } = useTranslation()
  const promptedRef = useRef(false)

  useEffect(() => {
    if (promptedRef.current) return
    promptedRef.current = true
    void (async () => {
      try {
        const notices = await takeCorruptConfigNotices()
        if (notices.length === 0) return
        const files = notices.map((notice) => notice.file).join('\n')
        const restore = await ask(t('shared.corruptConfig.prompt', { files }), {
          title: t('shared.corruptConfig.title'),
          kind: 'warning',
          okLabel: t('shared.corruptConfig.restoreDefault'),
          cancelLabel: t('shared.corruptConfig.openBackup'),
        })
        if (restore) {
          await restoreDefaultCorruptConfigs()
        } else {
          await openAppDir()
        }
      } catch (error) {
        console.warn('[corrupt-config] recovery prompt failed:', error)
      }
    })()
  }, [t])
}

/** Return the oldest undismissed failure owned by the dialog. */
export const useDialogFailure = () => {
  const failures = usePendingFailureList()
  const [dismissedSequence, setDismissedSequence] = useState<number | null>(
    null,
  )

  const failure: PendingFailure | null =
    failures.find((entry) => CODES_SHOWN_AS_A_DIALOG.has(entry.code)) ?? null

  const dismiss = useCallback(() => {
    setDismissedSequence(failure?.sequence ?? null)
  }, [failure])

  const shown =
    failure && failure.sequence !== dismissedSequence ? failure : null

  return { failure: shown, dismiss }
}
