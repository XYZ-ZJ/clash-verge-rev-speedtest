import { describe, expect, test } from 'vitest'

import { buildRegex, compileStringMatcher } from './search-matcher'

describe('buildRegex ReDoS guards', () => {
  test('accepts valid simple regexes', () => {
    expect(buildRegex('^proxy-\\d+$')).toBeInstanceOf(RegExp)

    const { matcher, isValid } = compileStringMatcher('proxy-\\d+', {
      useRegularExpression: true,
    })
    expect(isValid).toBe(true)
    expect(matcher('proxy-123')).toBe(true)
    expect(matcher('node-123')).toBe(false)
  })

  test('rejects nested-quantifier patterns cleanly', () => {
    expect(buildRegex('(a+)+b')).toBeNull()
    expect(buildRegex('(a*)*b')).toBeNull()
    expect(buildRegex('([a-zA-Z]+)*')).toBeNull()
    expect(buildRegex('([\\w+]+)*')).toBeNull()

    const { isValid } = compileStringMatcher('(a+)+b', {
      useRegularExpression: true,
    })
    expect(isValid).toBe(false)
  })

  test('rejects adjacent stacked quantifiers cleanly', () => {
    expect(buildRegex('a++')).toBeNull()
    expect(buildRegex('ab{2}*')).toBeNull()
  })

  test('rejects overly long regex queries cleanly', () => {
    expect(buildRegex('a'.repeat(201))).toBeNull()
    expect(buildRegex('a'.repeat(200))).toBeInstanceOf(RegExp)
  })

  test('rejects invalid regex syntax cleanly', () => {
    expect(buildRegex('(unclosed')).toBeNull()

    const { isValid } = compileStringMatcher('(unclosed', {
      useRegularExpression: true,
    })
    expect(isValid).toBe(false)
  })
})
