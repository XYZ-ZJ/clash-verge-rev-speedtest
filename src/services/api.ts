import { extractErrorMessage } from 'foxts/extract-error-message'
import i18n from 'i18next'

import type { IpRiskReport, RiskSourceId } from '@/services/bindings'
import {
  getCardIpInfo,
  getIpRiskKeyStatus,
  queryIpRisk,
  testDnsLeak,
} from '@/services/cmds'
import {
  getEnabledRiskSources,
  hasIpPrivacyAck,
  shouldQueryThirdPartyRisk,
} from '@/services/ip-risk'
import { debugLog } from '@/utils/debug'

// Current IP and geolocation information, sourced from the Rust backend
// dual-path egress probe (direct vs MixedPort proxy path).
interface IpInfo {
  ip: string
  country_code: string
  country: string
  city: string
  organization: string
  asn: string
  timezone: string
  from_cache: boolean
  // Native multi-source risk report; null when third-party risk queries are
  // disabled or the query failed. Never fabricated from heuristics.
  riskReport: IpRiskReport | null
}

// Fetches the current IP via the backend probe and, when third-party risk
// queries are allowed, attaches a native multi-source risk report.
export const getIpInfo = async (
  forceRefresh = false,
): Promise<IpInfo & { lastFetchTs: number }> => {
  // No external egress probes may be sent before the user acknowledges the
  // one-time IP privacy notice.
  if (!hasIpPrivacyAck()) {
    throw new Error(
      'IP privacy consent is required before probing egress endpoints',
    )
  }
  const card = await getCardIpInfo(forceRefresh)
  const probe = card.probe

  // Prefer the proxy path; fall back to the direct path (v4 before v6).
  const primary =
    probe.proxy_v4 ?? probe.direct_v4 ?? probe.proxy_v6 ?? probe.direct_v6
  if (!primary) {
    throw new Error(i18n.t(($) => $.home.components.ipInfo.errors.load))
  }

  let riskReport: IpRiskReport | null = null
  if (shouldQueryThirdPartyRisk()) {
    // Resolve which sources have a BYOK key configured; a failure here only
    // degrades to the default aggregator lineup.
    let configuredSources: Set<RiskSourceId> = new Set()
    try {
      const statuses = await getIpRiskKeyStatus()
      configuredSources = new Set(
        statuses.filter((s) => s.configured).map((s) => s.source),
      )
    } catch (err) {
      debugLog('IP risk key status query failed', err)
    }
    try {
      riskReport = await queryIpRisk(
        primary.ip,
        getEnabledRiskSources(configuredSources),
        forceRefresh,
      )
    } catch (err) {
      // A failed risk query must not block the IP info card.
      debugLog('IP risk query failed', err)
    }
  }

  return {
    ip: primary.ip,
    country_code: primary.country_code ?? '',
    country: primary.country ?? '',
    city: primary.city ?? '',
    organization: primary.isp ?? '',
    asn: primary.asn ?? '',
    timezone: primary.timezone ?? '',
    from_cache: card.from_cache,
    riskReport,
    lastFetchTs: Date.now(),
  }
}

// DNS 泄露检测服务接口定义
interface DnsServerInfo {
  ip: string
  country?: string
  country_name?: string
  asn?: string
  org?: string
}

interface DnsLeakResult {
  hasLeak: boolean | null
  dnsState: 'ok' | 'warn' | 'unknown'
  servers: DnsServerInfo[]
  conclusion: string
  lastFetchTs: number
}

/** Parses one `testDnsLeak` payload into a verdict; null when the payload is
 * not a JSON array (the caller then falls through to the generic failure). */
