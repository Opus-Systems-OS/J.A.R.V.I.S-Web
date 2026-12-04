# J.A.R.V.I.S. — web

Jarvis at **`https://jarvis.opustower.dev`**: a password-locked HUD that greets
you, listens for "Jarvis", answers in his Fish voice, and shows the whole of
Opus Systems OS — the fleet, the architecture (Quest 3, Mac apps, rig), usage
and credits — in one place.

It is a **thin client**, like every other Opus Systems client. Jarvis is a
`jarvis` Managed Agents session reached through the Opus Systems OS API; this
repo adds a password gate and a page.

```
browser ──> jarvis-web (droplet) ──/bff, own osk_ key──> api.opustower.dev ──> control plane ──> Managed Agents
  lock screen, HUD, voice            password gate, static page                                    └─ cloud sandbox
```

## Rules

- **The browser never holds a key.** It holds an unlock cookie (`__Host-jw`,
  HttpOnly, Secure, SameSite=Strict). `jarvis-web` adds this site's own `osk_`
  key on the way to the API.
- **`/bff` is an allowlist.** Only `me`, `fleet`, `rig`, `sessions`, `usage`,
  `voice`, `ops`, `sources`, `briefing` and `clients` are reachable. Key
  management and pairing never are, whatever scopes the `web` key has.
- **Every load starts locked.** Each unlock posts the passphrase, and that
  click is also the user gesture that lets Jarvis use the mic and speaker.
- **Brute force is bounded before hashing:** 5 failures per IP per 15 min,
- **Passkeys are the second step.** Add one from Systems > Defenses (Face ID /
  Touch ID via iCloud Keychain, or a security key); from then on that profile's
  password only earns a challenge and the passkey (user verification required)
  starts the session. Needs `PUBLIC_ORIGIN` to match the site (default
  `https://jarvis.opustower.dev`). Locked out: `jarvis-web passkeys-reset walker`
  on the droplet.
  30 per hour from everyone (Argon2id, constant-time verify).
- **Markup only through `html`.** The CSP enforces Trusted Types
  (`require-trusted-types-for 'script'; trusted-types jarvis`): the page's
  one policy lives in `web/src/html.ts` and only accepts what its `html`
  template built, escaping every value. Text from the API or the agent goes
  in with `textContent`. Never assign a string to `innerHTML`.
- **Nothing from another site.** `/auth`, `/web` and `/bff` refuse any
  request a browser marks `Sec-Fetch-Site: cross-site` or `same-site`, reads
  included, on top of the cookie's SameSite=Strict and the `x-jarvis` header.
- **`/mcp` is the one door with a token instead of the cookie.** A remote
  MCP server (Streamable HTTP) for Claude Duet at
  `https://jarvis.opustower.dev/mcp`, served only when `MCP_TOKEN_FILE` (a
  0400 Docker secret, at least 32 characters: `openssl rand -hex 32`) is set;
  callers send `Authorization: Bearer <token>`, compared in constant time.
  It acts as Mr. Walker with his key and a closed list of tools
  (`server/src/mcp.rs`, pinned by a test): fleet sessions (`list_agents`,
  `start_session`, `get_session`, `send_message`, `interrupt_session`,
  tagged `client: "duet"`), reminders, notes and tasks, and his Projects'
  files. Whoever holds the token can start `blueweb-client` (GitHub and
  Cloudflare credentials, $10 cap a session) and commit to his repos:
  rotate it by replacing the file and restarting.
- **An agent's file never renders here.** `/bff/v1/files/*/content` always
  goes out as an attachment under `Content-Security-Policy: sandbox`.
- **The honeypot bans until you lift it.** Trap paths (`/.env`, `/wp-*`,
  `*.php`, `/admin`, `/bff/v1/keys`, …), the canary passphrase in the fake
  `/.env`, and the lock form's hidden honey field all ban the address. A
  browser holding a valid unlock is never banned (and gets in even from a
  banned address). Only public addresses are banned: on the droplet every
  IPv6 visitor arrives as Docker's gateway `172.18.0.1`. Unban from **Systems → Defenses** or
  `docker compose exec jarvis-web jarvis-web unban <ip>`.
  Jarvis mentions any new bans in the greeting when you unlock.
- **Sessions:** 12 h at most, and 2 h unused locks them (`SESSION_IDLE_MINUTES`).
  **Lock all** in the top bar ends every browser unlocked as you.
- **Nothing secret is in this repository.** It is public. The password hash
  lives in the droplet's `.env`; each `osk_` key in its own 0400 Docker
  secret file (`WEB_API_KEY_FILE`), held in memory as a zeroizing secret.
- **Supply chain:** CI pins every action to a commit SHA, gives
  `packages: write` only to the image job, and fails on `cargo audit` or
  `npm audit --audit-level=high`.
