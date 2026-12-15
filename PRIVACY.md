# Privacy Policy

**Applies to:** the Clash Verge Rev desktop application for Windows, macOS and
Linux, distributed from
<https://github.com/XYZ-ZJ/clash-verge-rev-speedtest/releases>.

**Last updated:** 2026-12-15

Clash Verge Rev is a free and open-source graphical client for the
[mihomo](https://github.com/MetaCubeX/mihomo) proxy core, maintained by
volunteers. The project has no company behind it, no user accounts, and no
server of its own that the application talks to.

## 1. Summary

- The project **collects nothing**. There is no telemetry, no analytics, no
  crash or usage reporting, no advertising or tracking SDK, and no registration.
  No data of any kind is sent to the maintainers or to infrastructure operated
  by this project.
- Your configuration, credentials and logs are stored **only on your own
  device**, in local files you can inspect, back up or delete at any time
  (Section 3).
- The application connects only to endpoints that you configure (proxy servers,
  subscription URLs, backup server) or to the third-party services listed in
  Section 4. None of them are operated by this project.
- By default, only the **application update check** (Section 4.3) connects
  automatically on startup unless disabled. The homepage **IP information card**
  and **DNS leak card** (Section 4.5), as well as the **speed test**
  (Section 4.6), are **user-initiated by default** and do not query external
  endpoints automatically unless you explicitly turn on auto-refresh for those
  cards. Both are described below, and Section 6 explains how to control them.

## 2. Who is responsible

The Clash Verge Rev maintainers, reachable through the project's issue tracker
at <https://github.com/XYZ-ZJ/clash-verge-rev-speedtest/issues>. Because the
application performs no data collection, there is no data controller
relationship, no processing agreement, and no data to request or erase from us.

## 3. Data stored on your device

All application data lives in a single directory:

| Platform | Location |
| --- | --- |
| Windows | `%APPDATA%\io.github.clash-verge-rev.clash-verge-rev` |
| macOS | `~/Library/Application Support/io.github.clash-verge-rev.clash-verge-rev` |
| Linux | `$XDG_DATA_HOME/io.github.clash-verge-rev.clash-verge-rev` (usually `~/.local/share/…`) |

It contains:

- `verge.yaml` — application settings. If you configure WebDAV backup,
  `webdav_url`, `webdav_username` and `webdav_password` are stored locally
  encrypted with AES-256-GCM (`aes-gcm`), while general settings remain local
  configuration fields.
- `ip-risk-keys.json` — optional API keys you enter for the IP risk query
  service (BYOK), stored locally encrypted with AES-256-GCM.
- `config.yaml`, `profiles.yaml` and `profiles/` — your proxy configuration and
  downloaded subscriptions. These normally contain **subscription URLs (which
  often embed a personal token), proxy server addresses, ports, passwords and
  UUIDs**.
- `logs/` and `service-logs/` — application and privileged-service logs. Core
  logs can contain requested domain names, IP addresses and connection metadata,
  depending on the log level you select.
- Core runtime files (for example mihomo's `cache.db` and GeoIP/GeoSite
  databases) used by the proxy core.

None of this leaves your device unless you enable WebDAV backup (Section 4.10),
export a backup yourself, or attach these files to a bug report.

Application logs are deleted automatically after a retention period you choose
in *Settings → Miscellaneous → Auto Log Clean* (default: 7 days; `Never Clean` keeps
them indefinitely). Uninstalling the application and removing the directory
above deletes everything else.

**When reporting a bug**, review logs and configuration before attaching them:
they may reveal your proxy servers, subscription tokens and browsing
destinations.

## 4. Network connections the application makes

### 4.1 Proxy traffic

Traffic you route through the application is handled by the bundled mihomo core
and goes to the proxy servers **you** configured. It is not inspected, recorded
or forwarded anywhere by this project. Your proxy provider can see this traffic
to the extent any proxy operator can; their privacy policy applies.

### 4.2 Subscription (profile) updates

When you add a remote profile, the application downloads it from the URL you
supplied, sending a `User-Agent` of `clash-verge/v<version>` unless you set a
different one for that profile. If you enable automatic updates for a profile,
this request repeats on the interval you choose. The subscription provider sees
your IP address and this request; it is the same request your browser would
make. Requests can be sent directly, through the system proxy, or through the
application's own proxy port, as configured per profile.

### 4.3 Application update check — *enabled by default*

On startup the application asks whether a newer release exists, in order, from:

- `https://update.hwdns.net/…` and `https://gh-proxy.org/…` (third-party GitHub
  mirrors, used for reachability in restricted networks)
- `https://github.com/XYZ-ZJ/clash-verge-rev-speedtest/releases/…`

The request carries only what any HTTP request carries: your IP address, the
`User-Agent` and the requested file. No identifier is generated or sent, and no
result is reported back to the project. Downloaded updates are verified against
a Minisign public key compiled into the application.

Disable it in *Settings → Miscellaneous → Auto Check Update*.

### 4.4 Proxy core update — *user-initiated*

Updating the mihomo core downloads it from GitHub Releases
(`https://github.com/MetaCubeX/mihomo/releases/…`) only when you start the
update.

### 4.5 IP information card and network diagnostic services — *user-initiated by default*

The Home page IP information card and the IP Detail modal do **not** query any
external endpoint until you confirm the one-time privacy notice. No egress
probe or IP risk query runs before you click one of the consent buttons
("Allow Egress + Risk Scoring" or "Allow Egress Only").

After consent, the following endpoints may be contacted:
- **Egress probes (Rust backend, `feat/egress.rs`):** `https://api.ipify.org`,
  `https://api64.ipify.org`, `https://4.ipw.cn`, `https://6.ipw.cn`,
  `https://api.bilibili.com/x/web-interface/zone`, `https://myip.ipip.net`,
  `https://ipinfo.io`, `https://api.ip.sb`, `https://ipwho.is`,
  `https://api.ipapi.is`, `https://ipinfo.check.place`,
  `https://speed.cloudflare.com/meta`, and `https://1.1.1.1/cdn-cgi/trace`.
- **WebRTC STUN discovery:** `stun:stun.cloudflare.com:3478` and
  `stun:stun.google.com:19302`. Cloudflare Turnstile checks were removed.
- **Detailed IP lookup & fraud/risk scoring (optional, only when risk scoring
  is enabled):** the Rust backend queries up to five risk sources —
  `api.ip2location.io`, `scamalytics.com`, `api.ipapi.is`,
  `api.abuseipdb.com`, and optionally `api.db-ip.com` when you configure its
  BYOK key — via the `ipinfo.check.place` aggregator or direct official APIs
  when configured.
- **DNS Leak test (user-initiated unless auto-refresh enabled):** queries
  `https://{test_id}.bash.ws` and `https://bash.ws/dnsleak/test/{test_id}?json`
  from the mihomo process through the active proxy port.

Both the homepage card and the IP Detail modal are gated by the one-time
privacy confirmation before making any external probe; furthermore,
fraud/risk-scoring endpoints are controlled by the *Settings → Basic → IP
Risk Query* toggle, so choosing basic egress-only or turning risk queries off
disables third-party risk-scoring requests completely.

After consent, queries are sent when you click refresh on a card, or about
every 5 minutes only if you explicitly enable the card's auto-refresh switch
while the card is visible and the window is shown.

By design these services see and return the IP address the request came from —
that is the feature. If a proxy is active, they see the proxy's address.
Each service is operated by an independent third party under its own privacy
policy; the project has no agreement with any of them. Leave auto-refresh off if
you only want manual checks.

### 4.6 Network speed test — *user-initiated*

When you click to run a speed test on the Home dashboard, the Rust backend sends
probe, download and upload test traffic strictly through your local mihomo proxy
port to `https://speed.cloudflare.com/__down` and
`https://speed.cloudflare.com/__up`. It runs only when you start a test.

### 4.7 Latency tests — *user-initiated*

Testing a proxy or group sends an HTTP request through that proxy to
`http://cp.cloudflare.com/generate_204`, or to the test URL you configure.

### 4.8 Streaming availability test — *user-initiated*

The unlock test sends requests through your local proxy port to the streaming
and AI services being tested: Netflix, Disney+, YouTube, Spotify,
OpenAI/ChatGPT, Microsoft Copilot, Reddit, Instagram, Meta AI, Amazon Prime
Video, Bilibili, Bahamut, Claude and Gemini. It runs only when you start it,
and only through the proxy you have selected.

### 4.9 DNS

The default generated DNS settings use public overseas resolvers (`1.1.1.1`,
`8.8.4.4`, `9.9.9.9`, `8.8.8.8`, `2606:4700:4700::1111`, `2001:4860:4860::8888`,
`https://1.1.1.1/dns-query`, `https://dns.google/dns-query`), and your proxy
configuration may define others. Resolvers see the domain names being
resolved. You can change or replace them in the DNS settings and in your own
configuration.

### 4.10 WebDAV backup — *disabled until you configure it*

If you set up backup, the application uploads a ZIP archive to the WebDAV server
you specify. The archive contains your profiles, icons, `profiles.yaml`,
`config.yaml`, the DNS configuration and `verge.yaml`; **WebDAV credentials are stripped from
`verge.yaml` before upload, but proxy servers, passwords and subscription URLs
inside your profiles are not**. Treat a backup as sensitive and use a server you
trust. Backups are only transferred to that server.

### 4.11 Local listeners

The proxy ports and the internal control port bind to `127.0.0.1` only. They are
not exposed to your network unless you deliberately configure the core to allow
LAN access.

### 4.12 Local MCP service — *disabled by default*

The built-in MCP (Model Context Protocol) service for AI-agent integration is
off by default. When you enable it, it binds strictly to `127.0.0.1` (port
`28890` by default) and is not exposed to your network.

- Authentication defaults to a Bearer token stored in `mcp-secret.json`
  (encrypted on disk). `mcp-instance.json` is written only when **Bridge Token
  Discovery** is explicitly enabled.
- Read operations redact credentials from profiles and URLs. `HighRisk` tools
  require explicit opt-in; the No-Key (`none`) mode allows Read-only tools
  only. Configuration patches are validated against a whitelist and create
  local backups before applying, with automatic rollback on failure.

## 5. Third-party components and services

The application bundles or depends on software with its own behaviour and
policies:

- **mihomo (Clash.Meta) core** — <https://github.com/MetaCubeX/mihomo>.
  Performs the actual proxying and DNS resolution.
- **Tauri and the system WebView** — the user interface renders in the
  operating system's web engine: Microsoft Edge WebView2 on Windows (subject to
  the [Microsoft Privacy Statement](https://privacy.microsoft.com/privacystatement)),
  WKWebView on macOS, WebKitGTK on Linux.
- **External dashboards** — opening a web dashboard (metacubexd, Yacd, Zash
  Board) loads a third-party site in your browser; it then talks to your local
  core.
- **GitHub** — hosts the source, releases and update metadata; it sees download
  requests, and anything you post in issues is public.
- **Your proxy and subscription providers**, and any WebDAV or DNS provider you
  configure, are independent of this project and govern their own data handling.

## 6. Your controls

- *Settings → Miscellaneous → Auto Check Update* — turn off the update check.
- *Settings → Miscellaneous → Auto Log Clean* — set log retention, or `Never Clean`.
- Per-profile update interval — turn off automatic subscription refresh.
- WebDAV backup is inactive until you enter server details, and can be cleared
  at any time.
- The IP information and DNS leak cards are manual by default and only query
  automatically when you turn on their auto-refresh toggle while visible
  (Section 4.5).
- *Settings → Basic → IP Risk Query* — turn off third-party IP risk-scoring
  requests completely (Section 4.5).
- *Settings → Basic → MCP Service (AI Integration)* — disable the local MCP
  service, or manage *Allow High-Risk Operations* and *Bridge Token Discovery*
  (Section 4.12).
- Everything else is a plain file on your disk: delete the application data
  directory to remove all stored data.

## 7. Children

The application is a network tool with no content directed at children and no
data collection of any kind.

## 8. Changes

Changes to this policy are made in the repository and are visible in its Git
history. The date at the top reflects the most recent change.

## 9. Contact

Open an issue at
<https://github.com/XYZ-ZJ/clash-verge-rev-speedtest/issues>. Please do not
include logs or configuration files containing credentials in public issues.
