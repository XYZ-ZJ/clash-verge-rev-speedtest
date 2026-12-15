import assert from 'node:assert/strict'
import { createHash } from 'node:crypto'
import fs from 'node:fs'
import fsp from 'node:fs/promises'
import os from 'node:os'
import path from 'node:path'
import test from 'node:test'
import { fileURLToPath } from 'node:url'

import {
  assertValidSha256,
  computeFileSha256,
  downloadAndVerifyFile,
  loadSidecarManifest,
  verifyFileSha256,
} from './lib/manifest-verify.mjs'

const MANIFEST_PATH = path.join(
  path.dirname(fileURLToPath(import.meta.url)),
  'sidecars.manifest.json',
)

function sha256Hex(content) {
  return createHash('sha256').update(content).digest('hex')
}

async function makeTempDir() {
  return fsp.mkdtemp(path.join(os.tmpdir(), 'manifest-verify-'))
}

test('verifyFileSha256 succeeds when the file matches the expected digest', async () => {
  const dir = await makeTempDir()
  const filePath = path.join(dir, 'payload.bin')
  const content = Buffer.from('clash-verge supply chain test payload')
  await fsp.writeFile(filePath, content)

  const expected = sha256Hex(content)
  const actual = await verifyFileSha256(filePath, expected)

  assert.equal(actual, expected)
  assert.ok(fs.existsSync(filePath), 'verified file must be kept')
  await fsp.rm(dir, { recursive: true, force: true })
})

test('verifyFileSha256 throws and deletes the file when content is tampered', async () => {
  const dir = await makeTempDir()
  const filePath = path.join(dir, 'payload.bin')
  await fsp.writeFile(filePath, Buffer.from('original content'))

  const tamperedDigest = sha256Hex('completely different content')
  await assert.rejects(
    () => verifyFileSha256(filePath, tamperedDigest),
    /SHA-256 mismatch/,
  )
  assert.ok(
    !fs.existsSync(filePath),
    'unverified file must be deleted immediately',
  )
  await fsp.rm(dir, { recursive: true, force: true })
})

test('verifyFileSha256 throws and deletes the file when the digest is invalid', async () => {
  const dir = await makeTempDir()
  const filePath = path.join(dir, 'payload.bin')
  await fsp.writeFile(filePath, Buffer.from('some content'))

  await assert.rejects(
    () => verifyFileSha256(filePath, 'not-a-valid-sha256'),
    /Invalid SHA-256 digest/,
  )
  assert.ok(
    !fs.existsSync(filePath),
    'file with invalid expected digest must be deleted',
  )
  await fsp.rm(dir, { recursive: true, force: true })
})

test('computeFileSha256 returns the lowercase hex digest', async () => {
  const dir = await makeTempDir()
  const filePath = path.join(dir, 'payload.bin')
  const content = Buffer.from('digest check')
  await fsp.writeFile(filePath, content)

  const digest = await computeFileSha256(filePath)
  assert.equal(digest, sha256Hex(content))
  assert.match(digest, /^[0-9a-f]{64}$/)
  await fsp.rm(dir, { recursive: true, force: true })
})

test('downloadAndVerifyFile fails and leaves no temp file when bytes do not match', async () => {
  const dir = await makeTempDir()
  const outPath = path.join(dir, 'archive.zip')
  const expectedSha256 = sha256Hex('the real payload')
  // Valid zip magic bytes, but content whose digest does not match.
  const tamperedBytes = Buffer.concat([
    Buffer.from([0x50, 0x4b, 0x03, 0x04]),
    Buffer.from('tampered payload that does not match'),
  ])

  await assert.rejects(
    () =>
      downloadAndVerifyFile(
        'https://example.invalid/archive.zip',
        outPath,
        expectedSha256,
        async () => tamperedBytes,
      ),
    /SHA-256 mismatch/,
  )

  assert.ok(!fs.existsSync(outPath), 'outPath must not be created on mismatch')
  const leftovers = (await fsp.readdir(dir)).filter((f) =>
    f.includes('.download.'),
  )
  assert.deepEqual(leftovers, [], 'temp download files must be cleaned up')
  await fsp.rm(dir, { recursive: true, force: true })
})

test('downloadAndVerifyFile writes outPath when the digest matches', async () => {
  const dir = await makeTempDir()
  const outPath = path.join(dir, 'archive.zip')
  const content = Buffer.from([0x50, 0x4b, 0x03, 0x04, ...Buffer.from('zip')])
  const expectedSha256 = sha256Hex(content)

  await downloadAndVerifyFile(
    'https://example.invalid/archive.zip',
    outPath,
    expectedSha256,
    async () => content,
  )

  assert.ok(fs.existsSync(outPath))
  const written = await fsp.readFile(outPath)
  assert.deepEqual(written, content)
  await fsp.rm(dir, { recursive: true, force: true })
})

test('sidecars.manifest.json passes validation', () => {
  const manifest = loadSidecarManifest(MANIFEST_PATH)

  for (const section of ['mihomo', 'mihomoAlpha', 'clashVergeServiceIpc']) {
    const entry = manifest[section]
    assert.ok(entry.version, `${section} must pin a version`)
    assert.doesNotMatch(entry.version, /latest/i)
    for (const [key, asset] of Object.entries(entry.assets)) {
      assertValidSha256(asset.sha256)
      assert.doesNotMatch(
        asset.url,
        /latest/i,
        `${section}.assets.${key} must use a pinned URL`,
      )
    }
  }

  for (const name of ['Country.mmdb', 'ASN.mmdb', 'geosite.dat', 'geoip.dat']) {
    const resource = manifest.resources[name]
    assertValidSha256(resource.sha256)
    assert.doesNotMatch(
      resource.url,
      /latest/i,
      `resource ${name} must use a pinned URL`,
    )
  }

  const webview2 = manifest.resources.webview2
  assert.ok(webview2.version && !/latest/i.test(webview2.version))
  for (const arch of webview2.architectures) {
    assertValidSha256(webview2.sha256[arch])
  }
})
