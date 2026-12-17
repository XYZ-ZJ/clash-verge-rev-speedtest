import {
  GppGoodOutlined,
  GppMaybeOutlined,
  RefreshOutlined,
  SecurityOutlined,
  VisibilityOffOutlined,
  VisibilityOutlined,
} from '@mui/icons-material'
import {
  Alert,
  Box,
  Button,
  Chip,
  FormControlLabel,
  IconButton,
  Skeleton,
  Switch,
  Typography,
} from '@mui/material'
import { getCurrentWebviewWindow } from '@tauri-apps/api/webviewWindow'
import { useEffect } from 'foxact/use-abortable-effect'
import { useIntersection } from 'foxact/use-intersection'
import { useLocalStorage } from 'foxact/use-local-storage'
import type { XOR } from 'foxts/ts-xor'
import {
  forwardRef,
  memo,
  useCallback,
  useEffectEvent,
  useMemo,
  useRef,
  useState,
} from 'react'
import { useTranslation } from 'react-i18next'

import { getDnsLeakInfo } from '@/services/api'
import {
  computeRemainingSeconds,
  getBackoffDelaySeconds,
} from '@/services/ip-risk'
import { useQuery } from '@/services/query-client'
import getSystem from '@/utils/get-system'

import { EnhancedCard } from './enhanced-card'

const DNS_REFRESH_SECONDS = 300
const COUNTDOWN_TICK_INTERVAL = 5_000
const DNS_LEAK_CACHE_KEY = 'cv_dns_leak_cache'

const InfoItem = memo(({ label, value }: { label: string; value?: string }) => {
  const { t } = useTranslation()
  return (
    <Box sx={{ mb: 0.7, display: 'flex', alignItems: 'flex-start' }}>
      <Typography
        variant="body2"
        color="text.secondary"
        sx={{ minWidth: 60, mr: 0.5, flexShrink: 0, textAlign: 'right' }}
      >
        {label}:
      </Typography>
      <Typography
        variant="body2"
        sx={{
          ml: 0.5,
          overflow: 'hidden',
          textOverflow: 'ellipsis',
          wordBreak: 'break-word',
          whiteSpace: 'normal',
          flexGrow: 1,
        }}
      >
        {value || t('home.components.dnsLeak.status.unknown')}
      </Typography>
    </Box>
  )
})

const getCountryFlag = (countryCode: string | undefined) => {
  if (!countryCode) return ''
  const codePoints = countryCode
    .toUpperCase()
    .split('')
    .map((char) => 127397 + char.charCodeAt(0))
  return String.fromCodePoint(...codePoints)
}

type CountDownState = XOR<
  {
    type: 'countdown'
    remainingSeconds: number
  },
  {
    type: 'revalidating'
  }
>

const DnsLeakCardContainer = forwardRef<
  HTMLElement,
  React.PropsWithChildren<{ hasLeak?: boolean | null }>
>(({ children, hasLeak }, ref) => {
  const { t } = useTranslation()
  const { refetch: mutate } = useDnsLeakInfo()

  return (
    <EnhancedCard
      title={t('home.components.dnsLeak.title')}
      icon={<SecurityOutlined />}
      iconColor={
        hasLeak === true ? 'warning' : hasLeak === false ? 'primary' : 'info'
      }
      ref={ref}
      action={
        <IconButton
          size="small"
          aria-label={t('shared.actions.refresh')}
          onClick={() => mutate()}
        >
          <RefreshOutlined />
        </IconButton>
      }
    >
      {children}
    </EnhancedCard>
  )
})

