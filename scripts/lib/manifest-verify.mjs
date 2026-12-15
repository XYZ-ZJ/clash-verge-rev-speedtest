import { Buffer } from 'node:buffer'
import { createHash } from 'node:crypto'
import fs from 'node:fs'
import fsp from 'node:fs/promises'
import path from 'node:path'
import process from 'node:process'

/**
 * Shared SHA-256 verification helpers for supply-chain pinned downloads.
 *
 * Every external binary/resource consumed by `scripts/prebuild.mjs` is pinned
 * to an exact version, URL, and SHA-256 digest in `scripts/sidecars.manifest.json`.
 * These helpers enforce that contract: a file whose digest does not match the
 * manifest is never trusted and is removed instead.
 */

const SHA256_RE = /^[0-9a-fA-F]{64}$/

const BINARY_SECTIONS = ['mihomo', 'mihomoAlpha', 'clashVergeServiceIpc']

// Resources whose URLs must be pinned to an immutable commit/tag (no `latest`).
const PINNED_RESOURCE_KEYS = [
  'Country.mmdb',
  'ASN.mmdb',
  'geosite.dat',
  'geoip.dat',
]

/**
 * Streams the file and returns its lowercase hex SHA-256 digest.
 */
export async function computeFileSha256(filePath) {
  const hash = createHash('sha256')
  await new Promise((resolve, reject) => {
    const stream = fs.createReadStream(filePath)
    stream.on('data', (chunk) => hash.update(chunk))
    stream.on('error', reject)
    stream.on('end', resolve)
  })
  return hash.digest('hex')
}

/**
 * Validates that `expected` is a 64-character hex SHA-256 digest.
 * Throws when the digest is malformed.
 */
export function assertValidSha256(expected) {
  if (typeof expected !== 'string' || !SHA256_RE.test(expected)) {
    throw new Error(
      `Invalid SHA-256 digest "${expected}": expected 64 hexadecimal characters`,
    )
  }
  return expected
}

/**
 * Verifies a file against an expected SHA-256 digest.
 *
 * If the expected digest is invalid or the file content does not match, the
 * file is deleted immediately (it can no longer be trusted) and an Error
 * detailing expected vs actual is thrown.
 */
export async function verifyFileSha256(filePath, expectedSha256) {
  try {
    assertValidSha256(expectedSha256)
  } catch (err) {
    await fsp.rm(filePath, { force: true })
    throw err
  }
  const actual = await computeFileSha256(filePath)
  if (actual !== expectedSha256.toLowerCase()) {
    await fsp.rm(filePath, { force: true })
    throw new Error(
      `SHA-256 mismatch for ${filePath}: expected ${expectedSha256.toLowerCase()}, got ${actual}. The unverified file was removed.`,
    )
  }
  return actual
}

function assertMagicBytes(buf, filePath) {
  const ext = path.extname(filePath).toLowerCase()
  if (ext === '.gz' || ext === '.tgz') {
    if (!(buf[0] === 0x1f && buf[1] === 0x8b)) {
      throw new Error(
        `Downloaded file for ${filePath} is not a valid gzip (magic mismatch).`,
      )
    }
  } else if (ext === '.zip') {
    if (!(buf[0] === 0x50 && buf[1] === 0x4b)) {
      throw new Error(
        `Downloaded file for ${filePath} is not a valid zip (magic mismatch).`,
      )
    }
  }
}

async function defaultFetcher(url) {
  const response = await fetch(url, { method: 'GET' })
  if (!response.ok) {
    throw new Error(`Failed to download ${url}: status ${response.status}`)
  }
  return Buffer.from(await response.arrayBuffer())
}

/**
 * Downloads `url` into a temporary file next to `outPath`, verifies its
 * SHA-256 against `expectedSha256` (plus a magic-byte check for
 * `.gz`/`.tgz`/`.zip` payloads), and only then renames it to `outPath`.
 *
 * On any mismatch the temporary file is deleted and `outPath` is never
 * created or overwritten. `fetcher` is injectable for tests; it must return
 * the payload bytes for the given URL.
 */