- **Intel feeds come through here, from a fixed list.** The Intel tab's
  news wires and hazard feeds (Google News, NPR, BBC, CBS, ABC, Guardian,
  Al Jazeera, USGS, NASA EONET, CAL FIRE, InciWeb, NWS) are fetched by
  `jarvis-web`, never the browser, and cached for 5 min. A search
  only fills the query of fixed hosts (Google News, Wikipedia). Links
  must be http(s) and text is stripped of markup. Intel is every profile's.
  Search and Jarvis's briefs cover news and public-figure entries only:
  public role and record, never a private person's address, phone or family.
  The globe's live layers come the same way (`/web/intel/layer/{name}`,
  each cached for as long as its source allows): CelesTrak satellites
  (stations, brightest, military), OpenSky flights (cargo airlines picked
  out), adsb.lol military aircraft, Open-Meteo temperature and air quality,
  GDELT's machine-coded violent events (last two hours, city-level, linked
  to the report; noisy, so Jarvis checks before he briefs), Wikidata's
  military bases and spaceports (by service: air, navy, army, space), large
  airports (OurAirports, bundled) with a link out to LiveATC, and AISStream
  ships. Ships need a free AISStream key in `AISSTREAM_API_KEY_FILE`; without
  it that layer just says so.
  Traffic cameras come from three agencies' public feeds: Caltrans (stills,
  and live video on most), Maryland CHART (live video) and NYC DOT (stills).
  The page asks for a camera by its id; `jarvis-web` looks it up and relays
  that camera's still or HLS stream from the agency's own host (checked
  again after redirects, playlists must be relative), never storing or
  re-hosting it. Video is muted. The agencies' terms on relaying streams
  haven't been checked.
  Radio is links only: an airport opens its LiveATC page and a US news node
  its state's Broadcastify scanner listings, in a new tab. Neither site allows
  re-streaming its audio, so nothing is played or fetched here. An airport's
  equalizer reads the LiveATC tab you choose to share with the HUD (the
  browser's tab-share prompt, tab audio ticked; Chrome, Edge, Arc): the
  sound goes only into an analyser, never to the speakers, a server or a
  recording, and sharing stops when you leave the airport or the Intel tab.
  Each profile has a watchlist (`/web/watches`): a word, a place and radius,
  or both. The HUD holding the mic checks the feed every 5 min and speaks new
  matches; what was said is recorded here (14 days) so no two HUDs repeat it
  and the next unlock catches up on what came in while none was open.
- **Projects use each profile's own GitHub token.** `GITHUB_TOKEN_FILE`
  (Mr. Walker) and `GITHUB_POWERS_TOKEN_FILE` (Mr. Powers) hold classic
  tokens (`repo`, `read:org`), read only by `jarvis-web` and sent only to
  `api.github.com`. A profile sees its own account's repos and the
  Opus-Systems-OS org's, and can create a repo in either. A repo's files (its
  tree, up to 5,000 listed; any one up to 40 MB) are relayed one at a time
  as an attachment under `Content-Security-Policy: sandbox`, never rendered
  by the browser as a page: the tab reads the bytes and shows docs, code and
  3D models itself, as text nodes. A missing or empty token file just means
  "no GitHub yet". Jarvis projects (ones that live here) are kept per
  profile, each tied to its own conversation: Continue reopens it (or starts
  one and ties it), and a `[project]` line tells Jarvis which project he's in.
  Jarvis can list and read any project's files, and write or move a text
  file within a repo (`/web/projects/github/{owner}/{repo}/write`, `/move`,
  one commit each on the default branch, paths kept inside the repo), but
  only after he taps Approve on the change shown in full in the transcript.
  "Files by project" in the tab shows each project's files.
- **Directions come through here too.** Jarvis's `directions` tool asks
  `/web/route`, which finds the destination with OpenStreetMap's Nominatim
  (one search a second at most, as its policy asks) and the driving route
  with the public OSRM server, from the start rounded to about a hundred
  metres; only a ten-minute cache is kept. He then asks "Apple Maps, or
  here?": Apple Maps is a link he taps in the transcript (browsers only open
  what a tap opens), here draws the route on the Intel globe with its steps.
