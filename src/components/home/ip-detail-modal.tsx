import {
  CancelRounded,
  CheckCircleRounded,
  CloseOutlined,
  HelpOutlineRounded,
  LanguageOutlined,
  RefreshOutlined,
  ShieldOutlined,
  VisibilityOffOutlined,
  VisibilityOutlined,
  WarningAmberRounded,
} from '@mui/icons-material'
import {
  Box,
  Button,
  Chip,
  CircularProgress,
  Dialog,
  DialogContent,
  DialogTitle,
  IconButton,
  Skeleton,
  Tooltip,
  type Theme,
  Typography,
} from '@mui/material'
import { memo, useCallback, useEffect, useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { useNavigate } from 'react-router'

import type {
  IpRiskReport,
  IpRiskSourceResult,
  RiskFlags,
  RiskLevel,
  UnlockItem,
  UnlockState,
} from '@/services/bindings'
import {
  type EgressItem,
  type EgressReport,
  type FindingItem,
  queryIpRiskReport,
  runFullEgressDetection,
} from '@/services/egress'
import {
  RISK_SOURCE_LABELS,
  acknowledgeIpPrivacy,
  formatRiskFactorFlag,
  hasIpPrivacyAck,
  setIpRiskEnabled,
  shouldQueryThirdPartyRisk,
} from '@/services/ip-risk'
import getSystem from '@/utils/get-system'

interface Props {
  open: boolean
  onClose: () => void
}

const getCountryFlag = (countryCode: string | undefined) => {
  if (!countryCode) return ''
  const codePoints = countryCode
    .toUpperCase()
    .split('')
    .map((char) => 127397 + char.charCodeAt(0))
  return String.fromCodePoint(...codePoints)
}

// Maps a native risk level to its display text key and chip color.
const getRiskLevelText = (
  level: RiskLevel,
  t: (key: string) => string,
): string => {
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

// Returns true when at least one of the six boolean risk factors is
// reported (i.e. not null/undefined). Used to hide the 6-factor matrix
// entirely when no source returns any factor flag.
const hasAnyRiskFlag = (flags: RiskFlags | null | undefined): boolean =>
  Boolean(
    flags &&
      [
        flags.proxy,
        flags.vpn,
        flags.tor,
        flags.datacenter,
        flags.abuser,
        flags.robot,
      ].some((flag) => flag !== null && flag !== undefined),
  )

const UNLOCK_RESULTS_STORAGE_KEY = 'clash_verge_unlock_results'

const KEY_AI_SERVICES = ['ChatGPT', 'Claude', 'Gemini']
const KEY_MEDIA_SERVICES = [
  'Netflix',
  'Disney+',
  'YouTube Premium',
  'TikTok',
  'Spotify',
  'Reddit',
]

const getUnlockStateChipColor = (
  state: UnlockState,
): 'success' | 'warning' | 'error' | 'default' => {
  switch (state) {
    case 'unlocked':
      return 'success'
    case 'ipv4_only':
    case 'restricted':
      return 'warning'
    case 'blocked':
    case 'failed':
      return 'error'
    default:
      return 'default'
  }
}

// Compact unlock overview card: reads cached unlock results from
// localStorage and links to the full unlock page.
const UnlockOverviewCard = memo(({ onClose }: { onClose: () => void }) => {
  const { t } = useTranslation()
  const navigate = useNavigate()
  const [items] = useState<UnlockItem[]>(() => {
    try {
      const raw = localStorage.getItem(UNLOCK_RESULTS_STORAGE_KEY)
      return raw ? (JSON.parse(raw) as UnlockItem[]) : []
    } catch {
      return []
    }
  })

  const tested = items.filter((item) => item.state && item.state !== 'pending')
  const isUnlocked = (item: UnlockItem) =>
    item.state === 'unlocked' || item.state === 'ipv4_only'
  const countUnlocked = (list: UnlockItem[]) => list.filter(isUnlocked).length

  const aiItems = tested.filter((item) =>
    KEY_AI_SERVICES.some((name) => item.name === name),
  )
  const mediaItems = tested.filter(
    (item) =>
      KEY_MEDIA_SERVICES.some((name) => item.name === name) &&
      !KEY_AI_SERVICES.includes(item.name),
  )
  const keyServiceItems = [...aiItems, ...mediaItems]

  const handleViewDetails = () => {
    onClose()
    navigate('/unlock')
  }

  return (
    <Box
      sx={{
        p: 1.5,
        borderRadius: 2,
        border: 1,
        borderColor: 'divider',
        bgcolor: (theme: Theme) =>
          theme.palette.mode === 'dark'
            ? 'rgba(255, 255, 255, 0.02)'
            : 'rgba(0, 0, 0, 0.01)',
        display: 'flex',
        flexDirection: 'column',
        gap: 1,
        mb: 2,
      }}
    >
      <Box
        sx={{
          display: 'flex',
          alignItems: 'center',
          justifyContent: 'space-between',
        }}
      >
        <Typography
          variant="caption"
          sx={{
            fontWeight: 700,
            color: 'text.secondary',
            letterSpacing: 0.5,
          }}
        >
          {t('home.components.ipInfo.detailModal.unlockOverviewTitle')}
        </Typography>
        <Button
          size="small"
          onClick={handleViewDetails}
          sx={{
            p: 0,
            minWidth: 'auto',
            fontSize: '0.72rem',
            color: 'text.secondary',
            textTransform: 'none',
            '&:hover': {
              color: 'primary.main',
              bgcolor: 'transparent',
            },
          }}
        >
          {t('home.components.ipInfo.detailModal.unlockViewDetails')}
        </Button>
      </Box>

      {items.length === 0 ? (
        <Typography variant="body2" color="text.secondary">
          {t('home.components.ipInfo.detailModal.unlockNotTested')}
        </Typography>
      ) : (
        <>
          <Typography variant="body2" color="text.secondary">
            {t('home.components.ipInfo.detailModal.unlockAiSummary', {
              unlocked: countUnlocked(aiItems),
              total: aiItems.length,
            })}
          </Typography>
          <Typography variant="body2" color="text.secondary">
            {t('home.components.ipInfo.detailModal.unlockMediaSummary', {
              unlocked: countUnlocked(mediaItems),
              total: mediaItems.length,
            })}
          </Typography>
          {keyServiceItems.length > 0 && (
            <Box
              sx={{ display: 'flex', flexWrap: 'wrap', gap: 0.6 }}
              onClick={handleViewDetails}
            >
              {keyServiceItems.map((item) => (
                <Chip
                  key={item.name}
                  label={`${item.name} · ${item.state ?? 'unknown'}`}
                  size="small"
                  color={getUnlockStateChipColor(item.state ?? 'unknown')}
                  variant="outlined"
                  sx={{ height: 22, fontSize: '0.7rem' }}
                />
              ))}
            </Box>
          )}
        </>
      )}
    </Box>
  )
})

export const IpDetailModal = memo(({ open, onClose }: Props) => {
  const { t } = useTranslation()
  const [report, setReport] = useState<EgressReport | null>(null)
  const [loading, setLoading] = useState(false)
  const [detectFailed, setDetectFailed] = useState(false)
  const [hideIp, setHideIp] = useState(false)
  const [privacyAcked, setPrivacyAcked] = useState(hasIpPrivacyAck)
  // Native risk reports are queried independently per IP version; the v4 and
  // v6 exits are never merged into a single report.
  const [riskReports, setRiskReports] = useState<{
    v4: IpRiskReport | null
    v6: IpRiskReport | null
  }>({ v4: null, v6: null })
  const [riskLoading, setRiskLoading] = useState(false)
  const riskQueriedRef = useRef(false)
  const detectRequestIdRef = useRef(0)

  // Full live network probe (exits, routing, WebRTC, timezone). Gated on
  // the one-time privacy acknowledgement so no third-party egress probe
  // runs before the user confirms the privacy notice.
  const handleDetect = useCallback(async () => {
    if (!privacyAcked) return
    const reqId = ++detectRequestIdRef.current
    setLoading(true)
    setDetectFailed(false)
    try {
      const res = await runFullEgressDetection()
      if (detectRequestIdRef.current !== reqId) return
      setReport(res)
    } catch (err) {
      if (detectRequestIdRef.current !== reqId) return
      console.error('[IpDetailModal] egress detection failed:', err)
      setDetectFailed(true)
    } finally {
      if (detectRequestIdRef.current === reqId) {
        setLoading(false)
      }
    }
  }, [privacyAcked])

  // Queries native risk reports for the IPv4 and IPv6 exits separately.
  const handleRefreshRisk = useCallback(
    async (forceRefresh: boolean) => {
      if (!report) return
      const v4Exit =
        report.exits.find((e) => e.type === 'IPv4' && e.isProxy) ??
        report.exits.find((e) => e.type === 'IPv4')
      const v6Exit =
        report.exits.find((e) => e.type === 'IPv6' && e.isProxy) ??
        report.exits.find((e) => e.type === 'IPv6')
      if (!v4Exit && !v6Exit) return
      setRiskLoading(true)
      try {
        const [v4, v6] = await Promise.all([
          v4Exit
            ? queryIpRiskReport(v4Exit.ip, forceRefresh)
            : Promise.resolve(null),
          v6Exit
            ? queryIpRiskReport(v6Exit.ip, forceRefresh)
            : Promise.resolve(null),
        ])
        setRiskReports({ v4, v6 })
      } catch (err) {
        console.error('[IpDetailModal] risk query failed:', err)
      } finally {
        setRiskLoading(false)
      }
    },
    [report],
  )

  // One-time privacy notice actions for third-party IP risk queries.
  const handleEnableRiskQuery = useCallback(() => {
    setIpRiskEnabled(true)
    acknowledgeIpPrivacy()
    setPrivacyAcked(true)
    riskQueriedRef.current = false
  }, [])

  const handleDisableRiskQuery = useCallback(() => {
    setIpRiskEnabled(false)
    acknowledgeIpPrivacy()
    setPrivacyAcked(true)
  }, [])

  // 弹窗打开且未有数据时，自动触发首次真实探测（需先确认隐私提示）
  useEffect(() => {
    if (open && privacyAcked && !report && !loading && !detectFailed) {
      handleDetect()
    }
  }, [open, privacyAcked, report, loading, detectFailed, handleDetect])

  // After the exits are known, auto-query native risk scores per IP version
  // (only when third-party risk queries are allowed).
  useEffect(() => {
    if (
      open &&
      report &&
      !loading &&
      !riskLoading &&
      !riskQueriedRef.current &&
      shouldQueryThirdPartyRisk()
    ) {
      riskQueriedRef.current = true
      void handleRefreshRisk(false)
    }
  }, [open, report, loading, riskLoading, handleRefreshRisk])

  return (
    <Dialog
      open={open}
      onClose={onClose}
      maxWidth="md"
      fullWidth
      slotProps={{
        paper: {
          sx: {
            borderRadius: 3,
            backgroundImage: 'none',
            boxShadow: (theme: Theme) =>
              theme.palette.mode === 'dark'
                ? '0 12px 40px rgba(0, 0, 0, 0.6)'
                : '0 12px 40px rgba(0, 0, 0, 0.12)',
          },
        },
      }}
    >
      <DialogTitle
        sx={{
          py: 2,
          px: 3,
          display: 'flex',
          alignItems: 'center',
          justifyContent: 'space-between',
          borderBottom: 1,
          borderColor: 'divider',
        }}
      >
        <Box sx={{ display: 'flex', alignItems: 'center', gap: 1.2 }}>
          <LanguageOutlined sx={{ color: 'primary.main', fontSize: 24 }} />
          <Typography
            variant="h6"
            sx={{ fontWeight: 600, fontSize: '1.05rem' }}
          >
            {t('home.components.ipInfo.detailModal.title')}
          </Typography>
          {report?.timestamp && !loading && (
            <Box
              sx={{
                display: { xs: 'none', sm: 'flex' },
                alignItems: 'center',
                gap: 1,
                ml: 1,
              }}
            >
              <Typography variant="caption" color="text.secondary">
                {t('home.components.ipInfo.detailModal.lastCheck')}:{' '}
                {new Date(report.timestamp).toLocaleTimeString()}
              </Typography>
            </Box>
          )}
        </Box>

        <Box sx={{ display: 'flex', alignItems: 'center', gap: 1 }}>
          <Button
            size="small"
            variant="outlined"
            onClick={handleDetect}
            disabled={loading || !privacyAcked}
            startIcon={
              loading ? (
                <CircularProgress size={14} color="inherit" />
              ) : (
                <RefreshOutlined fontSize="small" />
              )
            }
            sx={{ textTransform: 'none', borderRadius: 1.5 }}
          >
            {loading
              ? t('home.components.ipInfo.detailModal.testing')
              : t('home.components.ipInfo.detailModal.refresh')}
          </Button>
          <IconButton
            size="small"
            aria-label={t('home.components.ipInfo.detailModal.close')}
            onClick={onClose}
            sx={{ color: 'text.secondary' }}
          >
            <CloseOutlined fontSize="small" />
          </IconButton>
        </Box>
      </DialogTitle>

      <DialogContent sx={{ p: { xs: 2, sm: 3 } }}>
        {/* One-time privacy notice for third-party IP risk queries. */}
        {!privacyAcked && (
          <Box
            sx={{
              mb: 3,
              p: 2,
              borderRadius: 2,
              border: 1,
              borderColor: 'divider',
              borderLeft: '4px solid',
              borderLeftColor: 'info.main',
              bgcolor: (theme: Theme) =>
                theme.palette.mode === 'dark'
                  ? 'rgba(255, 255, 255, 0.03)'
                  : 'rgba(0, 0, 0, 0.02)',
            }}
          >
            <Box sx={{ display: 'flex', alignItems: 'flex-start', gap: 1.5 }}>
              <ShieldOutlined
                sx={{ color: 'info.main', fontSize: 26, mt: 0.2 }}
              />
              <Box sx={{ flex: 1 }}>
                <Typography variant="subtitle1" sx={{ fontWeight: 700 }}>
                  {t('home.components.ipInfo.detailModal.privacyTitle')}
                </Typography>
                <Typography
                  variant="body2"
                  color="text.primary"
                  sx={{ mt: 0.5, lineHeight: 1.5 }}
                >
                  {t('home.components.ipInfo.detailModal.privacyDescription')}
                </Typography>
                <Typography
                  variant="caption"
                  color="text.secondary"
                  sx={{ display: 'block', mt: 0.5 }}
                >
                  {t('home.components.ipInfo.detailModal.privacyServices')}
                </Typography>
                <Box sx={{ display: 'flex', gap: 1, mt: 1.5 }}>
                  <Button
                    variant="contained"
                    size="small"
                    onClick={handleEnableRiskQuery}
                    sx={{ textTransform: 'none', borderRadius: 1.5 }}
                  >
                    {t('home.components.ipInfo.detailModal.privacyEnable')}
                  </Button>
                  <Button
                    variant="outlined"
                    size="small"
                    onClick={handleDisableRiskQuery}
                    sx={{
                      textTransform: 'none',
                      borderRadius: 1.5,
                      borderColor: 'divider',
                      color: 'text.primary',
                    }}
                  >
                    {t('home.components.ipInfo.detailModal.privacyDisable')}
                  </Button>
                </Box>
              </Box>
            </Box>
          </Box>
        )}

        {/* Routing overview module. */}
        <Box>
          <Box
            sx={{
              display: 'flex',
              alignItems: 'center',
              justifyContent: 'space-between',
              mb: 1.5,
              flexWrap: 'wrap',
              gap: 1,
            }}
          >
            <Box sx={{ display: 'flex', alignItems: 'center', gap: 1 }}>
              <Typography
                variant="subtitle1"
                sx={{ fontWeight: 700, fontSize: '0.98rem' }}
              >
                {report?.title ||
                  t('home.components.ipInfo.detailModal.splitTitle')}
              </Typography>
              {report?.isSplit && (
                <Chip
                  size="small"
                  label={t('home.components.ipInfo.detailModal.splitActive')}
                  color="success"
                  variant="outlined"
                  sx={{ height: 22, fontSize: '0.72rem', fontWeight: 600 }}
                />
              )}
            </Box>
          </Box>

          <Box
            sx={{
              display: 'flex',
              flexDirection: { xs: 'column', md: 'row' },
              gap: 2.5,
              opacity: loading ? 0.5 : 1,
              transition: 'opacity 0.25s ease-in-out',
            }}
          >
            {/* 左栏：你的出口 + 原生风控评分 */}
            <Box sx={{ flex: { xs: '1 1 100%', md: '0 0 44%' }, minWidth: 0 }}>
              <Box
                sx={{
                  display: 'flex',
                  alignItems: 'center',
                  justifyContent: 'space-between',
                  mb: 1,
                }}
              >
                <Box sx={{ display: 'flex', alignItems: 'center', gap: 0.8 }}>
                  <Typography
                    variant="caption"
                    sx={{
                      fontWeight: 700,
                      color: 'text.secondary',
                      letterSpacing: 0.5,
                    }}
                  >
                    {t('home.components.ipInfo.detailModal.exitsTitle')}
                  </Typography>
                  {loading && <CircularProgress size={12} color="inherit" />}
                </Box>
                <Button
                  size="small"
                  onClick={() => setHideIp(!hideIp)}
                  startIcon={
                    hideIp ? (
                      <VisibilityOutlined fontSize="inherit" />
                    ) : (
                      <VisibilityOffOutlined fontSize="inherit" />
                    )
                  }
                  sx={{
                    p: 0,
                    minWidth: 'auto',
                    fontSize: '0.72rem',
                    color: 'text.secondary',
                    textTransform: 'none',
                  }}
                >
                  {hideIp
                    ? t('home.components.ipInfo.detailModal.showIp')
                    : t('home.components.ipInfo.detailModal.hideIp')}
                </Button>
              </Box>

              <Box sx={{ display: 'flex', flexDirection: 'column', gap: 1.2 }}>
                {loading && !report ? (
                  EXIT_SKELETON_KEYS.map((key) => (
                    <Skeleton
                      key={key}
                      variant="rounded"
                      height={68}
                      sx={{ borderRadius: 2 }}
                    />
                  ))
                ) : report?.exits && report.exits.length > 0 ? (
                  report.exits.map((item) => (
                    <ExitCard key={item.id} item={item} hideIp={hideIp} />
                  ))
                ) : (
                  <Typography variant="body2" color="text.secondary">
                    {t('home.components.ipInfo.detailModal.noExits')}
                  </Typography>
                )}
              </Box>

              {/* 左下角：原生风控评分与因子矩阵（按 IP 版本分节，绝不合并） */}
              {(report || (loading && !report)) && (
                <Box sx={{ mt: 2 }}>
                  <Box
                    sx={{
                      display: 'flex',
                      alignItems: 'center',
                      justifyContent: 'space-between',
                      mb: 1,
                    }}
                  >
                    <Box
                      sx={{
                        display: 'flex',
                        alignItems: 'center',
                        gap: 0.8,
                        minWidth: 0,
                      }}
                    >
                      <Typography
                        variant="caption"
                        sx={{
                          fontWeight: 700,
                          color: 'text.secondary',
                          letterSpacing: 0.5,
                        }}
                      >
                        {t(
                          'home.components.ipInfo.detailModal.riskScoresTitle',
                        )}
                      </Typography>
                      {riskLoading && (
                        <CircularProgress size={12} color="inherit" />
                      )}
                    </Box>

                    <Button
                      size="small"
                      onClick={() => handleRefreshRisk(true)}
                      disabled={riskLoading || loading || !report}
                      startIcon={<RefreshOutlined fontSize="inherit" />}
                      sx={{
                        p: 0,
                        minWidth: 'auto',
                        fontSize: '0.72rem',
                        color: 'text.secondary',
                        textTransform: 'none',
                        '&:hover': {
                          color: 'primary.main',
                          bgcolor: 'transparent',
                        },
                      }}
                    >
                      {riskLoading
                        ? t(
                            'home.components.ipInfo.detailModal.purityRefreshing',
                          )
                        : t('home.components.ipInfo.detailModal.purityRefresh')}
                    </Button>
                  </Box>

                  {loading && !report ? (
                    <Skeleton
                      variant="rounded"
                      height={120}
                      sx={{ borderRadius: 2 }}
                    />
                  ) : (
                    <Box
                      sx={{
                        display: 'flex',
                        flexDirection: 'column',
                        gap: 1.5,
                      }}
                    >
                      <RiskReportSection
                        title={t(
                          'home.components.ipInfo.detailModal.riskIpv4Section',
                        )}
                        report={riskReports.v4}
                      />
                      {riskReports.v6 && (
                        <RiskReportSection
                          title={t(
                            'home.components.ipInfo.detailModal.riskIpv6Section',
                          )}
                          report={riskReports.v6}
                        />
                      )}
                    </Box>
                  )}
                </Box>
              )}
            </Box>

            {/* 右栏：检测结论 */}
            <Box sx={{ flex: { xs: '1 1 100%', md: '1 1 56%' }, minWidth: 0 }}>
              <UnlockOverviewCard onClose={onClose} />

              <Box sx={{ mb: 1 }}>
                <Box sx={{ display: 'flex', alignItems: 'center', gap: 0.8 }}>
                  <Typography
                    variant="caption"
                    sx={{
                      fontWeight: 700,
                      color: 'text.secondary',
                      letterSpacing: 0.5,
                    }}
                  >
                    {t('home.components.ipInfo.detailModal.findingsTitle')}
                  </Typography>
                  {loading && <CircularProgress size={12} color="inherit" />}
                </Box>
              </Box>

              <Box
                sx={{
                  p: 1.5,
                  borderRadius: 2,
                  border: 1,
                  borderColor: 'divider',
                  bgcolor: (theme: Theme) =>
                    theme.palette.mode === 'dark'
                      ? 'rgba(255, 255, 255, 0.02)'
                      : 'rgba(0, 0, 0, 0.01)',
                  display: 'flex',
                  flexDirection: 'column',
                  gap: 1.2,
                }}
              >
                {loading && !report ? (
                  FINDING_SKELETON_KEYS.map((key) => (
                    <Skeleton key={key} variant="text" height={32} />
                  ))
                ) : report?.findings && report.findings.length > 0 ? (
                  report.findings.map((item, idx) => (
                    <FindingRow
                      key={item.key}
                      item={item}
                      isLast={idx === report.findings.length - 1}
                    />
                  ))
                ) : (
                  <Typography variant="body2" color="text.secondary">
                    {t('home.components.ipInfo.detailModal.noFindings')}
                  </Typography>
                )}
              </Box>
            </Box>
          </Box>
        </Box>
      </DialogContent>
    </Dialog>
  )
})

const EXIT_SKELETON_KEYS = [
  'exit-skel-0',
  'exit-skel-1',
  'exit-skel-2',
] as const
const FINDING_SKELETON_KEYS = [
  'finding-skel-0',
  'finding-skel-1',
  'finding-skel-2',
  'finding-skel-3',
  'finding-skel-4',
] as const

interface ExitCardProps {
  item: EgressItem
  hideIp: boolean
}

const ExitCard = memo(({ item, hideIp }: ExitCardProps) => {
  return (
    <Box
      sx={{
        p: 1.2,
        borderRadius: 2,
        border: 1,
        borderColor: 'divider',
        bgcolor: (theme: Theme) =>
          theme.palette.mode === 'dark'
            ? 'rgba(255, 255, 255, 0.025)'
            : 'rgba(0, 0, 0, 0.015)',
        display: 'flex',
        alignItems: 'center',
        gap: 1.2,
      }}
    >
      <Box
        sx={{
          width: 32,
          height: 32,
          borderRadius: 1.5,
          border: 1,
          borderColor: item.isProxy ? 'primary.main' : 'success.main',
          color: item.isProxy ? 'primary.main' : 'success.main',
          bgcolor: (theme: Theme) =>
            item.isProxy
              ? theme.palette.mode === 'dark'
                ? 'rgba(25, 118, 210, 0.12)'
                : 'rgba(25, 118, 210, 0.08)'
              : theme.palette.mode === 'dark'
                ? 'rgba(46, 125, 50, 0.12)'
                : 'rgba(46, 125, 50, 0.08)',
          display: 'flex',
          alignItems: 'center',
          justifyContent: 'center',
          fontWeight: 700,
          fontSize: '0.85rem',
          flexShrink: 0,
        }}
      >
        {item.id}
      </Box>

      <Box sx={{ flex: 1, minWidth: 0 }}>
        <Box sx={{ display: 'flex', alignItems: 'center', gap: 0.5 }}>
          <Box
            component="span"
            sx={{
              fontSize: '1rem',
              display: 'inline-block',
              fontFamily:
                getSystem() === 'windows'
                  ? '"twemoji mozilla", sans-serif'
                  : 'sans-serif',
            }}
          >
            {getCountryFlag(item.countryCode)}
          </Box>
          <Typography
            variant="body2"
            sx={{
              fontWeight: 600,
              overflow: 'hidden',
              textOverflow: 'ellipsis',
              whiteSpace: 'nowrap',
            }}
          >
            {[item.city, item.country].filter(Boolean).join(', ') ||
              item.country}
          </Typography>
          <Typography
            variant="caption"
            color="text.secondary"
            sx={{
              overflow: 'hidden',
              textOverflow: 'ellipsis',
              whiteSpace: 'nowrap',
              flex: 1,
            }}
          >
            · {[item.isp, item.asn].filter(Boolean).join(' · ')}
          </Typography>
        </Box>

        <Box sx={{ display: 'flex', alignItems: 'center', gap: 0.8, mt: 0.2 }}>
          <Chip
            size="small"
            label={item.type}
            variant="outlined"
            sx={{
              height: 18,
              fontSize: '0.65rem',
              fontWeight: 600,
              '& .MuiChip-label': { px: 0.6 },
            }}
          />
          <Typography
            variant="caption"
            sx={{
              fontFamily: 'monospace',
              fontSize: '0.75rem',
              color: 'text.secondary',
              overflow: 'hidden',
              textOverflow: 'ellipsis',
              whiteSpace: 'nowrap',
            }}
          >
            {hideIp ? '••••••••••' : item.ip}
          </Typography>
        </Box>
      </Box>
    </Box>
  )
})

interface FindingRowProps {
  item: FindingItem
  isLast: boolean
}

// Map a tri-state finding to icon, color, and chip color.
// 'ok' -> green, 'warn' -> amber/red, 'unknown' -> grey (never green).
const getFindingVisuals = (item: FindingItem) => {
  if (item.state === 'ok') {
    return {
      icon: CheckCircleRounded,
      color: 'success.main',
      chipColor: 'success' as const,
      textColor: 'text.primary',
    }
  }
  if (item.state === 'warn') {
    const isError = item.severity === 'error'
    return {
      icon: isError ? CancelRounded : WarningAmberRounded,
      color: isError ? 'error.main' : 'warning.main',
      chipColor: isError ? ('error' as const) : ('warning' as const),
      textColor: 'text.primary',
    }
  }
  return {
    icon: HelpOutlineRounded,
    color: 'text.secondary',
    chipColor: 'default' as const,
    textColor: 'text.secondary',
  }
}

const FindingRow = memo(({ item, isLast }: FindingRowProps) => {
  const visuals = getFindingVisuals(item)
  const Icon = visuals.icon
  return (
    <Box
      sx={{
        display: 'flex',
        alignItems: 'flex-start',
        gap: 1,
        pb: isLast ? 0 : 1,
        borderBottom: isLast ? 0 : 1,
        borderColor: 'divider',
      }}
    >
      {/* Tri-state icon: green check, amber/red warning, or grey question. */}
      <Icon
        sx={{
          color: visuals.color,
          fontSize: 18,
          mt: 0.3,
          flexShrink: 0,
        }}
      />

      <Box sx={{ flex: 1, minWidth: 0 }}>
        <Box
          sx={{
            display: 'flex',
            alignItems: 'center',
            gap: 0.8,
            flexWrap: 'wrap',
          }}
        >
          <Typography
            variant="body2"
            sx={{
              fontWeight: 600,
              minWidth: 80,
              color: 'text.secondary',
              flexShrink: 0,
            }}
          >
            {item.label}
          </Typography>

          {item.badge && (
            <Chip
              size="small"
              label={item.badge}
              color={visuals.chipColor}
              variant="outlined"
              sx={{
                height: 20,
                fontSize: '0.68rem',
                fontWeight: 600,
                '& .MuiChip-label': { px: 0.6 },
              }}
            />
          )}

          <Typography
            variant="body2"
            sx={{
              fontWeight: 500,
              color: visuals.textColor,
              wordBreak: 'break-word',
              flex: 1,
            }}
          >
            {item.text}
          </Typography>
        </Box>

        {item.helpText && (
          <Typography
            variant="caption"
            sx={{
              display: 'block',
              mt: 0.4,
              color: 'text.secondary',
              fontSize: '0.72rem',
              lineHeight: 1.4,
            }}
          >
            {item.helpText}
          </Typography>
        )}
      </Box>
    </Box>
  )
})

interface RiskReportSectionProps {
  title: string
  report: IpRiskReport | null
}

// One stacked section per IP version: headline verdict, per-source native
// results, and the compact 6-factor matrix. Unconfigured/disabled sources
// never render because the backend only returns enabled sources.
const RiskReportSection = memo(({ title, report }: RiskReportSectionProps) => {
  const { t } = useTranslation()

  if (!report) {
    return (
      <Box
        sx={{
          p: 1.4,
          borderRadius: 2,
          border: 1,
          borderColor: 'divider',
          bgcolor: (theme: Theme) =>
            theme.palette.mode === 'dark'
              ? 'rgba(255, 255, 255, 0.02)'
              : 'rgba(0, 0, 0, 0.01)',
        }}
      >
        <Typography
          variant="caption"
          sx={{ fontWeight: 700, color: 'text.secondary' }}
        >
          {title}
        </Typography>
        <Typography
          variant="caption"
          color="text.secondary"
          sx={{ display: 'block', mt: 0.5 }}
        >
          {t('home.components.ipInfo.detailModal.riskUnavailable')}
        </Typography>
      </Box>
    )
  }

  return (
    <Box
      sx={{
        p: 1.4,
        borderRadius: 2,
        border: 1,
        borderColor: 'divider',
        bgcolor: (theme: Theme) =>
          theme.palette.mode === 'dark'
            ? 'rgba(255, 255, 255, 0.02)'
            : 'rgba(0, 0, 0, 0.01)',
        display: 'flex',
        flexDirection: 'column',
        gap: 1.2,
      }}
    >
      <Box sx={{ display: 'flex', alignItems: 'center', gap: 0.8 }}>
        <Typography
          variant="caption"
          sx={{ fontWeight: 700, color: 'text.secondary' }}
        >
          {title}
        </Typography>
        <Chip
          size="small"
          label={getRiskLevelText(report.headline_level, t)}
          color={getRiskLevelChipColor(report.headline_level)}
          variant="outlined"
          sx={{ height: 18, fontSize: '0.65rem', fontWeight: 700 }}
        />
        <Tooltip title={t('home.components.ipInfo.labels.riskSourcesTooltip')}>
          <Chip
            size="small"
            variant="outlined"
            label={`${report.returned_count}/${report.enabled_count}`}
            sx={{ height: 18, fontSize: '0.65rem', fontWeight: 700 }}
          />
        </Tooltip>
      </Box>

      {report.high_disagreement && (
        <Chip
          size="small"
          label={t('home.components.ipInfo.labels.highDisagreement')}
          color="warning"
          variant="outlined"
          sx={{ alignSelf: 'flex-start', height: 18, fontSize: '0.65rem' }}
        />
      )}
      {report.aggregator_unreachable && (
        <Typography
          variant="caption"
          color="text.secondary"
          sx={{ fontSize: '0.68rem' }}
        >
          {t('home.components.ipInfo.labels.aggregatorUnreachable')} ·{' '}
          {new Date(report.fetched_at_ms).toLocaleTimeString()}
        </Typography>
      )}

      {/* Per-source native results. */}
      <Box sx={{ display: 'flex', flexDirection: 'column', gap: 0.8 }}>
        {report.sources.map((source, idx) => (
          <RiskSourceRow
            key={source.source}
            source={source}
            isLast={idx === report.sources.length - 1}
          />
        ))}
      </Box>

      {/* Compact 6-factor matrix: sources x (proxy, vpn, tor, datacenter,
          abuser, robot); em dash when the source does not report a field.
          Omitted entirely when no successful source reports any factor
          flag, so an all-empty matrix never renders. */}
      {report.sources.some(
        (source) => source.status === 'ok' && hasAnyRiskFlag(source.flags),
      ) && (
        <Box>
          <Typography
            variant="caption"
            sx={{
              display: 'block',
              fontWeight: 700,
              color: 'text.secondary',
              fontSize: '0.68rem',
              mb: 0.6,
            }}
          >
            {t('home.components.ipInfo.detailModal.riskFactorMatrix')}
          </Typography>
          <Box
            sx={{
              display: 'grid',
              gridTemplateColumns: 'minmax(84px, auto) repeat(6, 1fr)',
              gap: 0.4,
              alignItems: 'center',
            }}
          >
            <Box />
            {[
              t('home.components.ipInfo.detailModal.factorProxy'),
              t('home.components.ipInfo.detailModal.factorVpn'),
              t('home.components.ipInfo.detailModal.factorTor'),
              t('home.components.ipInfo.detailModal.factorDatacenter'),
              t('home.components.ipInfo.detailModal.factorAbuser'),
              t('home.components.ipInfo.detailModal.factorRobot'),
            ].map((label) => (
              <Typography
                key={label}
                variant="caption"
                sx={{
                  fontSize: '0.62rem',
                  color: 'text.secondary',
                  textAlign: 'center',
                }}
              >
                {label}
              </Typography>
            ))}
            {report.sources.map((source) => (
              <RiskFactorMatrixRow key={source.source} source={source} />
            ))}
          </Box>
        </Box>
      )}
    </Box>
  )
})

interface RiskSourceRowProps {
  source: IpRiskSourceResult
  isLast: boolean
}

// One native source result: label, origin badge, native display (or the
// failure reason), and the level chip.
const RiskSourceRow = memo(({ source, isLast }: RiskSourceRowProps) => {
  const { t } = useTranslation()
  const nativeDisplay =
    source.native_display ??
    (source.status === 'ok'
      ? getRiskLevelText(source.level, t)
      : (source.detail ??
        (source.status === 'timeout'
          ? t('home.components.ipInfo.detailModal.riskStatusTimeout')
          : source.status === 'rate_limited'
            ? t('home.components.ipInfo.detailModal.purityRateLimited')
            : t('home.components.ipInfo.detailModal.riskStatusError'))))

  return (
    <Box
      sx={{
        display: 'flex',
        alignItems: 'center',
        gap: 0.8,
        pb: isLast ? 0 : 0.8,
        borderBottom: isLast ? 0 : 1,
        borderColor: 'divider',
        flexWrap: 'wrap',
      }}
    >
      <Typography
        variant="caption"
        sx={{ fontWeight: 600, fontSize: '0.72rem', minWidth: 84 }}
      >
        {RISK_SOURCE_LABELS[source.source]}
      </Typography>
      <Chip
        size="small"
        variant="outlined"
        label={
          source.origin === 'aggregator'
            ? t('home.components.ipInfo.detailModal.originAggregator')
            : t('home.components.ipInfo.detailModal.originOfficial')
        }
        sx={{ height: 16, fontSize: '0.6rem', '& .MuiChip-label': { px: 0.5 } }}
      />
      <Typography
        variant="caption"
        color="text.secondary"
        sx={{
          flex: 1,
          fontSize: '0.7rem',
          overflow: 'hidden',
          textOverflow: 'ellipsis',
          whiteSpace: 'nowrap',
        }}
        title={nativeDisplay}
      >
        {nativeDisplay}
      </Typography>
      <Chip
        size="small"
        label={getRiskLevelText(source.level, t)}
        color={getRiskLevelChipColor(source.level)}
        variant="outlined"
        sx={{ height: 16, fontSize: '0.6rem', fontWeight: 700 }}
      />
    </Box>
  )
})

interface RiskFactorMatrixRowProps {
  source: IpRiskSourceResult
}

const RiskFactorMatrixRow = memo(({ source }: RiskFactorMatrixRowProps) => {
  return (
    <>
      <Typography
        variant="caption"
        sx={{ fontSize: '0.66rem', fontWeight: 600 }}
      >
        {RISK_SOURCE_LABELS[source.source]}
      </Typography>
      {[
        ['proxy', source.flags.proxy],
        ['vpn', source.flags.vpn],
        ['tor', source.flags.tor],
        ['datacenter', source.flags.datacenter],
        ['abuser', source.flags.abuser],
        ['robot', source.flags.robot],
      ].map(([factor, flag]) => (
        <Typography
          key={factor as string}
          variant="caption"
          sx={{ fontSize: '0.7rem', textAlign: 'center' }}
        >
          {formatRiskFactorFlag(flag as boolean | null)}
        </Typography>
      ))}
    </>
  )
})
