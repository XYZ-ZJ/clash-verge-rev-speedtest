import assert from 'node:assert/strict'
import { describe, it } from 'node:test'

import {
  escapeTelegramHtml,
  formatTelegramMessage,
  splitTelegramMessage,
} from './lib/telegram-helpers.mjs'
import {
  getBaseVersion,
  isValidVersion,
  normalizeVersion,
  updateCargoLockPackageVersion,
  updateCargoTomlPackageVersion,
  updatePackageJsonText,
  updateTauriConfigText,
} from './lib/version-helpers.mjs'

describe('version validation and normalization', () => {
  it('accepts valid versions', () => {
    assert.ok(isValidVersion('1.2.3'))
    assert.ok(isValidVersion('v1.2.3'))
    assert.ok(isValidVersion('1.2.3-beta'))
    assert.ok(isValidVersion('1.2.3-beta.1'))
    assert.ok(isValidVersion('1.2.3+autobuild.2406101530'))
    assert.ok(isValidVersion('v1.2.3-rc.2+build.1'))
  })

  it('rejects invalid versions', () => {
    assert.ok(!isValidVersion('1.2'))
    assert.ok(!isValidVersion('latest'))
    assert.ok(!isValidVersion('v1.2'))
    assert.ok(!isValidVersion('1.2.3.4'))
    assert.ok(!isValidVersion(''))
  })

  it('normalizes versions with the v prefix', () => {
    assert.equal(normalizeVersion('1.2.3'), 'v1.2.3')
    assert.equal(normalizeVersion('v1.2.3'), 'v1.2.3')
  })

  it('extracts the base version', () => {
    assert.equal(getBaseVersion('v1.2.3'), 'v1.2.3')
    assert.equal(getBaseVersion('v1.2.3-beta'), 'v1.2.3')
    assert.equal(getBaseVersion('v1.2.3-rc.2'), 'v1.2.3')
    assert.equal(getBaseVersion('1.2.3+autobuild.2406101530'), '1.2.3')
    assert.equal(getBaseVersion('v1.2.3-beta+build.1'), 'v1.2.3')
  })
})

describe('updatePackageJsonText', () => {
  it('updates the version field and strips the v prefix', () => {
    const content = '{\n  "name": "clash-verge",\n  "version": "2.6.4"\n}'
    const updated = updatePackageJsonText(content, 'v2.7.0')
    assert.match(updated, /"version": "2\.7\.0"/)
    assert.ok(!updated.includes('2.6.4'))
  })

  it('throws when the version field is missing', () => {
    assert.throws(
      () => updatePackageJsonText('{\n  "name": "clash-verge"\n}', 'v1.0.0'),
      /version field was not found/,
    )
  })
})

describe('updateCargoTomlPackageVersion', () => {
  const cargoToml = `[package]
name = "clash-verge"
version = "2.6.4"
edition = "2024"

[dependencies]
tauri = { version = "2" }
serde = "1"

[features]
default = ["updater"]
`

  it('updates only the [package] version', () => {
    const updated = updateCargoTomlPackageVersion(cargoToml, 'v2.7.0')
    assert.match(updated, /\[package\][\s\S]*version = "2\.7\.0"/)
    // The [dependencies] table must stay untouched.
    assert.match(updated, /tauri = \{ version = "2" \}/)
    assert.ok(!updated.includes('version = "2.6.4"'))
  })

  it('throws when [package] has no version field', () => {
    const content = `[package]\nname = "clash-verge"\nedition = "2024"\n\n[dependencies]\nserde = "1"\n`
    assert.throws(
      () => updateCargoTomlPackageVersion(content, 'v1.0.0'),
      /version field was not found in the \[package\] section/,
    )
  })
})

describe('updateCargoLockPackageVersion', () => {
  it('updates only the clash-verge package entry', () => {
    const content = `# generated

[[package]]
name = "some-dep"
version = "1.0.0"

[[package]]
name = "clash-verge"
version = "2.6.4"

[[package]]
name = "another-dep"
version = "0.1.0"
`
    const updated = updateCargoLockPackageVersion(content, 'v2.7.0')
    assert.match(
      updated,
      /\[\[package\]\]\r?\nname = "clash-verge"\r?\nversion = "2\.7\.0"/,
    )
    assert.match(updated, /name = "some-dep"\r?\nversion = "1\.0\.0"/)
    assert.match(updated, /name = "another-dep"\r?\nversion = "0\.1\.0"/)
  })

  it('throws when the clash-verge entry is missing', () => {
    const content = `[[package]]\nname = "other"\nversion = "1.0.0"\n`
    assert.throws(
      () => updateCargoLockPackageVersion(content, 'v1.0.0'),
      /clash-verge package entry was not found/,
    )
  })
})

