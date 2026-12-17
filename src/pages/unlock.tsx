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
import { useCallback, useEffect, useRef, useState } from 'react'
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
const UNLOCK_REASON_ZH: Record<string, string> = {
  // Common / shared
  'Network connection failed': '网络连接失败',
  'Check budget exceeded': '检测预算已耗尽（超时或请求过多）',
  'WAF challenge detected; not a regional block signal':
    '检测到 WAF 验证挑战，并非地区封锁信号',
  'Cloudflare WAF challenge detected; not a regional block signal':
    '检测到 Cloudflare WAF 验证挑战，并非地区封锁信号',
  'Domain reachability does not guarantee account availability':
    '域名可达不代表账号一定可用',

  // Bahamut
  'Region blocked by Bahamut Anime': '巴哈姆特动画疯已封锁当前地区',
  'Token endpoint returned anime payload': 'Token 接口返回了动画疯数据',
  'Token payload lacks anime marker; availability unconfirmed':
    'Token 返回缺少动画疯标识，可用性未确认',
  'Bahamut token request failed': '巴哈姆特 Token 请求失败',
  'Cannot obtain Bahamut device id (network or parse failure)':
    '无法获取巴哈姆特设备 ID（网络或解析失败）',
  'Empty Bahamut device id': '获取到的巴哈姆特设备 ID 为空',
  'Network connection failed on token endpoint': 'Token 接口网络连接失败',

  // ChatGPT
  'ChatGPT returned 403 for this exit region': 'ChatGPT 对当前出口地区返回 403',
  'ChatGPT is not available in this region': 'ChatGPT 在当前地区不可用',
  'ChatGPT compliance API reports an unsupported country/region':
    'ChatGPT 合规接口显示当前国家/地区不受支持',
  'Unexpected ChatGPT compliance response': 'ChatGPT 合规接口返回异常',

  // Claude
  'Trace payload lacks region field; availability unconfirmed':
    'Trace 返回缺少地区字段，可用性未确认',
  'Claude trace probe failed': 'Claude Trace 探测失败',
  "Exit region is on Claude's known restricted list":
    '当前出口地区位于 Claude 已知受限列表中',
  'Unexpected Claude trace response': 'Claude Trace 返回异常',

  // Copilot
  'Copilot is not available in this region': 'Copilot 在当前地区不可用',
  'Copilot returned 403 for this exit region': 'Copilot 对当前出口地区返回 403',
  'Unexpected Copilot response': 'Copilot 返回异常',

  // Disney+
  'IP banned or region blocked by Disney+': 'IP 被 Disney+ 封禁或地区受限',
  'Auth wall (401) prevents region verification':
    '遇到认证拦截 (401)，无法验证地区',
  'Session payload lacks countryCode; availability unconfirmed':
    'Session 返回缺少国家代码，可用性未确认',
  'Session reports inSupportedLocation=true':
    'Session 显示当前地区受支持 (inSupportedLocation=true)',
  'Region detected but service not launched there yet':
    '已检测到地区，但服务尚未在该地区上线',
  'Session lacks inSupportedLocation; availability unconfirmed':
    'Session 缺少支持状态字段，可用性未确认',
  'Invalid GraphQL payload; availability unconfirmed':
    'GraphQL 返回格式无效，可用性未确认',
  'Empty session payload; availability unconfirmed':
    'Session 返回内容为空，可用性未确认',
  'Disney+ session request failed': 'Disney+ Session 请求失败',

  // Gemini
  'Page lacks region marker; availability unconfirmed':
    '页面缺少地区标识，可用性未确认',
  'Gemini probe failed': 'Gemini 探测失败',
  "Exit region is on Gemini's known restricted list":
    '当前出口地区位于 Gemini 已知受限列表中',
  'Unexpected Gemini response': 'Gemini 返回异常',

  // Instagram
  'Instagram rate limited; audio availability unconfirmed':
    'Instagram 触发限流，音频可用性未确认',
  'Login wall detected; audio availability unconfirmed':
    '遇到登录墙，音频可用性未确认',
  'Embed page reports audio enabled (should_mute_audio=false)':
    '嵌入页面显示音频已启用 (should_mute_audio=false)',
  'Embed page reports audio muted for this region (should_mute_audio=true)':
    '嵌入页面显示当前地区音频已静音 (should_mute_audio=true)',
  'Instagram embed reachable without audio restriction':
    'Instagram 嵌入页面可达且无音频限制',
  'Unexpected Instagram response': 'Instagram 返回异常',

  // Meta AI
  'Meta AI is not available in this region': 'Meta AI 在当前地区不可用',
  'Anti-bot challenge detected; availability unconfirmed':
    '检测到反爬验证挑战，可用性未确认',
  'Meta AI returned 403 (WAF/TLS blocked); availability unconfirmed':
    'Meta AI 返回 403（被 WAF/TLS 拦截），可用性未确认',
  'Meta AI page reports the service is unavailable in this region':
    'Meta AI 页面提示该服务在当前地区不可用',
  'Login wall detected; availability unconfirmed': '遇到登录墙，可用性未确认',
  'Meta AI reachable; account availability may still vary':
    'Meta AI 可达，但账号实际可用性可能仍有差异',
  'Unexpected Meta AI response': 'Meta AI 返回异常',

  // Netflix
  'IP banned or region blocked by Netflix': 'IP 被 Netflix 封禁或地区受限',
  'Originals Only: title catalog restricted for this region':
    '仅限自制剧：当前地区的片库受限',
  'Originals Only: only Netflix Originals available in this region':
    '仅限自制剧：当前地区仅可观看 Netflix 原创内容',
  'Title page reachable; domain reachability does not guarantee full catalog access':
    '剧集页面可达；域名可达不代表可看完整片库',
  'Unexpected Netflix title response': 'Netflix 剧集页面返回异常',
  'Netflix title probes failed': 'Netflix 剧集探测失败',
  'Titles reachable but region could not be resolved':
    '剧集页面可达，但无法解析地区',
  'Title page reachable; region resolved from response headers':
    '剧集页面可达，已从响应头解析出地区',

  // Prime Video
  'Prime Video blocked this region or WAF challenge detected':
    'Prime Video 封锁了当前地区或检测到 WAF 验证',
  'Prime Video reports the service is restricted in this region':
    'Prime Video 提示该服务在当前地区受限',
  'Territory resolved; catalog availability may still vary by account':
    '已解析出所属地区，具体片库可能因账号而异',
  'Prime Video homepage reachable without geo-block marker':
    'Prime Video 首页可达且无地区封锁标识',
  'Unexpected Prime Video response': 'Prime Video 返回异常',

  // Reddit
  'Reddit is not available in this region': 'Reddit 在当前地区不可用',
  'Reddit returned 403 after retry; confirmed regional block':
    'Reddit 重试后仍返回 403，已确认为地区封锁',
  'Reddit rate limited; availability unconfirmed':
    'Reddit 触发限流，可用性未确认',
  'Reddit reachable; login-gated features may still vary':
    'Reddit 可达，需登录的功能可能仍有差异',
  'Unexpected Reddit response': 'Reddit 返回异常',

  // Spotify
  'Spotify blocked this region (non-standard status code)':
    'Spotify 封锁了当前地区（非标准状态码）',
  'Spotify reports the service is not available in this country':
    'Spotify 提示该服务在当前国家/地区不可用',
  'Country detected but Spotify is not launched there':
    '已检测到国家/地区，但 Spotify 尚未在该地推出',
  'Country selector reachable; account availability may still vary':
    '国家选择器页面可达，账号实际可用性可能仍有差异',
  'Unexpected Spotify country-selector response': 'Spotify 国家选择器返回异常',

  // TikTok
  'TikTok reports the service is not available in this region':
    'TikTok 提示该服务在当前地区不可用',
  'TikTok is blocked in mainland China': 'TikTok 在中国大陆被封锁',
  'TikTok reachable; domain reachability does not guarantee full feature access':
    'TikTok 可达；域名可达不代表可使用全部功能',
  'Unexpected TikTok response': 'TikTok 返回异常',

  // YouTube Premium
  'YouTube Premium is not available in this region':
    'YouTube Premium 在当前地区不可用',
  'Premium page reachable; subscription availability may still vary':
    'Premium 页面可达，具体订阅可用性可能仍有差异',
  'Premium page reachable with region marker': 'Premium 页面可达且包含地区标识',
  'Page lacks Premium markers; availability unconfirmed':
    '页面缺少 Premium 标识，可用性未确认',
  'Unexpected YouTube Premium response': 'YouTube Premium 返回异常',
}

