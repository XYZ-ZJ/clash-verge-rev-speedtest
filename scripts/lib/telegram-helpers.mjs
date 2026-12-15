/**
 * Pure formatting helpers for Telegram release notifications.
 *
 * These functions never touch the network or the filesystem, which keeps
 * them easy to unit test. The Telegram bot API is called with
 * `parse_mode: 'HTML'`, so dynamic text must be HTML-escaped while the
 * intentional tags (`<b>`, `<a>`, `<code>`, `<pre>`, ...) stay intact.
 */

/** Maximum length accepted by the Telegram `sendMessage` API. */
export const TELEGRAM_MAX_MESSAGE_LENGTH = 4096

/** Escapes `&`, `<` and `>` so arbitrary text is safe for Telegram HTML. */
export function escapeTelegramHtml(text) {
  return String(text)
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
}

/** Strips stray HTML tags and markdown bold from heading text. */
function cleanHeading(text) {
  return text
    .replace(/<\/?[^>]+>/g, '')
    .replace(/\*\*/g, '')
    .trim()
}

/** Converts a small markdown subset to Telegram HTML. */
export function convertMarkdownToTelegramHTML(content) {
  return content
    .split('\n')
    .map((line) => {
      if (line.trim().length === 0) {
        return ''
      } else if (line.startsWith('## ')) {
        return `<b>${cleanHeading(line.replace('## ', ''))}</b>`
      } else if (line.startsWith('### ')) {
        return `<b>${cleanHeading(line.replace('### ', ''))}</b>`
      } else if (line.startsWith('#### ')) {
        return `<b>${cleanHeading(line.replace('#### ', ''))}</b>`
      } else {
        let processedLine = line.replace(
          /\[([^\]]+)\]\(([^)]+)\)/g,
          (match, text, url) => {
            const encodedUrl = encodeURI(url)
            return `<a href="${encodedUrl}">${text}</a>`
          },
        )
        processedLine = processedLine.replace(/\*\*([^*]+)\*\*/g, '<b>$1</b>')
        return processedLine
      }
    })
    .join('\n')
}

/** Normalizes `<details>`/`<summary>` blocks into plain bold headings. */
export function normalizeDetailsTags(content) {
  return content
    .replace(
      /<summary>\s*<strong>\s*(.*?)\s*<\/strong>\s*<\/summary>/g,
      '\n<b>$1</b>\n',
    )
    .replace(/<summary>\s*(.*?)\s*<\/summary>/g, '\n<b>$1</b>\n')
    .replace(/<\/?details>/g, '')
    .replace(/<\/?strong>/g, (m) => (m === '</strong>' ? '</b>' : '<b>'))
    .replace(/<br\s*\/?>/g, '\n')
}

/**
 * Escapes stray HTML in changelog content while keeping the Telegram
 * HTML tag whitelist intact.
 */
export function sanitizeTelegramHTML(content) {
  const allowedTag =
    /^<\/?(?:b|strong|i|em|u|ins|s|strike|del|a|code|pre|blockquote|tg-spoiler|tg-emoji)(?:\s[^<>]*)?>$/i
  // Match tags or lone brackets separately so stray changelog text cannot swallow a real tag.
  return content.replace(/<\/?[a-z][^<>]*>|[<>]/gi, (token) => {
    if (token === '<') return '&lt;'
    if (token === '>') return '&gt;'
    return allowedTag.test(token)
      ? token
      : token.replace(/</g, '&lt;').replace(/>/g, '&gt;')
  })
}

/**
 * Builds the full Telegram release notification message.
 *
 * Dynamic fields (`version`, `buildType`, `downloadUrl`, `updateLogs`)
 * are HTML-escaped, while the intentional layout tags (`<b>`, `<a>`,
 * `<code>`, `<pre>`) are kept intact.
 */
export function formatTelegramMessage({
  version,
  buildType,
  downloadUrl,
  updateLogs,
  repository,
  isAutobuild = false,
}) {
  const releaseTag = isAutobuild ? 'autobuild' : `v${version}`
  const title =
    `<b>🎉 <a href="https://github.com/${repository}/releases/tag/${releaseTag}">` +
    `Clash Verge Rev ${escapeTelegramHtml(version)}</a> ${escapeTelegramHtml(buildType)}</b>`
  const link = `<b><a href="${escapeTelegramHtml(downloadUrl)}">${escapeTelegramHtml('下载')}</a></b>`
  const logs = sanitizeTelegramHTML(
    convertMarkdownToTelegramHTML(normalizeDetailsTags(updateLogs)),
  )

  return `${title}\n\n${logs}\n\n${link}`
}

/**
 * Splits `text` into chunks of at most `maxLength` characters so the
 * Telegram API never rejects oversized messages. Lines are kept together
 * where possible; a single line longer than `maxLength` is hard-split.
 */
export function splitTelegramMessage(
  text,
  maxLength = TELEGRAM_MAX_MESSAGE_LENGTH,
) {
  if (maxLength <= 0) {
    throw new Error('maxLength must be a positive number')
  }

  const chunks = []
  let current = ''

  const appendLine = (line) => {
    if (current.length === 0) {
      current = line
    } else if (current.length + 1 + line.length <= maxLength) {
      current += `\n${line}`
    } else {
      chunks.push(current)
      current = line
    }
  }

  for (const line of String(text).split('\n')) {
    if (line.length <= maxLength) {
      appendLine(line)
      continue
    }
    // A single line longer than the limit must be hard-split.
    if (current.length > 0) {
      chunks.push(current)
      current = ''
    }
    for (let i = 0; i < line.length; i += maxLength) {
      appendLine(line.slice(i, i + maxLength))
    }
  }
  if (current.length > 0) {
    chunks.push(current)
  }

  return chunks
}
