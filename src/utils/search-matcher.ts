export type SearchMatcherOptions = {
  matchCase?: boolean
  matchWholeWord?: boolean
  useRegularExpression?: boolean
}

export type CompileStringMatcherResult = {
  matcher: (content: string) => boolean
  isValid: boolean
}

const escapeRegex = (value: string) => {
  return value.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')
}

/** Upper bound for user-supplied regex queries to keep compilation cheap. */
const MAX_REGEX_LENGTH = 200
/** A quantified group/character class wrapped in another quantifier, e.g.
 * `(a+)+` or `([a-z]*)*`, is the classic catastrophic-backtracking shape. */
const NESTED_QUANTIFIER_PATTERN =
  /(\([^)]*[+*][^)]*\)|\[[^\]]*[+*][^\]]*\])[+*{]/
/** Two quantifiers stacked directly on each other, e.g. `a++` or `a{2}*`. */
const ADJACENT_QUANTIFIER_PATTERN =
  /(?:[+*]|\{\d+,?\d*\})\s*(?:[+*]|\{\d+,?\d*\})/

export const buildRegex = (pattern: string, flags = '') => {
  if (pattern.length > MAX_REGEX_LENGTH) return null
  if (
    NESTED_QUANTIFIER_PATTERN.test(pattern) ||
    ADJACENT_QUANTIFIER_PATTERN.test(pattern)
  ) {
    return null
  }
  try {
    return new RegExp(pattern, flags)
  } catch {
    return null
  }
}

export const compileStringMatcher = (
  query: string,
  options: SearchMatcherOptions = {},
): CompileStringMatcherResult => {
  if (!query) return { matcher: () => true, isValid: true }

  const matchCase = options.matchCase ?? false
  const matchWholeWord = options.matchWholeWord ?? false
  const useRegularExpression = options.useRegularExpression ?? false
  const flags = matchCase ? '' : 'i'

  if (useRegularExpression) {
    const regex = buildRegex(query, flags)
    if (!regex) return { matcher: () => false, isValid: false }
    return { matcher: (content: string) => regex.test(content), isValid: true }
  }

  if (matchWholeWord) {
    const regex = buildRegex(`\\b${escapeRegex(query)}\\b`, flags)
    if (!regex) return { matcher: () => false, isValid: false }
    return { matcher: (content: string) => regex.test(content), isValid: true }
  }

  if (matchCase) {
    return {
      matcher: (content: string) => content.includes(query),
      isValid: true,
    }
  }

  const target = query.toLowerCase()
  return {
    matcher: (content: string) => content.toLowerCase().includes(target),
    isValid: true,
  }
}
