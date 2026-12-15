import i18n from 'i18next'

import type {
  BackendEgressProbe,
  EgressEndpointInfo,
  IpRiskReport,
  RiskSourceId,
} from '@/services/bindings'
import {
  getIpRiskKeyStatus,
  probeEgressEndpoints,
  queryIpRisk,
} from '@/services/cmds'
import {
  getEnabledRiskSources,
  shouldQueryThirdPartyRisk,
} from '@/services/ip-risk'
import type { TranslationKey } from '@/types/generated/i18n-keys'

// Typed translation helper: keeps string literal keys (for i18n tooling)
// while satisfying the strict i18next type definitions.
const tr = (
  key: TranslationKey,
  opts?: Record<string, string | number>,
): string =>
  (i18n.t as unknown as (k: string, o?: Record<string, unknown>) => string)(
    key,
    opts,
  )

export interface EgressItem {
  id: string // D1, D2, P1, P2
  ip: string
  type: 'IPv4' | 'IPv6'
  isProxy: boolean
  country: string
  countryCode: string
  city: string
  isp: string
  asn: string
}

// Tri-state finding: 'ok' renders green, 'warn' renders amber/red,
// 'unknown' renders neutral grey (never green without evidence).
export type FindingState = 'ok' | 'warn' | 'unknown'

export interface FindingItem {
  key: string
  label: string
  state: FindingState
  severity?: 'warning' | 'error'
  badge?: string // e.g. "D1 China", "P1 Singapore"
  badgeColor?: 'success' | 'error' | 'warning' | 'info' | 'default'
  text: string
  helpText?: string
}

export interface EgressReport {
  isSplit: boolean
  title: string
  exits: EgressItem[]
  findings: FindingItem[]
  timestamp: number
}

// Common countries/regions where ChatGPT is typically available.
const AI_CHATGPT_COUNTRIES = new Set([
  'US',
  'SG',
  'JP',
  'TW',
  'HK',
  'GB',
  'DE',
  'FR',
  'KR',
  'CA',
  'AU',
  'NL',
  'SE',
  'NO',
  'CH',
  'IT',
  'ES',
  'BR',
  'IN',
  'NZ',
  'MY',
  'TH',
  'VN',
  'PH',
])

// Common countries/regions where Claude is typically available.
const AI_CLAUDE_COUNTRIES = new Set([
  'US',
  'CA',
  'GB',
  'FR',
  'DE',
  'IE',
  'NL',
  'SE',
  'NO',
  'CH',
  'IT',
  'ES',
  'JP',
  'SG',
  'KR',
  'AU',
  'NZ',
  'IN',
])

// Regions where AI services are restricted or unsupported.
const AI_RESTRICTED_COUNTRIES = new Set([
  'CN',
  'RU',
  'IR',
  'KP',
  'CU',
  'SY',
  'BY',
  'VE',
])

export const getUtcOffsetHours = (tz?: string): number | null => {
  try {
    if (!tz) return null
    const now = new Date()
    const str = now.toLocaleString('en-US', {
      timeZone: tz,
      timeZoneName: 'shortOffset',
    })
    const match = str.match(/GMT([+-]\d{1,2})(?::(\d{2}))?/)
    if (match) {
      const hours = parseInt(match[1], 10)
      const mins = match[2] ? parseInt(match[2], 10) : 0
      const sign = hours < 0 || match[1].startsWith('-') ? -1 : 1
      return hours + (sign * mins) / 60
    }
    if (/\b(?:GMT|UTC)\b/.test(str)) {
      return 0
    }
    return null
  } catch {
    return null
  }
}

const isValidIpv4Address = (candidate: string): boolean => {
  const octets = candidate.split('.')
  if (octets.length !== 4) return false
  return octets.every((part) => {
    if (!/^\d{1,3}$/.test(part)) return false
    const num = Number(part)
    return num >= 0 && num <= 255
  })
}

