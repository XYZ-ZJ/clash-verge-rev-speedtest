import type { RiskSourceId } from '@/services/bindings'

// Shared helpers for third-party IP risk queries. Risk scoring itself now
// lives in the Rust backend (feat/ip_risk.rs); this module only owns the
// privacy preferences, per-source toggles, and small UI formatting helpers.

// ---------------------------------------------------------------------------
// Auto-refresh backoff helpers (used by the IP info card countdown).
// ---------------------------------------------------------------------------

// Exponential backoff schedule (seconds) for failed auto-refresh attempts.
export const NEXT_BACKOFF_SECONDS = [30, 60, 120, 300] as const

// Returns the backoff delay for the given consecutive failure count
// (0-based): 30 -> 60 -> 120 -> 300, capped at the last entry.
export const getBackoffDelaySeconds = (failureCount: number): number => {
  const idx = Math.min(
    Math.max(0, Math.floor(failureCount)),
    NEXT_BACKOFF_SECONDS.length - 1,
  )
  return NEXT_BACKOFF_SECONDS[idx]
}

// Remaining whole seconds until the next scheduled refresh timestamp.
// Returns null when no refresh is scheduled; never returns a negative value.
export const computeRemainingSeconds = (
  nextRefreshAtMs: number | null,
  nowMs = Date.now(),
): number | null => {
  if (nextRefreshAtMs === null) return null
  return Math.max(0, Math.ceil((nextRefreshAtMs - nowMs) / 1000))
}

// ---------------------------------------------------------------------------
// Risk source lineup and labels.
// ---------------------------------------------------------------------------

// Default aggregator lineup; DB-IP joins only when a BYOK key is configured.
export const DEFAULT_RISK_SOURCES: RiskSourceId[] = [
  'ip2location',
  'scamalytics',
  'ipapi',
  'abuseipdb',
]

// All known sources, including the BYOK-only DB-IP source.
export const ALL_RISK_SOURCES: RiskSourceId[] = [
  ...DEFAULT_RISK_SOURCES,
  'dbip',
]

// Display labels for each risk source (brand names, never translated).
export const RISK_SOURCE_LABELS: Record<RiskSourceId, string> = {
  ip2location: 'IP2Location',
  scamalytics: 'Scamalytics',
  ipapi: 'ipapi',
  abuseipdb: 'AbuseIPDB',
  dbip: 'DB-IP',
}

// Renders one risk-factor matrix cell: true -> check, false -> cross,
// null/undefined (source does not report the field) -> em dash.
export const formatRiskFactorFlag = (
  val: boolean | null | undefined,
): '✓' | '✗' | '—' => (val === true ? '✓' : val === false ? '✗' : '—')

// ---------------------------------------------------------------------------
// Privacy preferences (persisted in localStorage) with a lightweight
// subscriber/CustomEvent helper so Settings and Home stay in sync.
// ---------------------------------------------------------------------------

export const IP_RISK_ENABLED_KEY = 'cv_ip_risk_enabled'
export const IP_PRIVACY_ACK_KEY = 'cv_ip_privacy_ack'
export const IP_RISK_DISABLED_SOURCES_KEY = 'cv_ip_risk_disabled_sources'
export const IP_RISK_PREFS_EVENT = 'cv-ip-risk-prefs-change'

const notifyPrefsChange = () => {
  if (typeof window !== 'undefined') {
    window.dispatchEvent(new CustomEvent(IP_RISK_PREFS_EVENT))
  }
}

// In-memory fallbacks for environments without localStorage (e.g. Vitest's
// Node test environment) so preference behavior is identical everywhere.
let memoryIpRiskEnabled = true
let memoryIpPrivacyAck = false
let memoryDisabledSources = new Set<RiskSourceId>()

// Master toggle for third-party IP risk queries; defaults to enabled.
export const isIpRiskEnabled = (): boolean => {
  if (typeof localStorage === 'undefined') return memoryIpRiskEnabled
  return localStorage.getItem(IP_RISK_ENABLED_KEY) !== 'false'
}

export const setIpRiskEnabled = (enabled: boolean) => {
  if (typeof localStorage === 'undefined') {
    memoryIpRiskEnabled = enabled
  } else {
    localStorage.setItem(IP_RISK_ENABLED_KEY, String(enabled))
  }
  notifyPrefsChange()
}

// One-time privacy notice acknowledgement; defaults to not acknowledged.
export const hasIpPrivacyAck = (): boolean => {
  if (typeof localStorage === 'undefined') return memoryIpPrivacyAck
  return localStorage.getItem(IP_PRIVACY_ACK_KEY) === 'true'
}

export const acknowledgeIpPrivacy = () => {
  if (typeof localStorage === 'undefined') {
    memoryIpPrivacyAck = true
  } else {
    localStorage.setItem(IP_PRIVACY_ACK_KEY, 'true')
  }
  notifyPrefsChange()
}

// Whether third-party IP risk-scoring requests may be sent at all.
export const shouldQueryThirdPartyRisk = (): boolean =>
  isIpRiskEnabled() && hasIpPrivacyAck()

// ---------------------------------------------------------------------------
// Per-source toggles. Disabled sources are stored as a JSON array; the
// in-memory fallback keeps behavior identical without localStorage.
// ---------------------------------------------------------------------------

const readDisabledSources = (): Set<RiskSourceId> => {
  if (typeof localStorage === 'undefined') return memoryDisabledSources
  try {
    const raw = localStorage.getItem(IP_RISK_DISABLED_SOURCES_KEY)
    if (!raw) return new Set()
    const parsed: unknown = JSON.parse(raw)
    if (!Array.isArray(parsed)) return new Set()
    return new Set(
      parsed.filter(
        (id): id is RiskSourceId =>
          typeof id === 'string' && (ALL_RISK_SOURCES as string[]).includes(id),
      ),
    )
  } catch {
    return new Set()
  }
}

const writeDisabledSources = (disabled: Set<RiskSourceId>) => {
  if (typeof localStorage === 'undefined') {
    memoryDisabledSources = disabled
  } else {
    localStorage.setItem(
      IP_RISK_DISABLED_SOURCES_KEY,
      JSON.stringify([...disabled]),
    )
  }
}

// Whether a single risk source is enabled by the user's per-source toggle.
export const isRiskSourceEnabled = (id: RiskSourceId): boolean =>
  !readDisabledSources().has(id)

export const setRiskSourceEnabled = (id: RiskSourceId, enabled: boolean) => {
  const disabled = readDisabledSources()
  if (enabled) {
    disabled.delete(id)
  } else {
    disabled.add(id)
  }
  writeDisabledSources(disabled)
  notifyPrefsChange()
}

// Resolves the effective source lineup for a backend query. DB-IP is only
// included when a BYOK key is configured AND the source toggle is enabled.
export const getEnabledRiskSources = (
  configuredSources?: Set<RiskSourceId>,
): RiskSourceId[] =>
  ALL_RISK_SOURCES.filter((id) =>
    id === 'dbip'
      ? Boolean(configuredSources?.has('dbip')) && isRiskSourceEnabled('dbip')
      : isRiskSourceEnabled(id),
  )

// Test helper: reset all in-memory preference fallbacks so each test starts
// from a clean slate.
export const resetIpRiskState = () => {
  memoryIpRiskEnabled = true
  memoryIpPrivacyAck = false
  memoryDisabledSources = new Set()
}
