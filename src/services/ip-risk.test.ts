import { beforeEach, describe, expect, test } from 'vitest'

import {
  ALL_RISK_SOURCES,
  DEFAULT_RISK_SOURCES,
  RISK_SOURCE_LABELS,
  acknowledgeIpPrivacy,
  computeRemainingSeconds,
  formatRiskFactorFlag,
  getBackoffDelaySeconds,
  getEnabledRiskSources,
  hasIpPrivacyAck,
  isIpRiskEnabled,
  isRiskSourceEnabled,
  resetIpRiskState,
  setIpRiskEnabled,
  setRiskSourceEnabled,
  shouldQueryThirdPartyRisk,
} from './ip-risk'

describe('ip-risk helpers', () => {
  beforeEach(() => {
    resetIpRiskState()
  })

  test('getBackoffDelaySeconds follows the exponential schedule and caps', () => {
    expect(getBackoffDelaySeconds(0)).toBe(30)
    expect(getBackoffDelaySeconds(1)).toBe(60)
    expect(getBackoffDelaySeconds(2)).toBe(120)
    expect(getBackoffDelaySeconds(3)).toBe(300)
    expect(getBackoffDelaySeconds(10)).toBe(300)
  })

  test('computeRemainingSeconds clamps to zero and handles null', () => {
    const now = 1_000_000
    expect(computeRemainingSeconds(null, now)).toBeNull()
    expect(computeRemainingSeconds(now, now)).toBe(0)
    expect(computeRemainingSeconds(now - 5_000, now)).toBe(0)
    expect(computeRemainingSeconds(now + 30_000, now)).toBe(30)
    // Partial seconds round up so the countdown never shows 0 too early.
    expect(computeRemainingSeconds(now + 1_500, now)).toBe(2)
  })

  test('formatRiskFactorFlag renders check, cross, and em dash', () => {
    expect(formatRiskFactorFlag(true)).toBe('✓')
    expect(formatRiskFactorFlag(false)).toBe('✗')
    expect(formatRiskFactorFlag(null)).toBe('—')
    expect(formatRiskFactorFlag(undefined)).toBe('—')
  })

  test('privacy gate defaults and toggles', () => {
    // Defaults: risk queries enabled but the privacy notice not yet acked.
    expect(isIpRiskEnabled()).toBe(true)
    expect(hasIpPrivacyAck()).toBe(false)
    expect(shouldQueryThirdPartyRisk()).toBe(false)

    acknowledgeIpPrivacy()
    expect(shouldQueryThirdPartyRisk()).toBe(true)

    setIpRiskEnabled(false)
    expect(shouldQueryThirdPartyRisk()).toBe(false)
  })

  test('per-source toggles default to all sources enabled', () => {
    for (const id of ALL_RISK_SOURCES) {
      expect(isRiskSourceEnabled(id)).toBe(true)
    }
    setRiskSourceEnabled('scamalytics', false)
    expect(isRiskSourceEnabled('scamalytics')).toBe(false)
    expect(isRiskSourceEnabled('ipapi')).toBe(true)
    // DB-IP stays excluded without a configured BYOK key.
    expect(getEnabledRiskSources()).toEqual([
      'ip2location',
      'ipapi',
      'abuseipdb',
    ])
  })

  test('DB-IP is only included with a configured BYOK key and enabled toggle', () => {
    // Configured but toggled off: excluded.
    setRiskSourceEnabled('dbip', false)
    expect(getEnabledRiskSources(new Set(['dbip']))).toEqual(
      DEFAULT_RISK_SOURCES,
    )
    // Configured and enabled: included after the default lineup.
    setRiskSourceEnabled('dbip', true)
    expect(getEnabledRiskSources(new Set(['dbip']))).toEqual([
      ...DEFAULT_RISK_SOURCES,
      'dbip',
    ])
    // Not configured: excluded even when the toggle is on.
    expect(getEnabledRiskSources()).toEqual(DEFAULT_RISK_SOURCES)
  })

  test('RISK_SOURCE_LABELS covers every source', () => {
    expect(Object.keys(RISK_SOURCE_LABELS)).toEqual([...ALL_RISK_SOURCES])
  })

  test('resetIpRiskState restores all defaults', () => {
    setIpRiskEnabled(false)
    acknowledgeIpPrivacy()
    setRiskSourceEnabled('ipapi', false)
    resetIpRiskState()
    expect(isIpRiskEnabled()).toBe(true)
    expect(hasIpPrivacyAck()).toBe(false)
    expect(isRiskSourceEnabled('ipapi')).toBe(true)
  })
})
