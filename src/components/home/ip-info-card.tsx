import {
  LocationOnOutlined,
  OpenInFullOutlined,
  RefreshOutlined,
  ShieldOutlined,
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
  Tooltip,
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

import { getIpInfo } from '@/services/api'
import type { IpUsageType, RiskLevel } from '@/services/bindings'
import {
  IP_RISK_PREFS_EVENT,
  acknowledgeIpPrivacy,
  computeRemainingSeconds,
  getBackoffDelaySeconds,
  hasIpPrivacyAck,
  setIpRiskEnabled,
} from '@/services/ip-risk'
import { useQuery } from '@/services/query-client'
import getSystem from '@/utils/get-system'

import { EnhancedCard } from './enhanced-card'
import { IpDetailModal } from './ip-detail-modal'

const IP_REFRESH_SECONDS = 300
const COUNTDOWN_TICK_INTERVAL = 5_000
const IP_INFO_CACHE_KEY = 'cv_ip_info_cache'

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
        {value || t('home.components.ipInfo.labels.unknown')}
      </Typography>
    </Box>
  )
})

const getRiskLevelText = (level: RiskLevel, t: (key: string) => string) => {
  switch (level) {
    case 'low':
      return t('home.components.ipInfo.labels.riskLevelLow')
    case 'medium':
      return t('home.components.ipInfo.labels.riskLevelMedium')
    case 'high':
      return t('home.components.ipInfo.labels.riskLevelHigh')
    case 'critical':
      return t('home.components.ipInfo.labels.riskLevelCritical')
    default:
      return t('home.components.ipInfo.labels.unknown')
  }
}

const getRiskLevelChipColor = (
  level: RiskLevel,
): 'success' | 'warning' | 'error' | 'default' => {
  switch (level) {
    case 'low':
      return 'success'
    case 'medium':
      return 'warning'
    case 'high':
    case 'critical':
      return 'error'
    default:
      return 'default'
  }
}

const getIpTypeText = (type: IpUsageType, t: (key: string) => string) => {
  switch (type) {
    case 'datacenter':
      return t('home.components.ipInfo.labels.typeDatacenter')
    case 'residential':
      return t('home.components.ipInfo.labels.typeResidential')
    case 'mobile':
      return t('home.components.ipInfo.labels.typeMobile')
    case 'business':
      return t('home.components.ipInfo.labels.typeBusiness')
    case 'education':
      return t('home.components.ipInfo.labels.typeEducation')
    case 'government':
      return t('home.components.ipInfo.labels.typeGovernment')
    default:
      return t('home.components.ipInfo.labels.unknown')
  }
}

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

interface IPInfoCardContainerProps extends React.PropsWithChildren {
  onOpenDetail?: () => void
  /** Disables the refresh action until IP privacy consent is given. */
  refreshDisabled?: boolean
}

const IPInfoCardContainer = forwardRef<HTMLElement, IPInfoCardContainerProps>(
  ({ children, onOpenDetail, refreshDisabled = false }, ref) => {
    const { t } = useTranslation()
    const { refetch: mutate } = useIPInfo()

    return (
      <EnhancedCard
        title={t('home.components.ipInfo.title')}
        icon={<LocationOnOutlined />}
        iconColor="info"
        ref={ref}
        action={
          <Box sx={{ display: 'flex', alignItems: 'center', gap: 0.5 }}>
            <Tooltip
              title={t('home.components.ipInfo.detailModal.openTooltip')}
            >
              <IconButton
                size="small"
                aria-label={t('home.components.ipInfo.detailModal.openTooltip')}
                onClick={onOpenDetail}
              >
                <OpenInFullOutlined fontSize="small" />
              </IconButton>
            </Tooltip>
            <IconButton
              size="small"
              aria-label={t('shared.actions.refresh')}
              onClick={() => mutate()}
              disabled={refreshDisabled}
            >
              <RefreshOutlined fontSize="small" />
            </IconButton>
          </Box>
        }
      >
        {children}
      </EnhancedCard>
    )
  },
)

