/**
 * Pure version parsing and text-updating helpers shared by
 * `scripts/release-version.mjs` and the release script unit tests.
 *
 * All `update*` functions take the raw file content as a string and return
 * the updated content as a string. They never touch the filesystem, which
 * keeps them easy to unit test.
 */

/** Strips a leading `v` prefix from a version string. */
function stripVersionPrefix(version) {
  return version.startsWith('v') ? version.slice(1) : version
}

/**
 * Returns true when `version` is a valid semver version, optionally
 * prefixed with `v`, optionally followed by an alpha/beta/rc tag or a
 * `+build` metadata suffix.
 */
export function isValidVersion(version) {
  return /^v?\d+\.\d+\.\d+(-(alpha|beta|rc)(\.\d+)?)?(\+[a-zA-Z0-9-]+(\.[a-zA-Z0-9-]+)*)?$/i.test(
    version,
  )
}

/** Ensures the version string carries the `v` prefix used by git tags. */
export function normalizeVersion(version) {
  return version.startsWith('v') ? version : `v${version}`
}

/**
 * Extracts the base semver version by removing pre-release tags
 * (alpha/beta/rc) and `+build` metadata suffixes.
 */
export function getBaseVersion(version) {
  let base = version.replace(/-(alpha|beta|rc)(\.\d+)?/i, '')
  base = base.replace(/\+[a-zA-Z0-9-]+(\.[a-zA-Z0-9-]+)*/g, '')
  return base
}

/**
 * Updates the top-level `"version"` field in `package.json` content.
 * Throws when no version field is found.
 */
export function updatePackageJsonText(content, newVersion) {
  const versionWithoutV = stripVersionPrefix(newVersion)
  const updated = content.replace(
    /^(\s*"version"\s*:\s*)"[^"]+"/m,
    `$1"${versionWithoutV}"`,
  )

  if (updated === content) {
    throw new Error('version field was not found in package.json')
  }

  return updated
}

/**
 * Updates the `version` field inside the `[package]` section of Cargo.toml
 * content. Section headers are parsed line-by-line so `version = "..."`
 * entries in other tables (e.g. `[dependencies]`) are never touched.
 * Throws when the `[package]` section has no version field.
 */
export function updateCargoTomlPackageVersion(content, newVersion) {
  const versionWithoutV = stripVersionPrefix(newVersion)
  let inPackageSection = false
  let replaced = false

  const updated = content
    .split('\n')
    .map((line) => {
      const trimmed = line.trim()
      if (trimmed.startsWith('[') && trimmed.endsWith(']')) {
        inPackageSection = trimmed === '[package]'
        return line
      }
      if (
        inPackageSection &&
        !replaced &&
        trimmed.startsWith('version') &&
        /=/.test(trimmed)
      ) {
        replaced = true
        return line.replace(
          /version\s*=\s*"[^"]+"/,
          `version = "${versionWithoutV}"`,
        )
      }
      return line
    })
    .join('\n')

  if (!replaced) {
    throw new Error('version field was not found in the [package] section')
  }

  return updated
}

/**
 * Updates the version of the `name = "clash-verge"` package entry in
 * Cargo.lock content. Throws when the entry is not found.
 */
export function updateCargoLockPackageVersion(content, newVersion) {
  const versionWithoutV = stripVersionPrefix(newVersion)
  const packageVersionPattern =
    /(\[\[package\]\]\r?\nname = "clash-verge"\r?\nversion = )"[^"]+"/

  const updated = content.replace(
    packageVersionPattern,
    `$1"${versionWithoutV}"`,
  )

  if (updated === content) {
    throw new Error('clash-verge package entry was not found in Cargo.lock')
  }

  return updated
}

/**
 * Updates the top-level `"version"` property in tauri.conf.json content.
 * The content is validated as JSON first; throws when the JSON is invalid
 * or the top-level version property is missing.
 */
export function updateTauriConfigText(content, newVersion) {
  const tauriConfig = JSON.parse(content)
  if (
    typeof tauriConfig !== 'object' ||
    tauriConfig === null ||
    !('version' in tauriConfig)
  ) {
    throw new Error('version field was not found in tauri.conf.json')
  }

  const versionWithoutV = stripVersionPrefix(newVersion)
  const updated = content.replace(
    /^(\s*"version"\s*:\s*)"[^"]+"/m,
    `$1"${versionWithoutV}"`,
  )

  if (updated === content) {
    throw new Error('version field was not found in tauri.conf.json')
  }

  return updated
}
