import {
  DragDropProvider,
  KeyboardSensor,
  PointerSensor,
  type DragEndEvent,
} from '@dnd-kit/react'
import { isSortable } from '@dnd-kit/react/sortable'
import {
  CheckBoxOutlineBlankRounded,
  CheckBoxRounded,
  ClearRounded,
  ContentPasteRounded,
  DeleteRounded,
  IndeterminateCheckBoxRounded,
  LocalFireDepartmentRounded,
  RefreshRounded,
  TextSnippetOutlined,
} from '@mui/icons-material'
import { Box, Button, Divider, Grid, IconButton, Stack } from '@mui/material'
import { getCurrentWindow } from '@tauri-apps/api/window'
import { readText } from '@tauri-apps/plugin-clipboard-manager'
import { useLockFn } from 'ahooks'
import { throttle } from 'lodash-es'
import {
  memo,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
} from 'react'
import { useTranslation } from 'react-i18next'

import {
  BasePage,
  BaseStyledTextField,
  type DialogRef,
} from '@/components/base'
import { ProfileItem } from '@/components/profile/profile-item'
import { ProfileMore } from '@/components/profile/profile-more'
import {
  ProfileViewer,
  type ProfileViewerRef,
} from '@/components/profile/profile-viewer'
import { ConfigViewer } from '@/components/setting/mods/config-viewer'
import { useProfiles } from '@/hooks/use-profiles'
import {
  deleteProfile,
  enhanceProfiles,
  getRuntimeLogs,
  importProfile,
  importDroppedProfileFile,
  reorderProfile,
  updateProfile,
} from '@/services/cmds'
import { mutate } from '@/services/mutate'
import { errorDetail, showNotice } from '@/services/notice-service'
import {
  fetchProfilesIntoCache,
  getProfileSwitch,
  selectProfile,
  subscribeProfileSwitch,
} from '@/services/profiles'
import { revalidateQuery, useQuery } from '@/services/query-client'
import { useThemeMode } from '@/services/states'
import {
  useProfileLoadingCache,
  useProfileUpdates,
  useSetProfileLoading,
} from '@/store/app-store-context'
import { debugLog } from '@/utils/debug'
import { isValidUrl } from '@/utils/network'

// Must match `worker_limit` (8) in `src-tauri/src/main.rs` to avoid update storms.
const PROFILE_UPDATE_WORKER_LIMIT = 8

const notifyEnhanceOutcome = (outcome: ValidationOutcome): boolean => {
  if (outcome.status === 'valid') return true
  if (outcome.status === 'busy') {
    showNotice.info('shared.feedback.notifications.common.busy', 2000)
  } else if (outcome.status === 'invalid') {
    showNotice.error(
      'profiles.page.feedback.errors.enhanceFailed',
      outcome.message,
      4000,
    )
  } else if (outcome.status === 'skipped') {
    showNotice.info(
      'shared.feedback.notifications.common.busy',
      outcome.reason,
      2000,
    )
  }
  return false
}
const profilePointerSensor = PointerSensor.configure({
  activationConstraints: () => undefined,
})

/**
 * Memoized bridge so per-card callbacks keep a stable identity: the page used
 * to build fresh inline closures per card on every render, defeating
 * ProfileItem's own memo whenever any page state (batch ticks, switch flags)
 * changed. The page passes uid-keyed stable callbacks instead.
 */