export async function downloadAndVerifyFile(
  url,
  outPath,
  expectedSha256,
  fetcher = defaultFetcher,
) {
  assertValidSha256(expectedSha256)

  const buf = Buffer.from(await fetcher(url))
  if (buf.length === 0) {
    throw new Error(`Downloaded empty payload for ${url}`)
  }
  assertMagicBytes(buf, outPath)

  const tmpPath = `${outPath}.download.${process.pid}`
  try {
    await fsp.mkdir(path.dirname(outPath), { recursive: true })
    await fsp.writeFile(tmpPath, buf)
    await verifyFileSha256(tmpPath, expectedSha256)
    await fsp.rename(tmpPath, outPath)
  } catch (err) {
    await fsp.rm(tmpPath, { force: true }).catch(() => {})
    throw err
  }
  return outPath
}

function assertPinnedAsset(asset, label, requirePinnedUrl) {
  if (!asset || typeof asset !== 'object') {
    throw new Error(`Manifest entry "${label}" must be an object`)
  }
  if (typeof asset.url !== 'string' || !asset.url) {
    throw new Error(`Manifest entry "${label}" is missing a url`)
  }
  if (requirePinnedUrl && /latest/i.test(asset.url)) {
    throw new Error(
      `Manifest entry "${label}" must use a pinned URL without "latest": ${asset.url}`,
    )
  }
  assertValidSha256(asset.sha256)
}

/**
 * Validates the structure of a parsed `scripts/sidecars.manifest.json`.
 */
export function validateSidecarManifest(manifest) {
  if (!manifest || typeof manifest !== 'object') {
    throw new Error('Sidecar manifest must be a JSON object')
  }
  for (const section of BINARY_SECTIONS) {
    const entry = manifest[section]
    if (!entry || typeof entry !== 'object') {
      throw new Error(`Sidecar manifest is missing the "${section}" section`)
    }
    if (typeof entry.version !== 'string' || !entry.version) {
      throw new Error(
        `Sidecar manifest section "${section}" is missing a version`,
      )
    }
    if (/latest/i.test(entry.version)) {
      throw new Error(
        `Sidecar manifest section "${section}" must pin an exact version, got "${entry.version}"`,
      )
    }
    if (!entry.assets || typeof entry.assets !== 'object') {
      throw new Error(`Sidecar manifest section "${section}" is missing assets`)
    }
    for (const [key, asset] of Object.entries(entry.assets)) {
      assertPinnedAsset(asset, `${section}.assets.${key}`, true)
    }
  }
  const resources = manifest.resources
  if (!resources || typeof resources !== 'object') {
    throw new Error('Sidecar manifest is missing the "resources" section')
  }
  for (const [name, resource] of Object.entries(resources)) {
    if (!resource || typeof resource !== 'object') {
      throw new Error(`Manifest resource "${name}" must be an object`)
    }
    if (
      typeof resource.url !== 'string' &&
      typeof resource.urlTemplate !== 'string'
    ) {
      throw new Error(`Manifest resource "${name}" is missing a url`)
    }
    if (typeof resource.sha256 === 'string') {
      assertValidSha256(resource.sha256)
    } else if (
      resource.sha256 &&
      typeof resource.sha256 === 'object' &&
      Array.isArray(resource.architectures) &&
      resource.architectures.length > 0
    ) {
      for (const arch of resource.architectures) {
        assertValidSha256(resource.sha256[arch])
      }
    } else {
      throw new Error(
        `Manifest resource "${name}" must declare a valid SHA-256 digest`,
      )
    }
    if (
      PINNED_RESOURCE_KEYS.includes(name) &&
      typeof resource.url === 'string' &&
      /latest/i.test(resource.url)
    ) {
      throw new Error(
        `Manifest resource "${name}" must use a pinned URL without "latest": ${resource.url}`,
      )
    }
  }
  return manifest
}

/**
 * Reads and validates `scripts/sidecars.manifest.json`.
 */
export function loadSidecarManifest(manifestPath) {
  let raw
  try {
    raw = fs.readFileSync(manifestPath, 'utf-8')
  } catch (err) {
    throw new Error(
      `Failed to read sidecar manifest ${manifestPath}: ${err.message}`,
      { cause: err },
    )
  }
  let manifest
  try {
    manifest = JSON.parse(raw)
  } catch (err) {
    throw new Error(
      `Invalid JSON in sidecar manifest ${manifestPath}: ${err.message}`,
      { cause: err },
    )
  }
  return validateSidecarManifest(manifest)
}