describe('updateTauriConfigText', () => {
  it('updates the top-level version property', () => {
    const content =
      '{\n  "productName": "clash-verge",\n  "version": "2.6.4",\n  "identifier": "io.clash.verge"\n}'
    const updated = updateTauriConfigText(content, 'v2.7.0')
    assert.match(updated, /"version": "2\.7\.0"/)
    assert.ok(JSON.parse(updated))
  })

  it('throws when the version property is missing', () => {
    assert.throws(
      () =>
        updateTauriConfigText('{\n  "productName": "clash-verge"\n}', 'v1.0.0'),
      /version field was not found/,
    )
  })

  it('throws when the content is not valid JSON', () => {
    assert.throws(() => updateTauriConfigText('{not json', 'v1.0.0'))
  })
})

describe('escapeTelegramHtml', () => {
  it('escapes ampersands, angle brackets', () => {
    assert.equal(escapeTelegramHtml('a & b < c > d'), 'a &amp; b &lt; c &gt; d')
  })

  it('leaves plain text untouched', () => {
    assert.equal(escapeTelegramHtml('Release 1.2.3'), 'Release 1.2.3')
  })
})

describe('formatTelegramMessage', () => {
  it('keeps intentional HTML tags and escapes dynamic fields', () => {
    const message = formatTelegramMessage({
      version: '1.2.3',
      buildType: '正式版',
      downloadUrl: 'https://example.com/download',
      updateLogs: '## Features\n- **New** stuff',
      repository: 'clash-verge-rev/clash-verge-rev',
      isAutobuild: false,
    })

    // Intentional tags are preserved.
    assert.ok(message.includes('<b>'))
    assert.ok(message.includes('<a href='))
    // Dynamic fields are rendered.
    assert.ok(message.includes('Clash Verge Rev 1.2.3'))
    assert.ok(message.includes('正式版'))
    assert.ok(message.includes('https://example.com/download'))
    assert.ok(message.includes('<b>Features</b>'))
    assert.ok(message.includes('<b>New</b>'))
  })

  it('escapes unsafe characters in dynamic fields', () => {
    const message = formatTelegramMessage({
      version: '1.2.3',
      buildType: 'A & B',
      downloadUrl: 'https://example.com/d?x=1&y=2',
      updateLogs: 'plain <script> text',
      repository: 'owner/repo',
      isAutobuild: true,
    })

    assert.ok(message.includes('A &amp; B'))
    assert.ok(message.includes('x=1&amp;y=2'))
    assert.ok(message.includes('&lt;script&gt;'))
    assert.ok(!message.includes('<script>'))
  })
})

describe('splitTelegramMessage', () => {
  it('keeps short messages as a single chunk', () => {
    const chunks = splitTelegramMessage('short message')
    assert.deepEqual(chunks, ['short message'])
  })

  it('never exceeds the 4096 character limit', () => {
    const longText = Array.from(
      { length: 200 },
      (_, i) => `Change number ${i} with some descriptive text.`,
    ).join('\n')
    const chunks = splitTelegramMessage(longText)

    assert.ok(chunks.length > 1)
    for (const chunk of chunks) {
      assert.ok(
        chunk.length <= 4096,
        `chunk length ${chunk.length} exceeds 4096`,
      )
    }
    // No content is lost when rejoining with newlines.
    assert.equal(chunks.join('\n'), longText)
  })

  it('hard-splits a single oversized line', () => {
    const chunks = splitTelegramMessage('x'.repeat(10000))
    assert.ok(chunks.length >= 3)
    for (const chunk of chunks) {
      assert.ok(chunk.length <= 4096)
    }
    assert.equal(chunks.join(''), 'x'.repeat(10000))
  })

  it('honors a custom maxLength', () => {
    const chunks = splitTelegramMessage('aaa\nbbb\nccc', 7)
    for (const chunk of chunks) {
      assert.ok(chunk.length <= 7)
    }
    assert.equal(chunks.join('\n'), 'aaa\nbbb\nccc')
  })
})