const buildDnsLeakResult = (data: unknown): DnsLeakResult | null => {
  if (!Array.isArray(data)) return null

  const isRecord = (item: unknown): item is Record<string, unknown> =>
    typeof item === 'object' && item !== null
  const asOptionalString = (value: unknown) =>
    typeof value === 'string' ? value : undefined

  const dnsServers: DnsServerInfo[] = data
    .filter(isRecord)
    .filter((item) => item.type === 'dns')
    .map((item) => ({
      ip: asOptionalString(item.ip) ?? '',
      country: asOptionalString(item.country),
      country_name: asOptionalString(item.country_name),
      asn: asOptionalString(item.asn),
      org: asOptionalString(item.org),
    }))

  const ipItem = data.find(
    (item): item is Record<string, unknown> =>
      isRecord(item) && item.type === 'ip',
  )

  // Exact ISO country codes plus word-bounded CN ISP patterns, so loose
  // matches like "T-Mobile" or non-CN territories never count as CN DNS.
  const isCnDns = (s: DnsServerInfo) => {
    const country = (s.country || '').trim().toLowerCase()
    const countryName = (s.country_name || '').trim().toLowerCase()
    const org = (s.org || '').toLowerCase()
    return (
      country === 'cn' ||
      country === 'china' ||
      countryName === 'cn' ||
      countryName === 'china' ||
      /\bchina\s*(telecom|unicom|mobile)\b/i.test(org) ||
      /\b(alibaba|tencent|baidu|volcano|chinanet|cmcc|cucc)\b/i.test(org)
    )
  }

  // Expanded private/reserved ranges: RFC1918, loopback, CGNAT
  // (100.64.0.0/10), link-local (169.254.0.0/16), ::1, fe80::/10,
  // and unique local fc00::/7 (including fd00::/8).
  const isPrivateIp = (ip: string) => {
    const lower = ip.trim().toLowerCase()
    if (
      lower.startsWith('192.168.') ||
      lower.startsWith('10.') ||
      lower.startsWith('127.') ||
      /^172\.(1[6-9]|2\d|3[0-1])\./.test(lower) ||
      /^100\.(6[4-9]|[7-9]\d|1[01]\d|12[0-7])\./.test(lower) ||
      lower.startsWith('169.254.')
    ) {
      return true
    }
    if (lower === '::1' || lower.startsWith('::ffff:')) {
      return true
    }
    if (lower.includes(':')) {
      const bare = lower.replace(/^\[|\]$/g, '')
      if (/^fe[89ab][0-9a-f]:/.test(bare)) return true
      if (/^f[cd][0-9a-f]:/.test(bare)) return true
    }
    return false
  }

  const ipCountry = (
    asOptionalString(ipItem?.country) ||
    asOptionalString(ipItem?.country_name) ||
    ''
  )
    .trim()
    .toLowerCase()
  const isOverseasProxy = Boolean(
    ipCountry && !['cn', 'china'].includes(ipCountry),
  )

  // 严密且符合分流规律的远程 DNS 泄露判定：
  // 1. 若测试请求走海外代理出口，但 DNS 查询服务器混入了中国大陆境内服务器或局域网私有 IP，为真实远程 DNS 泄露；
  // 2. 若走海外代理，且 DNS 均为境外安全服务器，为正常安全解析，绝不误报；
  // 3. 若走国内直连，国内流量走国内直连 DNS 符合分流规则，不是泄露。
  // No DNS servers reported: return an indeterminate state instead of
  // asserting a green "no leak" conclusion.
  if (dnsServers.length === 0) {
    return {
      hasLeak: null,
      dnsState: 'unknown',
      servers: dnsServers,
      conclusion: 'DNS check incomplete (no DNS servers reported)',
      lastFetchTs: Date.now(),
    }
  }

  const hasLeak = isOverseasProxy
    ? dnsServers.some((s) => isCnDns(s) || isPrivateIp(s.ip))
    : dnsServers.some((s) => isPrivateIp(s.ip))

  return {
    hasLeak,
    dnsState: hasLeak ? 'warn' : 'ok',
    servers: dnsServers,
    conclusion: hasLeak ? 'DNS may be leaking.' : 'No DNS leak detected.',
    lastFetchTs: Date.now(),
  }
}

// 获取 DNS 泄露检测结果
export const getDnsLeakInfo = async (): Promise<DnsLeakResult> => {
  // 1. 优先通过 Rust 后端使用当前 Clash 代理端口（MixedPort）发起检测请求
  // 该请求使用 HTTP 代理隧道（CONNECT），客户端本地完全不会进行 DNS 查询，
  // 从而彻底杜绝本地物理网卡向路由器下发 DNS 发送查询，全部解析由 Clash 内核处理！
  try {
    let result = buildDnsLeakResult(JSON.parse(await testDnsLeak()))

    // An empty DNS server list is almost always a transient probe failure, so
    // retry exactly once after a brief delay before declaring it unknown.
    if (result && result.servers.length === 0) {
      await new Promise((resolve) => setTimeout(resolve, 600))
      try {
        const retry = buildDnsLeakResult(JSON.parse(await testDnsLeak()))
        if (retry) result = retry
      } catch (err) {
        debugLog('DNS leak retry failed', err)
      }
    }

    if (result) return result
  } catch (err) {
    const errObj = err as
      | { code?: unknown; detail?: unknown; message?: unknown }
      | undefined
    const errCode = typeof errObj?.code === 'string' ? errObj.code : undefined
    const errMessage = extractErrorMessage(err) ?? ''
    if (
      errCode?.startsWith('dnsleak.') ||
      errMessage.includes('dnsleak.') ||
      errMessage.includes('proxy port is unavailable')
    ) {
      throw err instanceof Error
        ? err
        : new Error(
            (typeof errObj?.detail === 'string' && errObj.detail) ||
              errMessage ||
              'Proxy port is unavailable for DNS leak check',
          )
    }
    debugLog('testDnsLeak IPC error', err)
  }

  throw new Error('DNS leak test failed')
}
