import { readFileSync } from 'fs'

import {
  formatTelegramMessage,
  splitTelegramMessage,
} from './lib/telegram-helpers.mjs'
import { log_error, log_info, log_success } from './utils.mjs'

const CHAT_ID_RELEASE = process.env.TELEGRAM_CHAT_ID || '@clash_verge_re' // 正式发布频道
const CHAT_ID_TEST = process.env.TELEGRAM_TEST_CHAT_ID || '@vergetest' // 测试频道

async function sendTelegramMessage(chatId, content, repository, version) {
  const response = await fetch(
    `https://api.telegram.org/bot${process.env.TELEGRAM_BOT_TOKEN}/sendMessage`,
    {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({
        chat_id: chatId,
        text: content,
        link_preview_options: {
          is_disabled: false,
          url: `https://github.com/${repository}/releases/tag/v${encodeURIComponent(version)}`,
          prefer_large_media: true,
        },
        parse_mode: 'HTML',
      }),
      signal: AbortSignal.timeout(15000),
    },
  )

  if (!response.ok) {
    const body = await response.text().catch(() => '')
    throw new Error(
      `Telegram API responded with ${response.status}: ${body || response.statusText}`,
    )
  }
}

async function sendTelegramNotification() {
  if (!process.env.TELEGRAM_BOT_TOKEN) {
    throw new Error('TELEGRAM_BOT_TOKEN is required')
  }

  const repository =
    process.env.GITHUB_REPOSITORY || 'XYZ-ZJ/clash-verge-rev-speedtest'
  const version =
    process.env.VERSION ||
    (() => {
      const pkg = readFileSync('package.json', 'utf-8')
      return JSON.parse(pkg).version
    })()

  const downloadUrl =
    process.env.DOWNLOAD_URL ||
    `https://github.com/${repository}/releases/download/v${version}`

  const isAutobuild =
    process.env.BUILD_TYPE === 'autobuild' || version.includes('autobuild')
  const chatId = isAutobuild ? CHAT_ID_TEST : CHAT_ID_RELEASE
  const buildType = isAutobuild ? '滚动更新版' : '正式版'

  log_info(`Preparing Telegram notification for ${buildType} ${version}`)
  log_info(`Target channel: ${chatId}`)
  log_info(`Download URL: ${downloadUrl}`)

  let releaseContent
  try {
    releaseContent = readFileSync('release.txt', 'utf-8')
    log_info('成功读取 release.txt 文件')
  } catch (error) {
    log_error('无法读取 release.txt，使用默认发布说明', error)
    releaseContent = '更多新功能现已支持，详细更新日志请查看发布页面。'
  }

  const content = formatTelegramMessage({
    version,
    buildType,
    downloadUrl,
    updateLogs: releaseContent,
    repository,
    isAutobuild,
  })

  try {
    // Send oversized changelogs as sequential chunks so the Telegram
    // API never rejects a message longer than 4096 characters.
    const chunks = splitTelegramMessage(content)
    for (const chunk of chunks) {
      await sendTelegramMessage(chatId, chunk, repository, version)
    }
    log_success(`✅ Telegram 通知发送成功到 ${chatId}`)
  } catch (error) {
    log_error(
      `❌ Telegram 通知发送失败到 ${chatId}:`,
      error.response?.data || error.message,
    )
    process.exit(1)
  }
}

sendTelegramNotification().catch((error) => {
  log_error('脚本执行失败:', error?.message || 'unknown error')
  process.exit(1)
})