export const IpInfoCard = () => {
  const { t } = useTranslation()
  const [showIp, setShowIp] = useState(false)
  const [detailOpen, setDetailOpen] = useState(false)
  const [autoRefresh, setAutoRefresh] = useLocalStorage(
    'ip-info-auto-refresh',
    false,
  )
  // One-time IP privacy acknowledgement; no external egress probes may run
  // until the user clicks one of the consent buttons below.
  const [privacyAcked, setPrivacyAcked] = useState(hasIpPrivacyAck)
  const appWindow = useMemo(() => getCurrentWebviewWindow(), [])

  // Keep the consent state in sync with preference changes made elsewhere
  // (e.g. the Settings page or the IP Detail modal).
  useEffect(() => {
    const onPrefsChange = () => setPrivacyAcked(hasIpPrivacyAck())
    window.addEventListener(IP_RISK_PREFS_EVENT, onPrefsChange)
    return () => window.removeEventListener(IP_RISK_PREFS_EVENT, onPrefsChange)
  }, [])

  // Once intersected, the card stays eligible for refresh until unmount.
  const [containerRef, hasIntersected, _resetIntersected] = useIntersection({
    rootMargin: '0px',
  })

  const [countdown, setCountdown] = useState<CountDownState>({
    type: 'countdown',
    remainingSeconds: IP_REFRESH_SECONDS,
  })

  const {
    data: ipInfo,
    error,
    isLoading,
    isFetching,
    refetch: mutate,
  } = useIPInfo(autoRefresh, privacyAcked)

  // Consecutive auto-refresh failure count for exponential backoff.
  const failureCountRef = useRef(0)
  // Absolute timestamp (ms) of the next scheduled refresh; survives failed
  // ticks so backoff delays are not immediately overwritten by the next tick.
  const nextRefreshAtRef = useRef<number | null>(null)

  // Track successful fetches (manual or auto) to reschedule the next refresh.
  useEffect(() => {
    const ts = ipInfo?.lastFetchTs
    if (ts == null) return
    nextRefreshAtRef.current = ts + IP_REFRESH_SECONDS * 1000
    failureCountRef.current = 0
  }, [ipInfo?.lastFetchTs])

  const onCountdownTick = useEffectEvent(async () => {
    const now = Date.now()
    const ts = ipInfo?.lastFetchTs
    const targetTs =
      nextRefreshAtRef.current ?? (ts ? ts + IP_REFRESH_SECONDS * 1000 : null)
    if (targetTs === null) {
      return
    }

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
          nextRefreshAtRef.current = Date.now() + IP_REFRESH_SECONDS * 1000
          setCountdown({
            type: 'countdown',
            remainingSeconds: IP_REFRESH_SECONDS,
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
      } else {
        // Keep the expired state so the next eligible tick refreshes immediately.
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
    // No auto-refresh probes before the user acknowledges the privacy notice.
    if (!autoRefresh || !privacyAcked) {
      initialAutoTriggeredRef.current = false
      return
    }
    if (
      hasIntersected &&
      !ipInfo &&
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
  }, [
    autoRefresh,
    privacyAcked,
    hasIntersected,
    ipInfo,
    error,
    isFetching,
    mutate,
  ])

  useEffect(() => {
    // The countdown only ticks once egress probes are consented.
    if (!autoRefresh || !privacyAcked) return

    let timer: number | null = null

    // Prefer DOM intersection state; Tauri visibility is unreliable on some platforms.
    if (hasIntersected) {
      console.debug(
        'IP info card has entered the viewport, starting the countdown interval.',
      )
      timer = window.setInterval(onCountdownTick, COUNTDOWN_TICK_INTERVAL)
    } else {
      console.debug(
        'IP info card has not yet entered the viewport, no counting down.',
      )
    }

    document.addEventListener('visibilitychange', onVisibilityChange)
    // Best-effort power saving; see https://github.com/tauri-apps/tauri/issues/10592.
    function onVisibilityChange() {
      if (document.hidden) {
        console.debug('Document hidden, pause the interval')
        if (timer != null) {
          clearInterval(timer)
          timer = null
        }
      } else if (hasIntersected) {
        console.debug('Document visible, resume the interval')
        if (timer == null) {
          timer = window.setInterval(onCountdownTick, COUNTDOWN_TICK_INTERVAL)
        }
      } else {
        console.debug(
          'Document visible, but IP info card has never entered the viewport, not even once, not starting the interval.',
        )
      }
    }

    return () => {
      if (timer != null) clearInterval(timer)
      document.removeEventListener('visibilitychange', onVisibilityChange)
    }
  }, [autoRefresh, privacyAcked, hasIntersected])

  const toggleShowIp = useCallback(() => {
    setShowIp((prev) => !prev)
  }, [])

  // Consent handlers: persist the chosen risk-scoring mode, acknowledge the
  // one-time privacy notice, then trigger the first egress probe.
  const handlePrivacyConsent = useCallback(
    (withRiskScoring: boolean) => {
      setIpRiskEnabled(withRiskScoring)
      acknowledgeIpPrivacy()
      setPrivacyAcked(true)
      void mutate()
    },
    [mutate],
  )

  let mainElement: React.ReactElement

  switch (true) {
    case isLoading || (isFetching && !ipInfo):
      mainElement = (
        <Box sx={{ display: 'flex', flexDirection: 'column', gap: 1 }}>
          <Skeleton variant="text" width="60%" height={30} />
          <Skeleton variant="text" width="80%" height={24} />
          <Skeleton variant="text" width="70%" height={24} />
          <Skeleton variant="text" width="50%" height={24} />
        </Box>
      )
      break
    case !!error && !ipInfo:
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
                : typeof error === 'string' && error
                  ? error
                  : t('home.components.ipInfo.errors.load')}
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
                  {t('home.components.ipInfo.labels.autoRefresh')}
                </Typography>
              }
            />
          </Box>
        </Box>
      )
      break
    case !privacyAcked:
      // Initial state: no external egress probes run until the user picks a
      // consent option below.
      mainElement = (
        <Box sx={{ height: '100%', display: 'flex', flexDirection: 'column' }}>
          <Box
            sx={{
              flex: 1,
              display: 'flex',
              flexDirection: 'column',
              justifyContent: 'center',
              gap: 1,
            }}
          >
            <Typography variant="subtitle2">
              {t('home.components.ipInfo.detailModal.privacyTitle')}
            </Typography>
            <Typography variant="body2" color="text.secondary">
              {t('home.components.ipInfo.detailModal.privacyDescription')}
            </Typography>
            <Typography variant="caption" color="text.secondary">
              {t('home.components.ipInfo.detailModal.privacyServices')}
            </Typography>
            <Box
              sx={{
                display: 'flex',
                gap: 1,
                mt: 1,
                flexWrap: 'wrap',
              }}
            >
              <Button
                variant="contained"
                size="small"
                onClick={() => handlePrivacyConsent(true)}
              >
                {t('home.components.ipInfo.detailModal.privacyEnable')}
              </Button>
              <Button
                variant="outlined"
                size="small"
                onClick={() => handlePrivacyConsent(false)}
              >
                {t('home.components.ipInfo.detailModal.privacyDisable')}
              </Button>
            </Box>
          </Box>
        </Box>
      )
      break
    case !ipInfo:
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
              startIcon={<RefreshOutlined fontSize="small" />}
              onClick={() => mutate()}
              disabled={isFetching}
            >
              {t('home.components.ipInfo.detailModal.startDetect')}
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
                  {t('home.components.ipInfo.labels.autoRefresh')}
                </Typography>
              }
            />
          </Box>
        </Box>
      )
      break
    default: // Normal render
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
                  : typeof error === 'string' && error
                    ? error
                    : t('home.components.ipInfo.errors.load')}
              </Typography>
            </Alert>
          )}
          <Box
            sx={{
              display: 'flex',
              flexDirection: 'row',
              flex: 1,
              overflow: 'hidden',
            }}
          >
            <Box sx={{ width: '40%', overflow: 'hidden' }}>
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
                  {getCountryFlag(ipInfo?.country_code)}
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
                  {ipInfo?.country ||
                    t('home.components.ipInfo.labels.unknown')}
                </Typography>
              </Box>

              <Box sx={{ display: 'flex', alignItems: 'center', mb: 1 }}>
                <Typography
                  variant="body2"
                  color="text.secondary"
                  sx={{ flexShrink: 0 }}
                >
                  {t('home.components.ipInfo.labels.ip')}:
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
                    {showIp ? ipInfo?.ip : '••••••••••'}
                  </Typography>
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
                </Box>
              </Box>

              <InfoItem
                label={t('home.components.ipInfo.labels.asn')}
                value={ipInfo?.asn || 'N/A'}
              />
            </Box>

            <Box sx={{ width: '60%', overflow: 'auto' }}>
              <InfoItem
                label={t('home.components.ipInfo.labels.isp')}
                value={ipInfo?.organization}
              />
              <InfoItem
                label={t('home.components.ipInfo.labels.timezone')}
                value={ipInfo?.timezone}
              />
            </Box>
          </Box>

          {/* Native multi-source risk report; never fabricated from heuristics. */}
          {ipInfo?.riskReport && (
            <Box
              sx={{
                my: 1,
                px: 1,
                py: 0.6,
                borderRadius: 1.5,
                display: 'flex',
                alignItems: 'center',
                justifyContent: 'space-between',
                flexWrap: 'wrap',
                gap: 0.75,
                backgroundColor: (theme) =>
                  theme.palette.mode === 'dark'
                    ? 'rgba(255, 255, 255, 0.04)'
                    : 'rgba(0, 0, 0, 0.03)',
                border: 1,
                borderColor: 'divider',
              }}
            >
              <Box sx={{ display: 'flex', alignItems: 'center', gap: 0.6 }}>
                <ShieldOutlined
                  sx={{
                    fontSize: 16,
                    color:
                      ipInfo.riskReport.headline_level === 'low'
                        ? 'success.main'
                        : ipInfo.riskReport.headline_level === 'medium'
                          ? 'warning.main'
                          : ipInfo.riskReport.headline_level === 'high' ||
                              ipInfo.riskReport.headline_level === 'critical'
                            ? 'error.main'
                            : 'text.secondary',
                  }}
                />
                <Chip
                  size="small"
                  label={getRiskLevelText(ipInfo.riskReport.headline_level, t)}
                  color={getRiskLevelChipColor(
                    ipInfo.riskReport.headline_level,
                  )}
                  variant="outlined"
                  sx={{
                    height: 20,
                    fontSize: '0.68rem',
                    fontWeight: 500,
                    '& .MuiChip-label': { px: 0.7 },
                  }}
                />
                <Tooltip
                  title={t('home.components.ipInfo.labels.riskSourcesTooltip')}
                >
                  <Chip
                    size="small"
                    variant="outlined"
                    label={`${ipInfo.riskReport.returned_count}/${ipInfo.riskReport.enabled_count}`}
                    sx={{
                      height: 20,
                      fontSize: '0.68rem',
                      '& .MuiChip-label': { px: 0.7 },
                    }}
                  />
                </Tooltip>
                {(ipInfo.riskReport.high_disagreement ||
                  ipInfo.riskReport.aggregator_unreachable) && (
                  <Chip
                    size="small"
                    color="warning"
                    variant="outlined"
                    label={
                      ipInfo.riskReport.high_disagreement
                        ? t('home.components.ipInfo.labels.highDisagreement')
                        : t(
                            'home.components.ipInfo.labels.aggregatorUnreachable',
                          )
                    }
                    sx={{
                      height: 20,
                      fontSize: '0.68rem',
                      '& .MuiChip-label': { px: 0.7 },
                    }}
                  />
                )}
              </Box>

              <Box sx={{ display: 'flex', alignItems: 'center', gap: 0.5 }}>
                {/* IP usage type chip; informational only, never alters the
                    headline risk level. */}
                {(() => {
                  const usageType = ipInfo.riskReport.sources
                    .map((s) => s.usage_type)
                    .find(
                      (u): u is IpUsageType => Boolean(u) && u !== 'unknown',
                    )
                  return usageType ? (
                    <Chip
                      size="small"
                      label={getIpTypeText(usageType, t)}
                      variant="filled"
                      sx={{
                        height: 20,
                        fontSize: '0.68rem',
                        backgroundColor: (theme) =>
                          theme.palette.mode === 'dark'
                            ? 'rgba(255, 255, 255, 0.08)'
                            : 'rgba(0, 0, 0, 0.06)',
                        '& .MuiChip-label': { px: 0.7 },
                      }}
                    />
                  ) : null
                })()}
              </Box>
            </Box>
          )}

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
                  {t('home.components.ipInfo.labels.autoRefresh')}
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
                maxWidth: '60%',
              }}
              title={[ipInfo?.country_code, ipInfo?.city]
                .filter(Boolean)
                .join(', ')}
            >
              {[ipInfo?.country_code, ipInfo?.city]
                .filter(Boolean)
                .join(', ') || 'N/A'}
            </Typography>
          </Box>
        </Box>
      )
  }

  return (
    <>
      <IPInfoCardContainer
        ref={containerRef}
        onOpenDetail={() => setDetailOpen(true)}
        refreshDisabled={!privacyAcked}
      >
        {mainElement}
      </IPInfoCardContainer>
      <IpDetailModal open={detailOpen} onClose={() => setDetailOpen(false)} />
    </>
  )
}

function useIPInfo(autoRefresh = false, enabled = true) {
  return useQuery({
    queryKey: [IP_INFO_CACHE_KEY],
    queryFn: () => getIpInfo(),
    enabled,
    staleTime: Infinity,
    revalidateOnMount: autoRefresh,
    revalidateIfStale: autoRefresh,
    refetchOnWindowFocus: false,
    refetchOnReconnect: false,
    retry: 1,
    retryDelay: 30_000,
  })
}
