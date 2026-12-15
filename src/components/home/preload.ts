export const preloadSpeedTestCard = () =>
  import('@/components/home/network-speed-test-card').then((module) => ({
    default: module.NetworkSpeedTestCard,
  }))
export const preloadTestCard = () =>
  import('@/components/home/test-card').then((module) => ({
    default: module.TestCard,
  }))
export const preloadIpInfoCard = () =>
  import('@/components/home/ip-info-card').then((module) => ({
    default: module.IpInfoCard,
  }))
export const preloadDnsLeakCard = () =>
  import('@/components/home/dns-leak-card').then((module) => ({
    default: module.DnsLeakCard,
  }))
export const preloadClashInfoCard = () =>
  import('@/components/home/clash-info-card').then((module) => ({
    default: module.ClashInfoCard,
  }))
export const preloadSystemInfoCard = () =>
  import('@/components/home/system-info-card').then((module) => ({
    default: module.SystemInfoCard,
  }))

// Optional home cards that can be preloaded, keyed by their settings flag.
const OPTIONAL_HOME_CARDS: Record<string, () => Promise<unknown>> = {
  speedtest: preloadSpeedTestCard,
  test: preloadTestCard,
  ip: preloadIpInfoCard,
  dnsleak: preloadDnsLeakCard,
  clashinfo: preloadClashInfoCard,
  systeminfo: preloadSystemInfoCard,
}

// Used by bootstrap to initiate optional card imports without blocking render.
// Defers the dynamic imports to browser idle time so startup JS parse/CPU is
// not competing with the first paint; only enabled cards are preloaded when
// the caller knows which ones are active.
export const preloadHomePageCards = (
  enabledCards?: Record<string, boolean>,
): void => {
  const run = () => {
    void Promise.all(
      Object.entries(OPTIONAL_HOME_CARDS)
        .filter(([key]) => !enabledCards || enabledCards[key])
        .map(([, preload]) => preload().catch(() => {})),
    )
  }

  if (
    typeof window !== 'undefined' &&
    typeof window.requestIdleCallback === 'function'
  ) {
    window.requestIdleCallback(run, { timeout: 2000 })
  } else {
    setTimeout(run, 150)
  }
}
