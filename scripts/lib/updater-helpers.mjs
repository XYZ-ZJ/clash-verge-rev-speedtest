/**
 * Shared helpers for the release updater scripts
 * (`scripts/updater.mjs` and `scripts/updater-fixed-webview2.mjs`).
 *
 * These helpers are side-effect free with respect to repository state:
 * `fetchSignature` only reads a remote file and `upsertReleaseAsset`
 * replaces a release asset with the same name.
 */

/**
 * Fetches the text content of a release asset signature file.
 * Uses native `fetch` with a 15s timeout and throws on non-OK responses.
 */
export async function fetchSignature(url) {
  const response = await fetch(url, {
    method: 'GET',
    headers: { 'Content-Type': 'application/octet-stream' },
    signal: AbortSignal.timeout(15000),
  })
  if (!response.ok) {
    throw new Error(`Failed to fetch signature ${url}: ${response.status}`)
  }

  return response.text()
}

/**
 * Creates or replaces a release asset. Any existing asset with the same
 * name is deleted first, then the new asset is uploaded.
 */
export async function upsertReleaseAsset({
  github,
  owner,
  repo,
  releaseId,
  assetName,
  data,
  contentType = 'application/json',
}) {
  const { data: assets } = await github.rest.repos.listReleaseAssets({
    owner,
    repo,
    release_id: releaseId,
    per_page: 100,
  })

  for (const asset of assets) {
    if (asset.name === assetName) {
      await github.rest.repos.deleteReleaseAsset({
        owner,
        repo,
        asset_id: asset.id,
      })
    }
  }

  await github.rest.repos.uploadReleaseAsset({
    owner,
    repo,
    release_id: releaseId,
    name: assetName,
    data,
    headers: { 'content-type': contentType },
  })
}