- **Reverse runs in Jarvis's sandbox, never here.** The Reverse tab hands
  Jarvis a target (an uploaded file, a link, or a path in his sandbox) and a
  question as one silent `[rea]` turn; he installs
  [REA](https://github.com/morluto/rea) (`rea-agents`) there and runs its CLI.
  Static analysis only: the target is never executed, and no debugger,
  Frida or process capture. Ghidra, JADX or a JDK are installed only when
  "Go deeper" is ticked. Reports say where embedded secrets are, never their
  values, and do not help bypass licensing, DRM or anti-cheat. Evidence is
  saved to the session's outputs as `rea-<run>-*.json`. Runs share the
  conversation's budget. Reverse is every profile's, in that profile's own Jarvis.
- **No fleet state here.** Sessions, usage and everything Jarvis knows are
  read live from the API.

## Layout

```
server/src/main.rs     CLI: serve (default) | hash-password | bans | unban <ip>
server/src/lib.rs      app(): /auth, /bff, static page, security headers (CSP + Trusted Types)
server/src/auth.rs     unlock, cookie, idle lock, rate limits, CSRF header, Sec-Fetch-Site
server/src/bff.rs      allowlisted passthrough to the API (SSE streams through)
server/src/honey.rs    honeypot: trap paths, bait .env, canary, bans
server/src/intel.rs    Intel: news + hazard feeds and search, fetched and normalized here
server/src/layers.rs   Intel globe layers: satellites, flights, military air, ships, climate
server/src/db.rs       SQLite: web_sessions, login_failures, bans, trap_hits, …
web/src/html.ts        the one Trusted Types policy + the escaping `html` template
web/src/hud/intel/     the Intel tab: canvas globe, gazetteer, classifier, dossier
web/src/hud/reverse/   the Reverse tab: REA workflows, the [rea] task, report and activity
server/src/mic.rs      the one-HUD-listens lease (memory only)
server/tests/web.rs    contract tests through the real router, API stubbed
web/                   Vite + TypeScript page (no framework), self-hosted fonts
Dockerfile             page build → server build → debian-slim
```

Deployment config (compose service, Caddy host) lives in
**Iron-Fleet/deploy/droplet**.

## Local development

```sh
cargo test                                   # server
cd web && npm ci && npm run build            # page → web/dist

# a throwaway local passphrase (never the real one)
echo "local-dev-passphrase" | cargo run -q -- hash-password
JARVIS_WEB_PASSWORD_HASH='$argon2id$…' \
OPUS_API_URL=https://api.opustower.dev \
WEB_API_KEY="$(cat ~/.config/opus-systems/api-key)" \
STATIC_DIR=web/dist cargo run -- serve       # http://localhost:8200

cd web && npm run dev                        # hot reload on :5173, proxied to :8200
```

## Deploy

Merge to `main`, and CI pushes `ghcr.io/opus-systems-os/jarvis-web`. Then, on
the droplet:

```sh
ssh root@198.199.66.109 /opt/iron-fleet/deploy/droplet/deploy.sh
```

Setting or changing the passphrase (you type it; it is never echoed or
stored, only its hash):

```sh
ssh -t root@198.199.66.109 "cd /opt/iron-fleet/deploy/droplet && docker compose run --rm jarvis-web jarvis-web hash-password"
# put the printed $argon2id$… in .env as JARVIS_WEB_PASSWORD_HASH (single-quoted),
# then: docker compose up -d jarvis-web
```

### Profiles

The lock screen asks who you are, then that profile's passphrase.

- **Mr. Walker** is the owner: `JARVIS_WEB_PASSWORD_HASH` + `WEB_API_KEY_FILE`, every panel.
- **Mr. Powers** appears when both `JARVIS_WEB_POWERS_PASSWORD_HASH` and
  `WEB_POWERS_API_KEY_FILE` are set (the same `hash-password` step; he types his own).
  - Least privilege: his own conversation on the `jarvis-powers` agent, his own
    reminders, visits and microphone lease, and the Fleet, Projects, Intel,
    Reverse, Systems, Usage and Terminal tabs. Projects shows his own repos,
    the org's (with his own GitHub token) and his own Jarvis projects. Systems needs `ops:read` on his key
    (`opus-api keys grant --id <id> --scopes ops:read`); he sees Defenses but
    only the owner lifts a ban.
  - No Jobs, briefing or credit ledger.
  - His key is limited to `jarvis-powers` by the API (`opus-api keys create …
    --agents jarvis-powers`), so it cannot reach anyone else's sessions whatever
    the page asks.

## Build order

Do not start a stage before the one above it works live.

1. **Skeleton that deploys.** Lock screen, unlock, `/bff`, and an empty HUD at
   `jarvis.opustower.dev`. *Live 2026-09-23.*
2. **Jarvis himself.** Always-on voice (wake word), Fish speech, a
   minimizable transcript, the model picker, and the sandbox (repos, browser).
   *Live 2026-09-23.* Voice uses Chrome's recognition, or "cloud ears" (Fish
   speech-to-text) in Arc, Safari and Firefox.
3. **Fleet, Systems map, Terminal.** One HUD holds the mic at a time
   (`/web/mic`).
4. **Usage tab and credit warnings.**
5. **Briefing, sources, reminders.** Weather, Gmail, Calendar, YouTube, WHOOP
   and Buffer (API `/v1/briefing`); reminders and the last visit live in
   `jarvis-web`. Roblox is parked.

The plan, with each stage's exit test, is recorded in Iron-Fleet
`docs/centralization-plan.md` ("J.A.R.V.I.S. on the web").