const isValidIpAddress = (candidate: string): boolean => {
  if (!candidate || candidate.length > 64) return false
  if (isValidIpv4Address(candidate)) return true
  if (!candidate.includes(':')) return false
  try {
    const normalized = candidate.replace(/^\[|\]$/g, '')
    const parsed = new URL(`http://[${normalized}]`)
    return parsed.hostname.startsWith('[') && parsed.hostname.endsWith(']')
  } catch {
    return false
  }
}

export const extractCandidateIp = (cand: string): string | null => {
  if (!cand.includes('srflx')) return null
  const parts = cand.trim().split(/\s+/)
  if (
    parts.length >= 8 &&
    parts[6] === 'typ' &&
    parts[7] === 'srflx' &&
    parts[4]
  ) {
    return isValidIpAddress(parts[4]) ? parts[4] : null
  }
  return null
}

// Canonicalize an IP for comparison: strip brackets, lowercase, and let the
// WHATWG URL parser normalize IPv6 (compress zeros, drop leading zeros).
export const normalizeIpForCompare = (ip: string): string => {
  const trimmed = ip
    .trim()
    .replace(/^\[|\]$/g, '')
    .toLowerCase()
  if (!trimmed.includes(':')) return trimmed
  try {
    return new URL(`http://[${trimmed}]`).hostname.replace(/^\[|\]$/g, '')
  } catch {
    return trimmed
  }
}

// Probe public mapped IPs via WebRTC STUN. Collects srflx candidates until
// ICE gathering completes or the 3500ms timeout elapses (never resolves on
// the very first candidate).
export const detectWebRtcIp = async (): Promise<string[]> => {
  if (typeof window === 'undefined' || !window.RTCPeerConnection) return []

  return new Promise((resolve) => {
    try {
      const pc = new RTCPeerConnection({
        iceServers: [
          { urls: 'stun:stun.cloudflare.com:3478' },
          { urls: 'stun:stun.google.com:19302' },
        ],
      })
      const found = new Set<string>()
      let settled = false
      const cleanup = () => {
        clearTimeout(timer)
        try {
          pc.close()
        } catch {}
      }
      const settle = () => {
        if (settled) return
        settled = true
        cleanup()
        resolve([...found])
      }

      const timer = setTimeout(settle, 3500)

      pc.onicecandidate = (e) => {
        if (e.candidate) {
          const ipFound = extractCandidateIp(e.candidate.candidate)
          if (ipFound) found.add(ipFound)
        }
      }
      pc.onicegatheringstatechange = () => {
        if (pc.iceGatheringState === 'complete') settle()
      }
      pc.createDataChannel('egress-probe')
      pc.createOffer()
        .then((offer) => pc.setLocalDescription(offer))
        .catch(() => settle())
    } catch {
      resolve([])
    }
  })
}

// Maps one backend probe endpoint into a frontend egress exit item.
const toEgressItem = (
  id: string,
  info: EgressEndpointInfo,
  isProxy: boolean,
): EgressItem => ({
  id,
  ip: info.ip,
  type: info.version === 'v4' ? 'IPv4' : 'IPv6',
  isProxy,
  country: info.country ?? '',
  countryCode: (info.country_code ?? '').toUpperCase(),
  city: info.city ?? '',
  isp: info.isp ?? '',
  asn: info.asn ?? '',
})

// Human-readable Clash mode name for the routing conclusion; unknown modes
// fall back to the raw value so the finding never claims a false mode.
const clashModeText = (mode: string | null | undefined): string => {
  switch (mode?.toLowerCase()) {
    case 'global':
      return tr('home.components.clashMode.labels.global')
    case 'direct':
      return tr('home.components.clashMode.labels.direct')
    case 'rule':
      return tr('home.components.clashMode.labels.rule')
    default:
      return mode || tr('home.components.ipInfo.labels.unknown')
  }
}

const formatOffset = (h: number) => {
  const sign = h >= 0 ? '+' : '-'
  const absMins = Math.round(Math.abs(h) * 60)
  const hrs = Math.floor(absMins / 60)
  const mins = absMins % 60
  return mins > 0
    ? `UTC${sign}${hrs}:${String(mins).padStart(2, '0')}`
    : `UTC${sign}${hrs}`
}