const translateUnlockReason = (reason: string, language?: string): string => {
  if (!language || !language.toLowerCase().startsWith('zh')) {
    return reason
  }
  const exact = UNLOCK_REASON_ZH[reason]
  if (exact) return exact

  const apiCodeMatch = reason.match(
    /^Region-restricted content \(API code ([^)]+)\)$/,
  )
  if (apiCodeMatch) {
    return `地区受限内容（API 错误码 ${apiCodeMatch[1]}）`
  }

  const httpMatch = reason.match(/^HTTP (\d{3})(.*)$/)
  if (httpMatch) {
    return `HTTP ${httpMatch[1]}${httpMatch[2]}`
  }

  return reason
}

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
  const { t, i18n } = useTranslation()
  const theme = useTheme()

  const [unlockItems, setUnlockItems] = useState<UnlockItem[]>([])
  const unlockItemsRef = useRef<UnlockItem[]>([])
  const mountedRef = useRef(true)
  const [isLoadingItems, setIsLoadingItems] = useState(true)
  const [loadError, setLoadError] = useState<string | null>(null)
  const [isCheckingAll, setIsCheckingAll] = useState(false)
  const [loadingItems, setLoadingItems] = useState<string[]>([])

  const saveResultsToStorage = (items: UnlockItem[]) => {
    try {
      localStorage.setItem(UNLOCK_RESULTS_STORAGE_KEY, JSON.stringify(items))
    } catch (err) {
      console.error('Failed to save results to storage:', err)
    }
  }

  const loadUnlockItems = useCallback(async () => {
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

    if (mountedRef.current) {
      setIsLoadingItems(true)
      setLoadError(null)
    }

    try {
      const defaultItems = await getUnlockItems()
      const existingMap = new Map(
        storedItems.map((item) => [normalizeUnlockName(item.name), item]),
      )
      const mergedItems = defaultItems.map((item) => {
        const matchedItem = existingMap.get(normalizeUnlockName(item.name))
        const merged = matchedItem ? { ...matchedItem, name: item.name } : item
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
      if (mountedRef.current) {
        setLoadError(err instanceof Error ? err.message : String(err))
      }
    } finally {
      if (mountedRef.current) {
        setIsLoadingItems(false)
      }
    }
  }, [])

  useEffect(() => {
    mountedRef.current = true
    void loadUnlockItems()
    return () => {
      mountedRef.current = false
    }
  }, [loadUnlockItems])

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
        const message = err instanceof Error ? err.message : String(err)
        const isTimeout = /timed?\s*out/i.test(message)
        showNotice.error(
          isTimeout
            ? 'tests.unlock.page.messages.detectionTimeout'
            : 'shared.feedback.errors.operationFailed',
          err,
        )
      }
      console.error('Failed to check media unlock:', err)
    } finally {
      if (mountedRef.current) {
        setLoadingItems([])
        setIsCheckingAll(false)
      }
    }
  })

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
            flexDirection: 'column',
            justifyContent: 'center',
            alignItems: 'center',
            gap: 2,
            height: '50%',
          }}
        >
          {isLoadingItems ? (
            <CircularProgress />
          ) : loadError ? (
            <>
              <Alert severity="error">
                {loadError || t('shared.feedback.errors.operationFailed')}
              </Alert>
              <Button
                variant="contained"
                size="small"
                onClick={loadUnlockItems}
              >
                {t('shared.actions.retry')}
              </Button>
            </>
          ) : (
            <BaseEmpty textKey="tests.unlock.page.empty" />
          )}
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
                  backgroundColor: 'background.paper',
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
                      {translateUnlockReason(item.reason, i18n.language)}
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