const ProfileItemCard = memo(
  ({
    item,
    index,
    selected,
    activating,
    timerUpdateRevision,
    completedUpdateRevision,
    batchMode,
    isSelected,
    mutateProfiles,
    onSelect,
    onEdit,
    onSave,
    onDelete,
    onToggleSelection,
  }: {
    item: IProfileItem
    index: number
    selected: boolean
    activating: boolean
    timerUpdateRevision: number
    completedUpdateRevision: number
    batchMode: boolean
    isSelected: boolean
    mutateProfiles: () => Promise<void>
    onSelect: (uid: string, force: boolean) => void
    onEdit: (item: IProfileItem) => void
    onSave: (uid: string, prev: unknown, curr: unknown) => Promise<void>
    onDelete: (uid: string) => void
    onToggleSelection: (uid: string) => void
  }) => (
    <ProfileItem
      id={item.uid!}
      index={index}
      selected={selected}
      activating={activating}
      itemData={item}
      timerUpdateRevision={timerUpdateRevision}
      completedUpdateRevision={completedUpdateRevision}
      mutateProfiles={mutateProfiles}
      onSelect={(force) => onSelect(item.uid!, force)}
      onEdit={() => onEdit(item)}
      onSave={async (prev, curr) => {
        await onSave(item.uid!, prev, curr)
      }}
      onDelete={() => onDelete(item.uid!)}
      batchMode={batchMode}
      isSelected={isSelected}
      onSelectionChange={() => onToggleSelection(item.uid!)}
    />
  ),
)