export const DnsLeakCard = () => {
  const { t } = useTranslation()
  const [showIp, setShowIp] = useState(false)
  const [autoRefresh, setAutoRefresh] = useLocalStorage(
    'dns-leak-auto-refresh',
    false,
  )
  const appWindow = useMemo(() => getCurrentWebviewWindow(), [])

  const [containerRef, hasIntersected] = useIntersection({
    rootMargin: '0px',
  })

  const [countdown, setCountdown] = useState<CountDownState>({
    type: 'countdown',
    remainingSeconds: DNS_REFRESH_SECONDS,
  })

  const {
    data: dnsData,
    error,
    isLoading,
    isFetching,
    refetch: mutate,
  } = useDnsLeakInfo(autoRefresh)

  // Consecutive auto-refresh failure count for exponential backoff.
  const failureCountRef = useRef(0)
  // Absolute timestamp (ms) of the next scheduled refresh; survives failed
  // ticks so backoff delays are not immediately overwritten by the next tick.
  const nextRefreshAtRef = useRef<number | null>(null)

  // Track successful fetches (manual or auto) to reschedule the next refresh.
  useEffect(() => {
    const ts = dnsData?.lastFetchTs
    if (ts == null) return
    nextRefreshAtRef.current = ts + DNS_REFRESH_SECONDS * 1000
    failureCountRef.current = 0
  }, [dnsData?.lastFetchTs])

  const onCountdownTick = useEffectEvent(async () => {
    const now = Date.now()
    const ts = dnsData?.lastFetchTs
    const targetTs =
      nextRefreshAtRef.current ?? (ts ? ts + DNS_REFRESH_SECONDS * 1000 : null)
    if (targetTs === null) return

    const remaining = computeRemainingSeconds(targetTs, now) ?? 0

    if (remaining <= 0) {
      if (
        hasIntersected &&
        navigator.onLine &&
        countdown.type !== 'revalidating' &&
        (await appWindow.isVisible())
      ) {
        setCountdown({ type: 'revalidating' })
        try {
          await mutate()
          // Reset the failure count and reschedule on success.
          failureCountRef.current = 0
          nextRefreshAtRef.current = Date.now() + DNS_REFRESH_SECONDS * 1000
          setCountdown({
            type: 'countdown',
            remainingSeconds: DNS_REFRESH_SECONDS,
          })
        } catch {
          // Exponential backoff on failure: 30s -> 60s -> 120s -> 300s.
          const delaySec = getBackoffDelaySeconds(failureCountRef.current)
          failureCountRef.current += 1
          nextRefreshAtRef.current = Date.now() + delaySec * 1000
          setCountdown({
            type: 'countdown',
            remainingSeconds: delaySec,
          })
        }
      }
    } else {
      setCountdown({
        type: 'countdown',
        remainingSeconds: remaining,
      })
    }
  })

  const initialAutoTriggeredRef = useRef(false)

  useEffect(() => {
    if (!autoRefresh) {
      initialAutoTriggeredRef.current = false
      return
    }
    if (
      hasIntersected &&
      !dnsData &&
      !error &&
      !isFetching &&
      !initialAutoTriggeredRef.current
    ) {
      initialAutoTriggeredRef.current = true
      void mutate().catch(() => {
        // Back off on initial failure instead of getting stuck retrying.
        const delaySec = getBackoffDelaySeconds(failureCountRef.current)
        failureCountRef.current += 1
        nextRefreshAtRef.current = Date.now() + delaySec * 1000
      })
    }
  }, [autoRefresh, hasIntersected, dnsData, error, isFetching, mutate])

  useEffect(() => {
    if (!autoRefresh) return

    let timer: number | null = null

    if (hasIntersected) {
      timer = window.setInterval(onCountdownTick, COUNTDOWN_TICK_INTERVAL)
    }

    const onVisibilityChange = () => {
      if (document.hidden) {
        if (timer != null) {
          clearInterval(timer)
          timer = null
        }
      } else if (hasIntersected) {
        if (timer == null) {
          timer = window.setInterval(onCountdownTick, COUNTDOWN_TICK_INTERVAL)
        }
      }
    }

    document.addEventListener('visibilitychange', onVisibilityChange)

    return () => {
      if (timer != null) clearInterval(timer)
      document.removeEventListener('visibilitychange', onVisibilityChange)
    }
  }, [autoRefresh, hasIntersected])

  const toggleShowIp = useCallback(() => {
    setShowIp((prev) => !prev)
  }, [])

  let mainElement: React.ReactElement

  switch (true) {
    case isLoading || (isFetching && !dnsData):
      mainElement = (
        <Box sx={{ display: 'flex', flexDirection: 'column', gap: 1 }}>
          <Skeleton variant="text" width="60%" height={30} />
          <Skeleton variant="text" width="80%" height={24} />
          <Skeleton variant="text" width="70%" height={24} />
          <Skeleton variant="text" width="50%" height={24} />
        </Box>
      )
      break
    case !!error && !dnsData:
      mainElement = (
        <Box sx={{ height: '100%', display: 'flex', flexDirection: 'column' }}>
          <Box
            sx={{
              flex: 1,
              display: 'flex',
              flexDirection: 'column',
              alignItems: 'center',
              justifyContent: 'center',
              color: 'error.main',
            }}
          >
            <Typography variant="body1" color="error">
              {error instanceof Error
                ? error.message
                : t('home.components.dnsLeak.errors.load')}
            </Typography>
            <Button onClick={() => mutate()} sx={{ mt: 2 }}>
              {t('shared.actions.retry')}
            </Button>
          </Box>
          <Box
            sx={{
              mt: 'auto',
              pt: 0.5,
              borderTop: 1,
              borderColor: 'divider',
              display: 'flex',
              justifyContent: 'space-between',
              alignItems: 'center',
              opacity: 0.7,
              fontSize: '0.7rem',
            }}
          >
            <FormControlLabel
              sx={{ m: 0 }}
              control={
                <Switch
                  size="small"
                  checked={autoRefresh}
                  onChange={(_, checked) => setAutoRefresh(checked)}
                />
              }
              label={
                <Typography variant="caption">
                  {t('home.components.dnsLeak.labels.autoRefresh')}
                </Typography>
              }
            />
          </Box>
        </Box>
      )
      break
    case !dnsData:
      mainElement = (
        <Box sx={{ height: '100%', display: 'flex', flexDirection: 'column' }}>
          <Box
            sx={{
              flex: 1,
              display: 'flex',
              flexDirection: 'column',
              alignItems: 'center',
              justifyContent: 'center',
              gap: 1.5,
            }}
          >
            <Button
              variant="outlined"
              size="small"
              startIcon={<SecurityOutlined fontSize="small" />}
              onClick={() => mutate()}
              disabled={isFetching}
            >
              {t('shared.actions.check')}
            </Button>
          </Box>
          <Box
            sx={{
              mt: 'auto',
              pt: 0.5,
              borderTop: 1,
              borderColor: 'divider',
              display: 'flex',
              justifyContent: 'space-between',
              alignItems: 'center',
              opacity: 0.7,
              fontSize: '0.7rem',
            }}
          >
            <FormControlLabel
              sx={{ m: 0 }}
              control={
                <Switch
                  size="small"
                  checked={autoRefresh}
                  onChange={(_, checked) => setAutoRefresh(checked)}
                />
              }
              label={
                <Typography variant="caption">
                  {t('home.components.dnsLeak.labels.autoRefresh')}
                </Typography>
              }
            />
          </Box>
        </Box>
      )
      break
    default: {
      const primaryServer = dnsData?.servers?.[0]
      // Tri-state: true = leaking (warning), false = no leak (success),
      // null/undefined = indeterminate (neutral grey).
      const hasLeak = dnsData?.hasLeak
      const leakState =
        hasLeak === true ? 'warn' : hasLeak === false ? 'ok' : 'unknown'

      mainElement = (
        <Box sx={{ height: '100%', display: 'flex', flexDirection: 'column' }}>
          {error && (
            <Alert
              severity="error"
              sx={{
                mb: 0.75,
                py: 0,
                px: 1,
                alignItems: 'center',
                '& .MuiAlert-message': {
                  py: 0.5,
                  overflow: 'hidden',
                  textOverflow: 'ellipsis',
                },
              }}
              action={
                <Button
                  color="inherit"
                  size="small"
                  onClick={() => mutate()}
                  disabled={isFetching}
                >
                  {t('shared.actions.retry')}
                </Button>
              }
            >
              <Typography variant="caption" noWrap>
                {error instanceof Error
                  ? error.message
                  : t('home.components.dnsLeak.errors.load')}
              </Typography>
            </Alert>
          )}
          <Box
            sx={{
              display: 'flex',
              alignItems: 'center',
              justifyContent: 'space-between',
              mb: 1,
            }}
          >
            <Chip
              icon={
                leakState === 'ok' ? (
                  <GppGoodOutlined fontSize="small" />
                ) : (
                  <GppMaybeOutlined fontSize="small" />
                )
              }
              label={
                leakState === 'warn'
                  ? t('home.components.dnsLeak.status.leaking')
                  : leakState === 'ok'
                    ? t('home.components.dnsLeak.status.safe')
                    : t('home.components.dnsLeak.status.unknown')
              }
              color={
                leakState === 'warn'
                  ? 'warning'
                  : leakState === 'ok'
                    ? 'success'
                    : 'default'
              }
              size="small"
              sx={{ fontWeight: 'medium', height: 26 }}
            />
            <Typography variant="caption" color="text.secondary">
              {`${t('home.components.dnsLeak.labels.serversCount')}: ${dnsData?.servers?.length ?? 0}`}
            </Typography>
          </Box>

          <Box
            sx={{
              display: 'flex',
              flexDirection: 'row',
              flex: 1,
              overflow: 'hidden',
            }}
          >
            <Box sx={{ width: '45%', overflow: 'hidden' }}>
              <Box
                sx={{
                  display: 'flex',
                  alignItems: 'center',
                  mb: 1,
                  overflow: 'hidden',
                }}
              >
                <Box
                  component="span"
                  sx={{
                    fontSize: '1.5rem',
                    mr: 1,
                    display: 'inline-block',
                    width: 28,
                    textAlign: 'center',
                    flexShrink: 0,
                    fontFamily:
                      getSystem() === 'windows'
                        ? '"twemoji mozilla", sans-serif'
                        : 'sans-serif',
                  }}
                >
                  {getCountryFlag(primaryServer?.country)}
                </Box>
                <Typography
                  variant="subtitle1"
                  sx={{
                    fontWeight: 'medium',
                    overflow: 'hidden',
                    textOverflow: 'ellipsis',
                    whiteSpace: 'nowrap',
                    maxWidth: '100%',
                  }}
                >
                  {primaryServer?.country_name ||
                    primaryServer?.country?.toUpperCase() ||
                    (dnsData?.servers?.length === 0
                      ? t('home.components.dnsLeak.labels.noServers')
                      : 'N/A')}
                </Typography>
              </Box>

              <Box sx={{ display: 'flex', alignItems: 'center', mb: 1 }}>
                <Typography
                  variant="body2"
                  color="text.secondary"
                  sx={{ flexShrink: 0 }}
                >
                  DNS:
                </Typography>
                <Box
                  sx={{
                    display: 'flex',
                    alignItems: 'center',
                    ml: 1,
                    overflow: 'hidden',
                    maxWidth: 'calc(100% - 30px)',
                  }}
                >
                  <Typography
                    variant="body2"
                    sx={{
                      fontFamily: 'monospace',
                      fontSize: '0.75rem',
                      overflow: 'hidden',
                      textOverflow: 'ellipsis',
                      wordBreak: 'break-all',
                    }}
                  >
                    {primaryServer?.ip
                      ? showIp
                        ? primaryServer.ip
                        : '••••••••••'
                      : 'N/A'}
                  </Typography>
                  {primaryServer?.ip && (
                    <IconButton
                      size="small"
                      aria-label={
                        showIp
                          ? t('home.components.ipInfo.detailModal.hideIp')
                          : t('home.components.ipInfo.detailModal.showIp')
                      }
                      onClick={toggleShowIp}
                    >
                      {showIp ? (
                        <VisibilityOffOutlined fontSize="small" />
                      ) : (
                        <VisibilityOutlined fontSize="small" />
                      )}
                    </IconButton>
                  )}
                </Box>
              </Box>

              <InfoItem
                label="ASN"
                value={primaryServer?.asn ? `${primaryServer.asn}` : 'N/A'}
              />
            </Box>

            <Box sx={{ width: '55%', overflow: 'auto' }}>
              <InfoItem
                label={t('home.components.dnsLeak.labels.isp')}
                value={primaryServer?.org || 'N/A'}
              />
              <InfoItem
                label={t('home.components.dnsLeak.labels.location')}
                value={
                  primaryServer?.country_name || primaryServer?.country || 'N/A'
                }
              />
              <InfoItem
                label={t('home.components.dnsLeak.labels.conclusion')}
                value={
                  leakState === 'warn'
                    ? t('home.components.dnsLeak.status.leaking')
                    : leakState === 'ok'
                      ? t('home.components.dnsLeak.status.safe')
                      : t('home.components.dnsLeak.status.unknown')
                }
              />
            </Box>
          </Box>

          <Box
            sx={{
              mt: 'auto',
              pt: 0.5,
              borderTop: 1,
              borderColor: 'divider',
              display: 'flex',
              justifyContent: 'space-between',
              alignItems: 'center',
              opacity: 0.7,
              fontSize: '0.7rem',
            }}
          >
            <FormControlLabel
              sx={{ m: 0 }}
              control={
                <Switch
                  size="small"
                  checked={autoRefresh}
                  onChange={(_, checked) => setAutoRefresh(checked)}
                />
              }
              label={
                <Typography variant="caption">
                  {t('home.components.dnsLeak.labels.autoRefresh')}
                  {autoRefresh &&
                    (countdown.type === 'countdown'
                      ? `: ${countdown.remainingSeconds}s`
                      : '...')}
                </Typography>
              }
            />
            <Typography
              variant="caption"
              sx={{
                textOverflow: 'ellipsis',
                overflow: 'hidden',
                whiteSpace: 'nowrap',
                fontWeight: 'medium',
                color:
                  leakState === 'warn'
                    ? 'warning.main'
                    : leakState === 'ok'
                      ? 'success.main'
                      : 'text.secondary',
              }}
            >
              {leakState === 'warn'
                ? t('home.components.dnsLeak.status.leaking')
                : leakState === 'ok'
                  ? t('home.components.dnsLeak.status.safe')
                  : t('home.components.dnsLeak.status.unknown')}
            </Typography>
          </Box>
        </Box>
      )
      break
    }
  }

  return (
    <DnsLeakCardContainer ref={containerRef} hasLeak={dnsData?.hasLeak}>
      {mainElement}
    </DnsLeakCardContainer>
  )
}

function useDnsLeakInfo(autoRefresh = false) {
  return useQuery({
    queryKey: [DNS_LEAK_CACHE_KEY],
    queryFn: getDnsLeakInfo,
    staleTime: Infinity,
    revalidateOnMount: autoRefresh,
    revalidateIfStale: autoRefresh,
    refetchOnWindowFocus: false,
    refetchOnReconnect: false,
    retry: 1,
    retryDelay: 30_000,
  })
}
