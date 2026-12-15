import { beforeEach, describe, expect, test, vi } from 'vitest'

import {
  getIpRiskKeyStatus,
  probeEgressEndpoints,
  queryIpRisk,
} from '@/services/cmds'

import {
  extractCandidateIp,
  getUtcOffsetHours,
  queryIpRiskReport,
  runFullEgressDetection,
} from './egress'
import { acknowledgeIpPrivacy, resetIpRiskState } from './ip-risk'

vi.mock('i18next', () => ({
  default: {
    // Minimal t() stub: derives a readable label from the key's last segment
    // (capitalized), applies {{var}} interpolation when placeholders exist,
    // otherwise appends serialized opts so values stay visible.
    t: (key: string, opts?: Record<string, unknown>) => {
      const label = key
        .split('.')
        .pop()!
        .replace(/^./, (c) => c.toUpperCase())
      if (!opts) return label
      const interpolated = Object.entries(opts).reduce(
        (acc, [k, v]) => acc.replaceAll(`{{${k}}}`, String(v)),
        label,
      )
      return interpolated === label
        ? `${label} ${Object.entries(opts)
            .map(([k, v]) => `${k}=${v}`)
            .join(' ')}`
        : interpolated
    },
  },
}))

vi.mock('@/services/cmds', () => ({
  probeEgressEndpoints: vi.fn(),
  getIpRiskKeyStatus: vi.fn(),
  queryIpRisk: vi.fn(),
}))

const endpoint = (
  ip: string,
  version: 'v4' | 'v6',
  extra: Partial<{
    country_code: string | null
    city: string | null
    timezone: string | null
    country: string | null
    isp: string | null
    asn: string | null
  }> = {},
) => ({
  ip,
  version,
  country_code: null,
  city: null,
  timezone: null,
  country: null,
  isp: null,
  asn: null,
  source_url: 'https://example.com',
  ...extra,
})

describe('egress helpers', () => {
  beforeEach(() => {
    resetIpRiskState()
  })

  test('extracts srflx IPv4 and IPv6 addresses without false positives', () => {
    expect(
      extractCandidateIp(
        'candidate:1 1 udp 2122260223 203.0.113.10 54321 typ srflx',
      ),
    ).toBe('203.0.113.10')
    expect(
      extractCandidateIp(
        'candidate:2 1 udp 2122194687 2001:4860:4860::8888 54322 typ srflx',
      ),
    ).toBe('2001:4860:4860::8888')
    expect(
      extractCandidateIp(
        'candidate:3 1 udp 2122260223 192.168.1.25 54321 typ host',
      ),
    ).toBeNull()
    expect(
      extractCandidateIp(
        'candidate:4 1 tcp 1518280447 [fe80::1%eth0] 9 typ host',
      ),
    ).toBeNull()
    expect(extractCandidateIp('not-an-ip.local')).toBeNull()
    expect(extractCandidateIp('a'.repeat(512))).toBeNull()
  })

  test('computes UTC offsets including GMT and fractional zones', () => {
    expect(getUtcOffsetHours('UTC')).toBe(0)
    expect(getUtcOffsetHours('GMT')).toBe(0)
    expect(getUtcOffsetHours('Asia/Shanghai')).toBe(8)
    expect(getUtcOffsetHours('Asia/Kolkata')).toBe(5.5)
    expect(getUtcOffsetHours('Invalid/Timezone_Name')).toBeNull()
  })

  test('runFullEgressDetection maps backend probes into fixed exit slots', async () => {
    vi.mocked(probeEgressEndpoints).mockResolvedValue({
      direct_v4: endpoint('203.0.113.10', 'v4', {
        country_code: 'CN',
        country: 'China',
        timezone: 'Asia/Shanghai',
      }),
      direct_v6: endpoint('2001:db8::1', 'v6'),
      proxy_v4: endpoint('198.51.100.7', 'v4', {
        country_code: 'SG',
        country: 'Singapore',
        timezone: 'Asia/Singapore',
      }),
      proxy_v6: null,
      clash_mode: 'Rule',
      mixed_port: 7897,
      timestamp_ms: Date.now(),
    })

    const report = await runFullEgressDetection()

    // Fixed slots: D1 direct v4, D2 direct v6, P1 proxy v4; P2 absent.
    expect(report.exits.map((e) => [e.id, e.isProxy, e.type])).toEqual([
      ['D1', false, 'IPv4'],
      ['D2', false, 'IPv6'],
      ['P1', true, 'IPv4'],
    ])
    expect(report.isSplit).toBe(true)

    // The routing finding is refined by the backend clash mode.
    const split = report.findings.find((f) => f.key === 'split')
    expect(split?.state).toBe('ok')
    expect(split?.text).toContain('Rule')

    // WebRTC is unavailable in the Node test environment: tri-state unknown.
    const webrtc = report.findings.find((f) => f.key === 'webrtc')
    expect(webrtc?.state).toBe('unknown')

    // The backend probe must be forced to refresh.
    expect(probeEgressEndpoints).toHaveBeenCalledWith(true)
  })

  test('runFullEgressDetection de-escalates to unknown when all probes fail', async () => {
    vi.mocked(probeEgressEndpoints).mockResolvedValue({
      direct_v4: null,
      direct_v6: null,
      proxy_v4: null,
      proxy_v6: null,
      clash_mode: null,
      mixed_port: 0,
      timestamp_ms: 0,
    })

    const report = await runFullEgressDetection()

    // No exits can be inferred from failed probes.
    expect(report.exits).toEqual([])
    expect(report.isSplit).toBe(false)

    // Every finding must be tri-state 'unknown' — never green 'ok' —
    // since no probe produced evidence.
    expect(report.findings.length).toBeGreaterThan(0)
    for (const finding of report.findings) {
      expect(finding.state).toBe('unknown')
    }
  })

  test('queryIpRiskReport respects the privacy gate and DB-IP gating', async () => {
    // Privacy notice not acknowledged: no backend call at all.
    expect(await queryIpRiskReport('1.2.3.4')).toBeNull()
    expect(queryIpRisk).not.toHaveBeenCalled()

    acknowledgeIpPrivacy()

    vi.mocked(getIpRiskKeyStatus).mockResolvedValue([
      { source: 'dbip', configured: true, masked: 'abcd****7890' },
    ])
    vi.mocked(queryIpRisk).mockResolvedValue({
      ip: '1.2.3.4',
      sources: [],
      headline_level: 'low',
      high_disagreement: false,
      returned_count: 0,
      enabled_count: 5,
      from_cache: false,
      aggregator_unreachable: false,
      fetched_at_ms: 0,
    })

    const report = await queryIpRiskReport('1.2.3.4')
    expect(report).not.toBeNull()
    // DB-IP joins the lineup because a BYOK key is configured.
    expect(queryIpRisk).toHaveBeenCalledWith(
      '1.2.3.4',
      ['ip2location', 'scamalytics', 'ipapi', 'abuseipdb', 'dbip'],
      false,
    )
  })

  test('queryIpRiskReport returns null when the backend query fails', async () => {
    acknowledgeIpPrivacy()
    vi.mocked(getIpRiskKeyStatus).mockRejectedValue(new Error('offline'))
    vi.mocked(queryIpRisk).mockRejectedValue(new Error('offline'))
    expect(await queryIpRiskReport('9.9.9.9')).toBeNull()
  })
})