const ProfilePage = () => {
  const { t } = useTranslation()
  const [url, setUrl] = useState('')
  const [profileDndRevision, setProfileDndRevision] = useState(0)
  const [activatings, setActivatings] = useState<string[]>([])
  const [loading, setLoading] = useState(false)

  const [batchMode, setBatchMode] = useState(false)
  const [selectedProfiles, setSelectedProfiles] = useState<Set<string>>(
    () => new Set(),
  )
  const profileSwitch = useSyncExternalStore(
    subscribeProfileSwitch,
    getProfileSwitch,
    getProfileSwitch,
  )

  const { profiles = {}, mutateProfiles, error, isStale } = useProfiles()
  const currentProfile = profiles.current

  useEffect(() => {
    const unlisten = getCurrentWindow().onDragDropEvent(async (event) => {
      if (event.payload.type !== 'drop') return
      const paths = event.payload.paths

      let importedAny = false
      for (const file of paths) {
        if (!/\.(ya?ml)$/i.test(file)) {
          showNotice.error('profiles.page.feedback.errors.onlyYaml')
          continue
        }
        try {
          const result = await mutate(() => importDroppedProfileFile(file), {
            id: 'create-profile',
            errorNotice: false,
            revalidate: [['getProfiles']],
          })
          if (result.ok) {
            importedAny = true
          }
        } catch (err) {
          showNotice.error('profiles.page.feedback.errors.importFailed', err)
        }
      }
      if (importedAny) {
        try {
          const enhanceResult = await mutate(() => enhanceProfiles(), {
            id: 'enhance-profiles',
            errorNotice: false,
          })
          if (!enhanceResult.ok) {
            showNotice.info('shared.feedback.notifications.common.busy', 2000)
          } else {
            notifyEnhanceOutcome(enhanceResult.value)
          }
        } catch (err) {
          showNotice.error('profiles.page.feedback.errors.enhanceFailed', err)
        }
      }
    })

    return () => {
      void unlisten.then((cleanup) => cleanup())
    }
  }, [])

  const onEmergencyRefresh = useLockFn(async () => {
    debugLog('[EmergencyRefresh] Starting forced refresh')

    try {
      await Promise.all([revalidateQuery(['getRuntimeLogs']), mutateProfiles()])

      await new Promise((resolve) => setTimeout(resolve, 500))
      await onEnhance(false)

      showNotice.success(
        'profiles.page.feedback.notices.forceRefreshCompleted',
        2000,
      )
    } catch (error) {
      console.error('[EmergencyRefresh] Failed:', error)
      showNotice.error(
        'profiles.page.feedback.notices.emergencyRefreshFailed',
        { message: errorDetail(error) },
        4000,
      )
    }
  })

  const { data: chainLogs = {}, refetch: refetchLogs } = useQuery({
    queryKey: ['getRuntimeLogs'],
    queryFn: getRuntimeLogs,
  })
  const refetchLogsRef = useRef(refetchLogs)
  refetchLogsRef.current = refetchLogs
  const mutateLogs = useCallback(() => refetchLogsRef.current(), [])

  const viewerRef = useRef<ProfileViewerRef>(null)
  const configRef = useRef<DialogRef>(null)

  const profileItems = useMemo(() => {
    const items = profiles.items || []

    const type1 = ['local', 'remote']

    return items.filter((i) => i?.type && type1.includes(i.type))
  }, [profiles])

  const currentActivatings = () => {
    return [...new Set([profiles.current ?? ''])].filter(Boolean)
  }

  const onImport = async () => {
    if (!url) return
    if (!isValidUrl(url)) {
      showNotice.error('profiles.page.feedback.errors.invalidUrl')
      return
    }
    setLoading(true)

    const prevCurrent = profiles.current

    const handleImportSuccess = async (noticeKey: string) => {
      showNotice.success(noticeKey)
      setUrl('')
      await performRobustRefresh(prevCurrent)
    }
    try {
      await mutate(() => importProfile(url), {
        id: 'import-profile',
        errorNotice: false,
      })
      await handleImportSuccess('shared.feedback.notifications.importSuccess')
    } catch (initialErr) {
      console.warn('[ProfileImport] Initial import failed:', initialErr)

      const initialDetail = errorDetail(initialErr)
      if (initialDetail.toLowerCase().includes('legacy tls')) {
        showNotice.error(initialErr)
        return
      }

      showNotice.info('profiles.page.feedback.notifications.importRetry')
      try {
        await mutate(
          () =>
            importProfile(url, {
              with_proxy: false,
              self_proxy: true,
            }),
          {
            id: 'import-profile',
            errorNotice: false,
          },
        )
        await handleImportSuccess(
          'shared.feedback.notifications.importWithClashProxy',
        )
      } catch (retryErr) {
        showNotice.error(
          'profiles.page.feedback.notifications.importFail',
          retryErr,
        )
      }
    } finally {
      setLoading(false)
    }
  }

  // `useProfiles` already retries three times; add only one business-level retry.
  const performRobustRefresh = async (prevCurrent?: string | null) => {
    let retryCount = 0
    const maxRetries = 1
    const baseDelay = 200

    while (retryCount < maxRetries) {
      try {
        debugLog(`[ImportRefresh] Refresh attempt ${retryCount + 1}`)

        const fresh = await fetchProfilesIntoCache()

        await new Promise((resolve) =>
          setTimeout(resolve, baseDelay * (retryCount + 1)),
        )

        if (fresh?.current !== prevCurrent) {
          await onEnhance(false)
        }
        return
      } catch (error) {
        console.error(
          `[ImportRefresh] Refresh attempt ${retryCount + 1} failed:`,
          error,
        )
        retryCount++
        await new Promise((resolve) =>
          setTimeout(resolve, baseDelay * retryCount),
        )
      }
    }

    console.warn('[ImportRefresh] Normal refresh failed; retrying fetch')
    try {
      const fresh = await fetchProfilesIntoCache()
      if (fresh?.current !== prevCurrent) {
        await onEnhance(false)
      }
      showNotice.error(
        'profiles.page.feedback.notifications.importNeedsRefresh',
        3000,
      )
    } catch (finalError) {
      console.error('[ImportRefresh] Final refresh attempt failed:', finalError)
      showNotice.error(
        'profiles.page.feedback.notifications.importNeedsRefresh',
        5000,
      )
    }
  }

  const onDragEnd = async (event: DragEndEvent) => {
    const { operation, canceled } = event
    const { source, target } = operation
    if (canceled || !target || !isSortable(source)) return

    const { index: newIndex, initialIndex: oldIndex } = source.sortable
    if (
      oldIndex < 0 ||
      newIndex < 0 ||
      oldIndex >= profileItems.length ||
      newIndex >= profileItems.length ||
      oldIndex === newIndex
    ) {
      return
    }

    const activeId = profileItems[oldIndex]?.uid
    const overId = profileItems[newIndex]?.uid
    if (activeId == null || overId == null || activeId === overId) return

    try {
      await mutate(() => reorderProfile(activeId, overId), {
        id: 'reorder-profile',
        errorNotice: false,
      })
      mutateProfiles()
    } catch (error) {
      setProfileDndRevision((revision) => revision + 1)
      showNotice.error(error)
    }
  }

  const onSelect = useCallback(
    (profile: string, force: boolean) => {
      selectProfile(profile, force, currentProfile)
    },
    [currentProfile],
  )

  const onEnhance = useLockFn(async (notifySuccess: boolean) => {
    const activeSwitch = getProfileSwitch()
    if (activeSwitch) {
      debugLog(
        `[Profile] Profile switch in progress (${activeSwitch.profile}); skipping enhance`,
      )
      return
    }

    const currentProfiles = currentActivatings()
    setActivatings((prev) => [...new Set([...prev, ...currentProfiles])])

    try {
      const result = await mutate(() => enhanceProfiles(), {
        id: 'enhance-profiles',
        errorNotice: false,
      })
      if (!result.ok) {
        showNotice.info('shared.feedback.notifications.common.busy', 2000)
        return
      }
      if (!notifyEnhanceOutcome(result.value)) return
      mutateLogs()
      if (notifySuccess) {
        showNotice.success(
          'profiles.page.feedback.notifications.profileReactivated',
          1000,
        )
      }
    } catch (err: unknown) {
      showNotice.error(err, 3000)
    } finally {
      setActivatings([])
    }
  })

  const onDelete = useLockFn(async (uid: string) => {
    const current = profiles.current === uid
    try {
      setActivatings([...(current ? currentActivatings() : []), uid])
      await mutate(() => deleteProfile(uid), {
        id: 'delete-profile',
        errorNotice: false,
      })
      mutateProfiles()
      mutateLogs()
      if (current) {
        await onEnhance(false)
      }
    } catch (err: unknown) {
      showNotice.error(err)
    } finally {
      setActivatings([])
    }
  })

  const loadingCache = useProfileLoadingCache()
  const { updateRevisions: completedUpdateRevisions, timerRevisions } =
    useProfileUpdates()
  const setLoadingProfiles = useSetProfileLoading()

  const runProfileUpdates = useCallback(
    async (uids: string[]) => {
      if (uids.length === 0) return

      const throttleMutate = throttle(mutateProfiles, 2000, {
        trailing: true,
      })
      let cursor = 0

      const updateOne = async (uid: string) => {
        try {
          // Per-uid id: the worker pool must not dedupe distinct subscriptions.
          await mutate(() => updateProfile(uid), {
            id: `update-profile:${uid}`,
            errorNotice: false,
          })
          throttleMutate()
        } catch (err: unknown) {
          console.error(`Failed to update profile ${uid}:`, err)
        }
      }

      const worker = async () => {
        while (cursor < uids.length) {
          const uid = uids[cursor++]
          await updateOne(uid)
        }
      }

      try {
        const active = Math.min(PROFILE_UPDATE_WORKER_LIMIT, uids.length)
        await Promise.allSettled(Array.from({ length: active }, worker))
      } finally {
        setLoadingProfiles(uids, false)
        void mutateProfiles()
      }
    },
    [mutateProfiles, setLoadingProfiles],
  )
  const onUpdateAll = useLockFn(async () => {
    const items = profileItems.filter((e) => e.type === 'remote')
    const target = items
      .map((item) => item.uid!)
      .filter((uid) => !loadingCache.has(uid))

    setLoadingProfiles(target, true)
    await runProfileUpdates(target)
  })

  const onCopyLink = async () => {
    try {
      const text = await readText()
      if (text) setUrl(text)
    } catch (err) {
      showNotice.error(err)
    }
  }

  const toggleBatchMode = () => {
    setBatchMode(!batchMode)
    if (!batchMode) {
      setSelectedProfiles(new Set())
    }
  }

  const toggleProfileSelection = useCallback((uid: string) => {
    setSelectedProfiles((prev) => {
      const newSet = new Set(prev)
      if (newSet.has(uid)) {
        newSet.delete(uid)
      } else {
        newSet.add(uid)
      }
      return newSet
    })
  }, [])

  // Stable per-uid bridges for ProfileItemCard. `onSelect` and `onEnhance`
  // capture render state, so they go through latest-refs to keep the bridge
  // identities (and therefore the card memo) stable across renders.
  const onSelectLatestRef = useRef(onSelect)
  onSelectLatestRef.current = onSelect
  const onEnhanceLatestRef = useRef(onEnhance)
  onEnhanceLatestRef.current = onEnhance
  const currentProfileUidRef = useRef(profiles.current)
  currentProfileUidRef.current = profiles.current

  const handleSelectByUid = useCallback((uid: string, force: boolean) => {
    void onSelectLatestRef.current(uid, force)
  }, [])

  const handleEditItem = useCallback((item: IProfileItem) => {
    viewerRef.current?.edit(item)
  }, [])

  const handleSaveByUid = useCallback(
    async (uid: string, prev: unknown, curr: unknown) => {
      if (prev !== curr && currentProfileUidRef.current === uid) {
        await onEnhanceLatestRef.current(false)
      }
    },
    [],
  )

  const handleDeleteByUid = useCallback(
    (uid: string) => {
      if (batchMode) {
        toggleProfileSelection(uid)
      } else {
        void onDelete(uid)
      }
    },
    [batchMode, toggleProfileSelection, onDelete],
  )

  const selectAllProfiles = () => {
    setSelectedProfiles(new Set(profileItems.map((item) => item.uid!)))
  }

  const clearAllSelections = () => {
    setSelectedProfiles(new Set())
  }

  const isAllSelected = () => {
    return (
      profileItems.length > 0 && profileItems.length === selectedProfiles.size
    )
  }

  const getSelectionState = () => {
    if (selectedProfiles.size === 0) {
      return 'none'
    } else if (selectedProfiles.size === profileItems.length) {
      return 'all'
    } else {
      return 'partial'
    }
  }

  const deleteSelectedProfiles = useLockFn(async () => {
    if (selectedProfiles.size === 0) return

    try {
      const currentActivating =
        profiles.current && selectedProfiles.has(profiles.current)
          ? [profiles.current]
          : []

      setActivatings((prev) => [...new Set([...prev, ...currentActivating])])

      for (const uid of selectedProfiles) {
        await mutate(() => deleteProfile(uid), {
          id: 'delete-profile',
          errorNotice: false,
        })
      }

      await mutateProfiles()
      await mutateLogs()

      if (currentActivating.length > 0) {
        await onEnhance(false)
      }

      setSelectedProfiles(new Set())
      setBatchMode(false)

      showNotice.success('profiles.page.feedback.notifications.batchDeleted')
    } catch (err: unknown) {
      showNotice.error(err)
    } finally {
      setActivatings([])
    }
  })

  const mode = useThemeMode()
  const isLight = mode === 'light'
  const dividercolor = isLight
    ? 'rgba(0, 0, 0, 0.06)'
    : 'rgba(255, 255, 255, 0.06)'

  return (
    <BasePage
      full
      title={t('profiles.page.title')}
      contentStyle={{ height: '100%' }}
      header={
        <Box sx={{ display: 'flex', alignItems: 'center', gap: 1 }}>
          {!batchMode ? (
            <>
              {/* Batch mode toggle button */}
              <IconButton
                size="small"
                color="inherit"
                title={t('profiles.page.batch.title')}
                aria-label={t('profiles.page.batch.title')}
                onClick={toggleBatchMode}
              >
                <CheckBoxOutlineBlankRounded />
              </IconButton>

              <IconButton
                size="small"
                color="inherit"
                title={t('profiles.page.actions.updateAll')}
                aria-label={t('profiles.page.actions.updateAll')}
                onClick={onUpdateAll}
              >
                <RefreshRounded />
              </IconButton>

              <IconButton
                size="small"
                color="inherit"
                title={t('profiles.page.actions.viewRuntimeConfig')}
                aria-label={t('profiles.page.actions.viewRuntimeConfig')}
                onClick={() => configRef.current?.open()}
              >
                <TextSnippetOutlined />
              </IconButton>

              <IconButton
                size="small"
                color="primary"
                title={t('profiles.page.actions.reactivate')}
                aria-label={t('profiles.page.actions.reactivate')}
                onClick={() => onEnhance(true)}
              >
                <LocalFireDepartmentRounded />
              </IconButton>

              {(error || isStale) && (
                <IconButton
                  size="small"
                  color="warning"
                  title={t(
                    'profiles.page.feedback.tooltips.forceRefreshStaleData',
                  )}
                  aria-label={t(
                    'profiles.page.feedback.tooltips.forceRefreshStaleData',
                  )}
                  onClick={onEmergencyRefresh}
                  sx={{
                    animation: 'pulse 2s infinite',
                    '@keyframes pulse': {
                      '0%': { opacity: 1 },
                      '50%': { opacity: 0.5 },
                      '100%': { opacity: 1 },
                    },
                  }}
                >
                  <ClearRounded />
                </IconButton>
              )}
            </>
          ) : (
            <Box sx={{ display: 'flex', alignItems: 'center', gap: 1 }}>
              <IconButton
                size="small"
                color="inherit"
                title={
                  isAllSelected()
                    ? t('profiles.page.batch.actions.deselectAll')
                    : t('profiles.page.batch.actions.selectAll')
                }
                aria-label={
                  isAllSelected()
                    ? t('profiles.page.batch.actions.deselectAll')
                    : t('profiles.page.batch.actions.selectAll')
                }
                onClick={
                  isAllSelected() ? clearAllSelections : selectAllProfiles
                }
              >
                {getSelectionState() === 'all' ? (
                  <CheckBoxRounded />
                ) : getSelectionState() === 'partial' ? (
                  <IndeterminateCheckBoxRounded />
                ) : (
                  <CheckBoxOutlineBlankRounded />
                )}
              </IconButton>
              <IconButton
                size="small"
                color="error"
                title={t('profiles.page.batch.actions.delete')}
                aria-label={t('profiles.page.batch.actions.delete')}
                onClick={deleteSelectedProfiles}
                disabled={selectedProfiles.size === 0}
              >
                <DeleteRounded />
              </IconButton>
              <Button size="small" variant="outlined" onClick={toggleBatchMode}>
                {t('profiles.page.batch.actions.done')}
              </Button>
              <Box
                sx={{ flex: 1, textAlign: 'right', color: 'text.secondary' }}
              >
                {t('profiles.page.batch.summary.selected')}{' '}
                {selectedProfiles.size} {t('profiles.page.batch.summary.items')}
              </Box>
            </Box>
          )}
        </Box>
      }
    >
      <Stack
        direction="row"
        spacing={1}
        sx={{
          pt: 1,
          mb: 0.5,
          mx: '10px',
          height: '36px',
          display: 'flex',
          alignItems: 'center',
        }}
      >
        <BaseStyledTextField
          value={url}
          variant="outlined"
          onChange={(e) => setUrl(e.target.value)}
          onKeyDown={(event) => {
            if (event.key !== 'Enter' || event.nativeEvent.isComposing) {
              return
            }
            if (!url || loading) {
              return
            }
            event.preventDefault()
            void onImport()
          }}
          placeholder={t('profiles.page.importForm.placeholder')}
          slotProps={{
            input: {
              sx: { pr: 1 },
              endAdornment: !url ? (
                <IconButton
                  size="small"
                  sx={{ p: 0.5 }}
                  title={t('profiles.page.importForm.actions.paste')}
                  aria-label={t('profiles.page.importForm.actions.paste')}
                  onClick={onCopyLink}
                >
                  <ContentPasteRounded fontSize="inherit" />
                </IconButton>
              ) : (
                <IconButton
                  size="small"
                  sx={{ p: 0.5 }}
                  title={t('shared.actions.clear')}
                  aria-label={t('shared.actions.clear')}
                  onClick={() => setUrl('')}
                >
                  <ClearRounded fontSize="inherit" />
                </IconButton>
              ),
            },
          }}
        />
        <Button
          disabled={!url}
          loading={loading}
          variant="contained"
          size="small"
          sx={{ borderRadius: '6px' }}
          onClick={onImport}
        >
          {t('profiles.page.actions.import')}
        </Button>
        <Button
          variant="contained"
          size="small"
          sx={{ borderRadius: '6px' }}
          onClick={() => viewerRef.current?.create()}
        >
          {t('shared.actions.new')}
        </Button>
      </Stack>

      <Box
        sx={{
          pl: '10px',
          pr: '10px',
          height: 'calc(100% - 48px)',
          overflowY: 'auto',
        }}
      >
        <DragDropProvider
          key={profileDndRevision}
          sensors={[profilePointerSensor, KeyboardSensor]}
          onDragEnd={onDragEnd}
        >
          <Box
            sx={{
              mb: 1.5,
              display: 'grid',
              overflow: 'hidden',
              // Up to 4 columns until a column would pass 480px, then more; 24px is the 3 gaps from `gap: 1`.
              gridTemplateColumns:
                'repeat(auto-fill, minmax(clamp(260px, calc((100% - 24px) / 4), 480px), 1fr))',
              gap: 1,
              px: 0.5,
            }}
          >
            {profileItems.map((item, index) => (
              <ProfileItemCard
                key={item.uid}
                item={item}
                index={index}
                selected={
                  (profileSwitch?.profile ?? currentProfile) === item.uid
                }
                activating={
                  activatings.includes(item.uid!) ||
                  (profileSwitch?.showProgress === true &&
                    profileSwitch.profile === item.uid)
                }
                timerUpdateRevision={timerRevisions.get(item.uid!) ?? 0}
                completedUpdateRevision={
                  completedUpdateRevisions.get(item.uid!) ?? 0
                }
                mutateProfiles={mutateProfiles}
                onSelect={handleSelectByUid}
                onEdit={handleEditItem}
                onSave={handleSaveByUid}
                onDelete={handleDeleteByUid}
                onToggleSelection={toggleProfileSelection}
                batchMode={batchMode}
                isSelected={selectedProfiles.has(item.uid!)}
              />
            ))}
          </Box>
        </DragDropProvider>
        <Divider
          variant="middle"
          flexItem
          sx={{ width: `calc(100% - 32px)`, borderColor: dividercolor }}
        ></Divider>
        <Box sx={{ mt: 1.5, mb: '10px' }}>
          <Grid container spacing={{ xs: 1, lg: 1 }}>
            <Grid size={{ xs: 12, sm: 6, md: 6, lg: 6 }}>
              <ProfileMore
                id="Merge"
                onSave={async (prev, curr) => {
                  if (prev !== curr) {
                    await onEnhance(false)
                  }
                }}
              />
            </Grid>
            <Grid size={{ xs: 12, sm: 6, md: 6, lg: 6 }}>
              <ProfileMore
                id="Script"
                logInfo={chainLogs['Script']}
                onSave={async (prev, curr) => {
                  if (prev !== curr) {
                    await onEnhance(false)
                  }
                }}
              />
            </Grid>
          </Grid>
        </Box>
      </Box>

      <ProfileViewer
        ref={viewerRef}
        onChange={async (isActivating) => {
          mutateProfiles()
          if (isActivating) {
            await onEnhance(false)
          }
        }}
      />
      <ConfigViewer ref={configRef} />
    </BasePage>
  )
}

export default ProfilePage