// Runs the full egress detection: backend dual-path probes (direct vs
// MixedPort proxy) plus browser-only WebRTC srflx gathering and timezone
// comparison. All finding copy is resolved through i18n.
export const runFullEgressDetection = async (): Promise<EgressReport> => {
  const [probe, webrtcIps] = await Promise.all([
    probeEgressEndpoints(true),
    detectWebRtcIp(),
  ])

  // Cluster the backend probe results into fixed exit slots.
  const exits: EgressItem[] = []
  if (probe.direct_v4) exits.push(toEgressItem('D1', probe.direct_v4, false))
  if (probe.direct_v6) exits.push(toEgressItem('D2', probe.direct_v6, false))
  if (probe.proxy_v4) exits.push(toEgressItem('P1', probe.proxy_v4, true))
  if (probe.proxy_v6) exits.push(toEgressItem('P2', probe.proxy_v6, true))

  const findings: FindingItem[] = []
  const directExit = exits.find((e) => !e.isProxy)
  const proxyExit = exits.find((e) => e.isProxy)
  const isSplit = Boolean(directExit && proxyExit)
  const modeText = clashModeText(probe.clash_mode)

  // (1) Routing conclusion, refined by the backend-reported Clash mode.
  if (exits.length === 0) {
    // All probes failed: report an incomplete state instead of a green
    // single-exit report.
    findings.push({
      key: 'split',
      label: tr('home.components.ipInfo.findings.split'),
      state: 'unknown',
      badge: tr('home.components.ipInfo.findings.splitIncompleteBadge'),
      badgeColor: 'default',
      text: tr('home.components.ipInfo.findings.splitIncomplete'),
    })
  } else if (isSplit && directExit && proxyExit) {
    findings.push({
      key: 'split',
      label: tr('home.components.ipInfo.findings.split'),
      state: 'ok',
      badge: `${directExit.id} ${directExit.country || directExit.countryCode}`,
      text: tr('home.components.ipInfo.findings.splitBoth', {
        directId: directExit.id,
        directCountry: directExit.country || directExit.countryCode,
        proxyId: proxyExit.id,
        proxyCountry: proxyExit.country || proxyExit.countryCode,
        mode: modeText,
      }),
    })
  } else if (proxyExit) {
    findings.push({
      key: 'split',
      label: tr('home.components.ipInfo.findings.split'),
      state: 'ok',
      badge: `${proxyExit.id} ${proxyExit.country || proxyExit.countryCode}`,
      text: tr('home.components.ipInfo.findings.splitProxyOnly', {
        proxyId: proxyExit.id,
        proxyCountry: proxyExit.country || proxyExit.countryCode,
        mode: modeText,
      }),
    })
  } else {
    findings.push({
      key: 'split',
      label: tr('home.components.ipInfo.findings.split'),
      state: 'unknown',
      badge: tr('home.components.ipInfo.findings.splitDirectOnlyBadge'),
      badgeColor: 'default',
      text: tr('home.components.ipInfo.findings.splitDirectOnly', {
        mode: modeText,
      }),
    })
  }

  // (2) Region seen by AI services.
  const aiExit = proxyExit || directExit
  if (aiExit) {
    const code = aiExit.countryCode
    let aiState: FindingState
    let aiText: string
    if (!code) {
      aiState = 'unknown'
      aiText = tr('home.components.ipInfo.findings.aiUnknownRegion', {
        exitId: aiExit.id,
      })
    } else if (AI_RESTRICTED_COUNTRIES.has(code)) {
      aiState = 'warn'
      aiText = tr('home.components.ipInfo.findings.aiRestricted', {
        region: aiExit.country || code,
      })
    } else if (
      AI_CHATGPT_COUNTRIES.has(code) &&
      AI_CLAUDE_COUNTRIES.has(code)
    ) {
      aiState = 'ok'
      aiText = tr('home.components.ipInfo.findings.aiSupported', {
        region: aiExit.country || code,
      })
    } else if (
      AI_CHATGPT_COUNTRIES.has(code) ||
      AI_CLAUDE_COUNTRIES.has(code)
    ) {
      aiState = 'warn'
      aiText = tr('home.components.ipInfo.findings.aiPartial', {
        region: aiExit.country || code,
      })
    } else {
      aiState = 'unknown'
      aiText = tr('home.components.ipInfo.findings.aiUnsupported', {
        region: aiExit.country || code,
      })
    }
    findings.push({
      key: 'ai',
      label: tr('home.components.ipInfo.findings.ai'),
      state: aiState,
      severity: aiState === 'warn' ? 'warning' : undefined,
      badge: `${aiExit.id} ${aiExit.country || code || '?'}`,
      badgeColor:
        aiState === 'ok'
          ? 'success'
          : aiState === 'warn'
            ? 'warning'
            : 'default',
      text: aiText,
    })
  }

  // (3) WebRTC detection.
  if (webrtcIps.length === 0) {
    findings.push({
      key: 'webrtc',
      label: tr('home.components.ipInfo.findings.webrtc'),
      state: 'unknown',
      badge: tr('home.components.ipInfo.findings.webrtcUnknownBadge'),
      badgeColor: 'default',
      text: tr('home.components.ipInfo.findings.webrtcUnknown'),
    })
  } else {
    const directIps = new Set(
      exits.filter((e) => !e.isProxy).map((e) => normalizeIpForCompare(e.ip)),
    )
    const proxyIps = new Set(
      exits.filter((e) => e.isProxy).map((e) => normalizeIpForCompare(e.ip)),
    )
    const leaked = webrtcIps.filter((ip) => {
      const normalized = normalizeIpForCompare(ip)
      return directIps.has(normalized)
    })
    const matchedProxy = webrtcIps.filter((ip) => {
      const normalized = normalizeIpForCompare(ip)
      return proxyIps.has(normalized)
    })
    const thirdParty = webrtcIps.filter((ip) => {
      const normalized = normalizeIpForCompare(ip)
      return !directIps.has(normalized) && !proxyIps.has(normalized)
    })

    if (leaked.length > 0) {
      findings.push({
        key: 'webrtc',
        label: tr('home.components.ipInfo.findings.webrtc'),
        state: 'warn',
        severity: 'error',
        badge: tr('home.components.ipInfo.findings.webrtcLeakBadge'),
        badgeColor: 'error',
        text: tr('home.components.ipInfo.findings.webrtcLeak', {
          ips: leaked.join(', '),
        }),
      })
    } else if (matchedProxy.length > 0 && thirdParty.length === 0) {
      findings.push({
        key: 'webrtc',
        label: tr('home.components.ipInfo.findings.webrtc'),
        state: 'ok',
        badge: proxyExit
          ? `${proxyExit.id} ${proxyExit.country || proxyExit.countryCode}`
          : tr('home.components.ipInfo.findings.webrtcOkBadge'),
        badgeColor: 'success',
        text: tr('home.components.ipInfo.findings.webrtcOk', {
          ips: matchedProxy.join(', '),
        }),
      })
    } else {
      findings.push({
        key: 'webrtc',
        label: tr('home.components.ipInfo.findings.webrtc'),
        state: 'warn',
        severity: 'warning',
        badge: tr('home.components.ipInfo.findings.webrtcPendingBadge'),
        badgeColor: 'warning',
        text: tr('home.components.ipInfo.findings.webrtcPending', {
          ips: webrtcIps.join(', '),
        }),
      })
    }
  }

  // (4) IPv6 status.
  const ipv6Exit = exits.find((e) => e.type === 'IPv6')
  if (ipv6Exit) {
    const isIpv6DirectLeak = !ipv6Exit.isProxy && Boolean(proxyExit)
    findings.push({
      key: 'ipv6',
      label: tr('home.components.ipInfo.findings.ipv6'),
      state: isIpv6DirectLeak ? 'warn' : 'ok',
      severity: isIpv6DirectLeak ? 'error' : undefined,
      badge: `${ipv6Exit.id} ${ipv6Exit.country || ipv6Exit.countryCode}`,
      badgeColor: isIpv6DirectLeak ? 'error' : 'success',
      text: isIpv6DirectLeak
        ? tr('home.components.ipInfo.findings.ipv6Leak', {
            exitId: ipv6Exit.id,
          })
        : tr('home.components.ipInfo.findings.ipv6Ok', {
            exitId: ipv6Exit.id,
            country: ipv6Exit.country || ipv6Exit.countryCode,
          }),
    })
  } else {
    findings.push({
      key: 'ipv6',
      label: tr('home.components.ipInfo.findings.ipv6'),
      state: 'unknown',
      badge: tr('home.components.ipInfo.findings.ipv6UnknownBadge'),
      badgeColor: 'default',
      text: tr('home.components.ipInfo.findings.ipv6Unknown'),
    })
  }

  // (5) Timezone comparison (match = green, mismatch = red, no data = grey).
  const resolvedTz = Intl.DateTimeFormat().resolvedOptions().timeZone
  const systemTz = resolvedTz || `UTC`
  const sysOffset =
    getUtcOffsetHours(resolvedTz) ?? -new Date().getTimezoneOffset() / 60
  const exitTimezone =
    probe.proxy_v4?.timezone ?? probe.proxy_v6?.timezone ?? ''
  const exitOffset = getUtcOffsetHours(exitTimezone)
  if (!exitTimezone || exitOffset === null) {
    findings.push({
      key: 'timezone',
      label: tr('home.components.ipInfo.findings.timezone'),
      state: 'unknown',
      badge: tr('home.components.ipInfo.findings.timezoneUnknownBadge'),
      badgeColor: 'default',
      text: tr('home.components.ipInfo.findings.timezoneUnknown'),
    })
  } else {
    const isTimezoneSame = Math.abs(sysOffset - exitOffset) < 1e-6

    if (isTimezoneSame) {
      findings.push({
        key: 'timezone',
        label: tr('home.components.ipInfo.findings.timezone'),
        state: 'ok',
        badge: tr('home.components.ipInfo.findings.timezoneOkBadge', {
          offset: formatOffset(sysOffset),
        }),
        badgeColor: 'success',
        text: tr('home.components.ipInfo.findings.timezoneOk', {
          exit: proxyExit?.country || systemTz,
          tz: exitTimezone,
        }),
      })
    } else {
      findings.push({
        key: 'timezone',
        label: tr('home.components.ipInfo.findings.timezone'),
        state: 'warn',
        severity: 'warning',
        badge: tr('home.components.ipInfo.findings.timezoneMismatchBadge'),
        badgeColor: 'warning',
        text: tr('home.components.ipInfo.findings.timezoneMismatch', {
          systemTz,
          systemOffset: formatOffset(sysOffset),
          exitTz: exitTimezone,
          exitOffset: formatOffset(exitOffset),
        }),
        helpText: tr('home.components.ipInfo.findings.timezoneMismatchHelp'),
      })
    }
  }

  return {
    isSplit,
    title: isSplit
      ? tr('home.components.ipInfo.findings.titleSplit')
      : tr('home.components.ipInfo.findings.titleSingle'),
    exits,
    findings,
    timestamp: Date.now(),
  }
}

// Queries the backend for a native multi-source risk report of one IP.
// Returns null when third-party risk queries are disabled or the query
// fails; never fabricates a report.
export const queryIpRiskReport = async (
  ip: string,
  forceRefresh = false,
): Promise<IpRiskReport | null> => {
  if (!shouldQueryThirdPartyRisk()) return null
  let configuredSources: Set<RiskSourceId> = new Set()
  try {
    const statuses = await getIpRiskKeyStatus()
    configuredSources = new Set(
      statuses.filter((s) => s.configured).map((s) => s.source),
    )
  } catch {
    // Key status is best-effort; fall back to the default aggregator lineup.
  }
  try {
    return await queryIpRisk(
      ip,
      getEnabledRiskSources(configuredSources),
      forceRefresh,
    )
  } catch {
    return null
  }
}

export type { BackendEgressProbe }
