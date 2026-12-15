import { beforeEach, describe, expect, test, vi } from 'vitest'

vi.mock('./cmds', () => ({
  getVergeConfig: vi.fn(),
}))

vi.mock('./i18n', () => ({
  resolveLanguage: (language?: string) => language ?? 'zh',
  cacheLanguage: vi.fn(),
  getCachedLanguage: vi.fn(),
}))

import { cacheLanguage, getCachedLanguage } from './i18n'
import { preloadLanguage } from './preload'

describe('preloadLanguage priority', () => {
  beforeEach(() => {
    vi.mocked(getCachedLanguage).mockReset()
    vi.mocked(cacheLanguage).mockClear()
  })

  test('config language overrides a stale cached language', async () => {
    vi.mocked(getCachedLanguage).mockReturnValue('ja')

    const result = await preloadLanguage({ language: 'de' } as IVergeConfig)

    expect(result).toBe('de')
    expect(cacheLanguage).toHaveBeenCalledWith('de')
  })

  test('falls back to the cached language when config has none', async () => {
    vi.mocked(getCachedLanguage).mockReturnValue('ko')

    const result = await preloadLanguage({} as IVergeConfig)

    expect(result).toBe('ko')
    expect(cacheLanguage).not.toHaveBeenCalled()
  })

  test('falls back to the browser language when both are absent', async () => {
    vi.mocked(getCachedLanguage).mockReturnValue(undefined)
    vi.stubGlobal('navigator', { language: 'fr-FR' })

    const result = await preloadLanguage(null)

    expect(result).toBe('fr-FR')
    expect(cacheLanguage).toHaveBeenCalledWith('fr-FR')

    vi.unstubAllGlobals()
  })

  test('loads the config when none is passed', async () => {
    vi.mocked(getCachedLanguage).mockReturnValue(undefined)
    vi.stubGlobal('navigator', { language: 'en' })

    const result = await preloadLanguage(
      undefined,
      async () =>
        ({
          language: 'ru',
        }) as IVergeConfig,
    )

    expect(result).toBe('ru')
    expect(cacheLanguage).toHaveBeenCalledWith('ru')

    vi.unstubAllGlobals()
  })
})
