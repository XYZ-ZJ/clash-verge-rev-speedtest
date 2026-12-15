import {
  AccessTimeOutlined,
  CancelOutlined,
  CheckCircleOutlined,
  HelpOutlined,
  PendingOutlined,
  RefreshRounded,
} from '@mui/icons-material'
import {
  Alert,
  Box,
  Button,
  Card,
  Chip,
  CircularProgress,
  Divider,
  Grid,
  Tooltip,
  Typography,
  alpha,
  useTheme,
} from '@mui/material'
import { Channel } from '@tauri-apps/api/core'
import { useLockFn } from 'ahooks'
import { useEffect, useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'

import { BaseEmpty, BasePage } from '@/components/base'
import type { UnlockState, UnlockType } from '@/services/bindings'
import {
  checkMediaUnlock,
  checkMediaUnlockItem,
  getUnlockItems,
  type UnlockItem,
} from '@/services/cmds'
import { showNotice } from '@/services/notice-service'

const UNLOCK_RESULTS_STORAGE_KEY = 'clash_verge_unlock_results'

const STATE_LABEL_KEYS: Record<UnlockState, string> = {
  pending: 'tests.unlock.page.states.pending',
  unlocked: 'tests.unlock.page.states.unlocked',
  blocked: 'tests.unlock.page.states.blocked',
  ipv4_only: 'tests.unlock.page.states.ipv4Only',
  restricted: 'tests.unlock.page.states.restricted',
  failed: 'tests.unlock.page.states.failed',
  unknown: 'tests.unlock.page.states.unknown',
}

const UNLOCK_TYPE_LABEL_KEYS: Record<UnlockType, string> = {
  native: 'tests.unlock.page.types.native',
  suspected_dns: 'tests.unlock.page.types.suspectedDns',
  unknown: 'tests.unlock.page.types.unknown',
}

// Maps legacy `status` strings to structured states for older cached items.
const STATE_FROM_STATUS: Record<string, UnlockState> = {
  Pending: 'pending',
  Yes: 'unlocked',
  No: 'blocked',
  'IPv4 Only': 'ipv4_only',
  'Originals Only': 'restricted',
  Soon: 'restricted',
  Restricted: 'restricted',
  Failed: 'failed',
  Unknown: 'unknown',
}

// Fills defaults for older cached `localStorage` entries that predate the
// structured `state` / `unlock_type` / `experimental` / `reason` / `ip_stack`
// fields.
const normalizeUnlockItem = (item: UnlockItem): UnlockItem => ({
  ...item,
  state: item.state ?? STATE_FROM_STATUS[item.status] ?? 'unknown',
  reason: item.reason ?? null,
  unlock_type: item.unlock_type ?? 'unknown',
  experimental: item.experimental ?? false,
  ip_stack: item.ip_stack ?? null,
})

const normalizeUnlockName = (name: string) => name.trim().toLowerCase()

const getStatusPriority = (status: string) => (status === 'Pending' ? 0 : 1)
const mergeOptionalFields = (preferred: UnlockItem, fallback: UnlockItem) => ({
  ...preferred,
  region: preferred.region ?? fallback.region,
  check_time: preferred.check_time ?? fallback.check_time,
})

const dedupeUnlockItems = (items: UnlockItem[]) => {
  const map = new Map<string, UnlockItem>()

  items.forEach((item) => {
    const key = normalizeUnlockName(item.name)
    const existing = map.get(key)

    if (!existing) {
      map.set(key, item)
      return
    }

    const existingPriority = getStatusPriority(existing.status)
    const itemPriority = getStatusPriority(item.status)

    if (itemPriority > existingPriority) {
      map.set(key, mergeOptionalFields(item, existing))
      return
    }

    if (itemPriority < existingPriority) {
      map.set(key, mergeOptionalFields(existing, item))
      return
    }

    map.set(key, mergeOptionalFields(item, existing))
  })

  return Array.from(map.values())
}

const UnlockPage = () => {
  const { t } = useTranslation()
  const theme = useTheme()

  const [unlockItems, setUnlockItems] = useState<UnlockItem[]>([])
  const unlockItemsRef = useRef<UnlockItem[]>([])
  const mountedRef = useRef(true)
  const [isCheckingAll, setIsCheckingAll] = useState(false)
  const [loadingItems, setLoadingItems] = useState<string[]>([])

  const saveResultsToStorage = (items: UnlockItem[]) => {
    try {
      localStorage.setItem(UNLOCK_RESULTS_STORAGE_KEY, JSON.stringify(items))
    } catch (err) {
      console.error('Failed to save results to storage:', err)
    }
  }

  useEffect(() => {
    mountedRef.current = true
    let storedItems: UnlockItem[] = []
    try {
      const itemsJson = localStorage.getItem(UNLOCK_RESULTS_STORAGE_KEY)
      if (itemsJson) {
        storedItems = dedupeUnlockItems(
          (JSON.parse(itemsJson) as UnlockItem[]).map(normalizeUnlockItem),
        )
      }
    } catch (err) {
      console.error('Failed to load results from storage:', err)
    }

    void (async () => {
      try {
        const defaultItems = await getUnlockItems()
        const existingMap = new Map(
          storedItems.map((item) => [normalizeUnlockName(item.name), item]),
        )
        const mergedItems = defaultItems.map((item) => {
          const matchedItem = existingMap.get(normalizeUnlockName(item.name))
          const merged = matchedItem
            ? { ...matchedItem, name: item.name }
            : item
          return normalizeUnlockItem(merged)
        })

        const sortedItems = mergedItems.sort((a, b) =>
          a.name.localeCompare(b.name),
        )
        if (!mountedRef.current) return
        unlockItemsRef.current = sortedItems
        setUnlockItems(sortedItems)
      } catch (err: unknown) {
        console.error('Failed to get unlock items:', err)
      }
    })()
    return () => {
      mountedRef.current = false
    }
  }, [])

  // 执行全部项目检测
  const checkAllMedia = useLockFn(async () => {
    const onComplete = new Channel<UnlockItem>((result) => {
      const updatedItems = unlockItemsRef.current.map((item) =>
        item.name === result.name ? result : item,
      )
      unlockItemsRef.current = updatedItems
      if (!mountedRef.current) return
      setUnlockItems(updatedItems)
      setLoadingItems((items) => items.filter((name) => name !== result.name))
    })

    try {
      setIsCheckingAll(true)
      setLoadingItems(unlockItemsRef.current.map((item) => item.name))
      const result = await checkMediaUnlock(onComplete, true)
      const resultMap = new Map(result.map((item) => [item.name, item]))
      const mergedItems = unlockItemsRef.current
        .map((item) => resultMap.get(item.name) ?? item)
        .sort((a, b) => a.name.localeCompare(b.name))

      unlockItemsRef.current = mergedItems
      saveResultsToStorage(mergedItems)
      if (mountedRef.current) {
        setUnlockItems(mergedItems)
      }
    } catch (err: unknown) {
      if (mountedRef.current) {
        showNotice.error('tests.unlock.page.messages.detectionTimeout', err)
      }
      console.error('Failed to check media unlock:', err)
    } finally {
      if (mountedRef.current) {
        setLoadingItems([])
        setIsCheckingAll(false)
      }
    }
  })

  // 检测单个流媒体服务
  const checkSingleMedia = async (name: string) => {
    setLoadingItems((items) => [...items, name])
    try {
      const result = await checkMediaUnlockItem(name)
      const updatedItems = unlockItemsRef.current.map((item) =>
        item.name === name ? result : item,
      )

      unlockItemsRef.current = updatedItems
      saveResultsToStorage(updatedItems)
      if (mountedRef.current) {
        setUnlockItems(updatedItems)
      }
    } catch (err: unknown) {
      if (mountedRef.current) {
        showNotice.error(
          'tests.unlock.page.messages.detectionFailedWithName',
          { name },
          err,
        )
      }
      console.error(`Failed to check ${name}:`, err)
    } finally {
      if (mountedRef.current) {
        setLoadingItems((items) => items.filter((item) => item !== name))
      }
    }
  }

  // State chip color
  const getStateColor = (state: UnlockState | undefined) => {
    switch (state) {
      case 'unlocked':
        return 'success'
      case 'blocked':
      case 'failed':
        return 'error'
      case 'ipv4_only':
      case 'restricted':
        return 'warning'
      case 'pending':
        return 'default'
      default:
        return 'info'
    }
  }

  // State icon
  const getStateIcon = (state: UnlockState | undefined) => {
    switch (state) {
      case 'pending':
        return <PendingOutlined />
      case 'unlocked':
        return <CheckCircleOutlined />
      case 'blocked':
      case 'failed':
        return <CancelOutlined />
      case 'restricted':
        return <AccessTimeOutlined />
      default:
        return <HelpOutlined />
    }
  }

  // Card border color derived from the structured state
  const getStateBorderColor = (state: UnlockState | undefined) => {
    switch (state) {
      case 'unlocked':
        return theme.palette.success.main
      case 'blocked':
      case 'failed':
        return theme.palette.error.main
      case 'ipv4_only':
      case 'restricted':
        return theme.palette.warning.main
      case 'unknown':
        return theme.palette.info.main
      default:
        return theme.palette.divider
    }
  }

  const isDark = theme.palette.mode === 'dark'

  return (
    <BasePage
      title={t('tests.unlock.page.title')}
      header={
        <Box sx={{ display: 'flex', alignItems: 'center', gap: 1 }}>
          <Button
            variant="contained"
            size="small"
            disabled={
              unlockItems.length === 0 ||
              isCheckingAll ||
              loadingItems.length > 0
            }
            onClick={checkAllMedia}
            startIcon={
              isCheckingAll ? (
                <CircularProgress size={16} color="inherit" />
              ) : (
                <RefreshRounded />
              )
            }
          >
            {isCheckingAll
              ? t('tests.unlock.page.actions.testing')
              : t('tests.page.actions.testAll')}
          </Button>
        </Box>
      }
    >
      <Alert severity="info" variant="outlined" sx={{ mb: 1.5 }}>
        {t('tests.unlock.page.notices.splitRouting')}
      </Alert>
      {unlockItems.length === 0 ? (
        <Box
          sx={{
            display: 'flex',
            justifyContent: 'center',
            alignItems: 'center',
            height: '50%',
          }}
        >
          <BaseEmpty textKey="tests.unlock.page.empty" />
        </Box>
      ) : (
        <Grid container spacing={1.5} columns={{ xs: 1, sm: 2, md: 3 }}>
          {unlockItems.map((item) => (
            <Grid size={1} key={item.name}>
              <Card
                variant="outlined"
                sx={{
                  height: '100%',
                  borderRadius: 2,
                  borderLeft: `4px solid ${getStateBorderColor(item.state)}`,
                  backgroundColor: isDark ? '#282a36' : '#ffffff',
                  position: 'relative',
                  overflow: 'hidden',
                  '&:hover': {
                    backgroundColor: isDark
                      ? alpha(theme.palette.primary.dark, 0.05)
                      : alpha(theme.palette.primary.light, 0.05),
                  },
                  display: 'flex',
                  flexDirection: 'column',
                }}
              >
                <Box sx={{ p: 1.3, flex: 1 }}>
                  <Box
                    sx={{
                      display: 'flex',
                      justifyContent: 'space-between',
                      alignItems: 'center',
                    }}
                  >
                    <Typography
                      variant="subtitle1"
                      sx={{
                        fontWeight: 600,
                        fontSize: '1rem',
                        color: 'text.primary',
                      }}
                    >
                      {item.name}
                    </Typography>
                    <Tooltip title={t('tests.components.item.actions.test')}>
                      <span>
                        <Button
                          size="small"
                          variant="outlined"
                          color="primary"
                          disabled={
                            loadingItems.includes(item.name) || isCheckingAll
                          }
                          sx={{
                            minWidth: '32px',
                            width: '32px',
                            height: '32px',
                            borderRadius: '50%',
                          }}
                          onClick={() => checkSingleMedia(item.name)}
                        >
                          <RefreshRounded
                            sx={{
                              animation: loadingItems.includes(item.name)
                                ? 'spin 1s linear infinite'
                                : 'none',
                              '@keyframes spin': {
                                '0%': { transform: 'rotate(0deg)' },
                                '100%': { transform: 'rotate(360deg)' },
                              },
                            }}
                          />
                        </Button>
                      </span>
                    </Tooltip>
                  </Box>

                  <Box
                    sx={{
                      display: 'flex',
                      alignItems: 'center',
                      flexWrap: 'wrap',
                      gap: 1,
                    }}
                  >
                    <Chip
                      label={t(STATE_LABEL_KEYS[item.state ?? 'unknown'])}
                      color={getStateColor(item.state)}
                      size="small"
                      icon={getStateIcon(item.state)}
                      sx={{
                        fontWeight:
                          item.state === 'pending' ? 'normal' : 'bold',
                      }}
                    />

                    {item.experimental && (
                      <Chip
                        label={t('tests.unlock.page.badges.experimental')}
                        size="small"
                        variant="outlined"
                        color="secondary"
                      />
                    )}

                    {item.region && (
                      <Chip
                        label={item.region}
                        size="small"
                        variant="outlined"
                        color="info"
                      />
                    )}

                    <Chip
                      label={t(
                        UNLOCK_TYPE_LABEL_KEYS[item.unlock_type ?? 'unknown'],
                      )}
                      size="small"
                      variant="outlined"
                    />

                    {item.ip_stack && (
                      <Chip
                        label={item.ip_stack}
                        size="small"
                        variant="outlined"
                        color="primary"
                      />
                    )}
                  </Box>

                  {item.reason && (
                    <Typography
                      variant="caption"
                      sx={{
                        display: 'block',
                        mt: 0.5,
                        color: 'text.secondary',
                        fontSize: '0.72rem',
                      }}
                    >
                      {item.reason}
                    </Typography>
                  )}
                </Box>

                <Divider
                  sx={{
                    borderStyle: 'dashed',
                    borderColor: alpha(theme.palette.divider, 0.2),
                    mx: 1,
                  }}
                />

                <Box sx={{ px: 1.5, py: 0.2 }}>
                  <Typography
                    variant="caption"
                    sx={{
                      display: 'block',
                      color: 'text.secondary',
                      fontSize: '0.7rem',
                      textAlign: 'right',
                    }}
                  >
                    {item.check_time || '-- --'}
                  </Typography>
                </Box>
              </Card>
            </Grid>
          ))}
        </Grid>
      )}
    </BasePage>
  )
}

export default UnlockPage
