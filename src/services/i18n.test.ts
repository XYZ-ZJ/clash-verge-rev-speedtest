import { afterEach, describe, expect, it, vi } from 'vitest'

import {
  applyDocumentLocale,
  FALLBACK_LANGUAGE,
  resolveLanguage,
} from '@/services/i18n'

describe('i18n language resolution', () => {
  it('uses Simplified Chinese as the fallback language', () => {
    expect(FALLBACK_LANGUAGE).toBe('zh')
  })

  it('maps Japanese locales to jp', () => {
    expect(resolveLanguage('ja')).toBe('jp')
    expect(resolveLanguage('ja-JP')).toBe('jp')
  })

  it('maps Traditional Chinese locales to zhtw', () => {
    expect(resolveLanguage('zh-TW')).toBe('zhtw')
    expect(resolveLanguage('zh-HK')).toBe('zhtw')
    expect(resolveLanguage('zh-Hant')).toBe('zhtw')
  })

  it('maps Simplified Chinese locales to zh', () => {
    expect(resolveLanguage('zh-CN')).toBe('zh')
  })

  it('falls back to Simplified Chinese for unknown or missing languages', () => {
    expect(resolveLanguage('unknown')).toBe(FALLBACK_LANGUAGE)
    expect(resolveLanguage(undefined)).toBe(FALLBACK_LANGUAGE)
  })
})

describe('applyDocumentLocale', () => {
  afterEach(() => {
    vi.unstubAllGlobals()
  })

  const stubDocument = () => {
    const doc = { documentElement: { lang: '', dir: '' } }
    vi.stubGlobal('document', doc)
    return doc
  }

  it('maps internal codes to BCP-47 lang tags', () => {
    const doc = stubDocument()
    applyDocumentLocale('jp')
    expect(doc.documentElement.lang).toBe('ja')
    applyDocumentLocale('zhtw')
    expect(doc.documentElement.lang).toBe('zh-Hant')
    applyDocumentLocale('zh')
    expect(doc.documentElement.lang).toBe('zh-Hans')
    applyDocumentLocale('en')
    expect(doc.documentElement.lang).toBe('en')
  })

  it('sets rtl direction for Arabic and Persian', () => {
    const doc = stubDocument()
    applyDocumentLocale('ar')
    expect(doc.documentElement.dir).toBe('rtl')
    applyDocumentLocale('fa')
    expect(doc.documentElement.dir).toBe('rtl')
    applyDocumentLocale('en')
    expect(doc.documentElement.dir).toBe('ltr')
  })

  it('is a safe no-op when document is undefined', () => {
    vi.stubGlobal('document', undefined)
    expect(() => applyDocumentLocale('en')).not.toThrow()
  })
})
