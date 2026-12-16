# Plan: Remote control

A phone (or any browser) controls the chats running on this machine: it lists
workspaces and their tabs, shows `sheprd-acp` chats, sends prompts, answers the
agents' questions, and gets push notifications when an agent needs an answer
or finishes. It is reached over HTTPS from the local network or, when
Tailscale runs on the computer, from anywhere. Read `AGENTS.md` first; its
rules apply throughout.

## Decisions

| Question | Decision |
| --- | --- |
| Scope | Chats only. Workspaces are listed, switched, and created. Terminal tabs are listed but disabled ("Not available yet"). |
| Server stack | axum + Tokio, isolated in a new `sheprd-remote-control` crate. No Tokio in `sheprd-client` or `sheprd-gpui`. |
| Lifecycle | A user service that outlives Sheprd. The settings toggle installs and starts it, or stops and removes it. |
| Pairing | Dual approval: the phone scans a short-lived QR, then the desktop confirms the device with a matching code. Both sides prove themselves cryptographically. |
| TLS | The daemon's own certificate authority, trusted once on the phone. Works by IP address on the LAN and over Tailscale; no DNS name is required. |
| Notifications | Web Push from an installed PWA. |
| UI | Mobile-first server-rendered HTML: Tailwind, Alpine (CSP build), SSE. Mockups: `docs/mockups/remote-control/index.html`. Picked: home F (needs-you strip over lists grouped by computer, Ghostty-style), workspaces and tabs D (attention board), chat C (focus), questions A (bottom sheet). |
| Computers | One phone app shows every paired computer. Allowing a phone on one computer also pairs it directly with the SSH and cloud machines that computer's Sheprd connects to. |
| iOS Live Activities | A PWA cannot start them, so a small native companion app (`ios/`) adds them, updated by the daemon through APNs. |

## Architecture

```
phone PWA ──HTTPS──▶ sheprd-remote-control ──private endpoint──▶ sheprd-acp (one per chat pane)
                         │  ▲
                         │  └── control endpoint ◀── Sheprd (toggle, QR, approval, devices)
                         └──── Herdr daemon API (snapshot, workspace.create, tab.create)
```

### `crates/sheprd-remote-control`

A library plus a `sheprd-remote-control` binary. It depends on `sheprd-chat-protocol`
and `sheprd-client`, never on GPUI, keeping the UI → client → protocol
direction.

- **Runtime**: Tokio and axum, TLS through `tokio-rustls` (or `axum-server`)
  on the workspace's `rustls` with the ring provider. The blocking chat and
  daemon connections run on dedicated std threads and meet the async side
  through bounded `tokio::sync::mpsc` and `broadcast` channels.
- **Chat discovery**: reads pane metadata from the local daemon, takes panes
  whose `acp` token holds a valid `EndpointId`, and derives the address with
  `endpoint_address(id)`. It never connects to a path read from daemon data:
  the same trust boundary as `sheprd-gpui/src/chat/discovery.rs`.
- **Per chat**: one upstream attach connection shared by every phone
  watching it, with a new `ClientKind` (`Remote`; older programs see `Other`).
  It keeps the transcript with `Transcript::apply`, the protocol's only
  reducer, and fans changes out to subscribers. A lagging subscriber is
  dropped and resumes, as the protocol already specifies.
- **Workspaces**: listed from the daemon snapshot; switching is client-side
  (the phone's own view, not `workspace.focus`, so the desktop is not moved).
  Creating one uses `workspace.create` (or `worktree.create` for a new branch)
  and then `tab.create` running `sheprd-acp` with the chosen agent, the same
  path `chat new` takes in Sheprd. Only directories the user already has
  workspaces in, or below configured project roots, can be chosen.
- **Control endpoint**: a private endpoint (`sheprd_client::private_endpoint`)
  that Sheprd uses to read status, mint pairing tokens, approve or deny a
  pending device, list and revoke devices, and stop the service. Only this
  user can reach it.

### Lifecycle

- The toggle in Settings > Remote control installs a user service (LaunchAgent
  on macOS, systemd user unit on Linux, a logon task on Windows), started
  through `sheprd_client::new_command`. Turning it off stops and removes it.
- It keeps running when Sheprd quits, so the phone works and push keeps
  flowing. Pairing needs Sheprd, because only its dialog approves devices.
- Without a running Herdr daemon it serves the app shell with a "Herdr is not
  running" state; it never installs a daemon, and starts only an installed
  herdr-core, for a phone's new work, on a machine without Herdr 1 or
  where the user chose "New terminals use Herdr 2" (`herdr_2_terminals`).
  It never stops or moves Herdr 1. With a core answering, a new workspace
  asked for in a named Herdr 1 session is refused (409): Herdr 2 has no
  sessions, and the request says where the workspace should be.

## TLS without DNS

The phone must trust the certificate fully: service workers, PWA install,
and Web Push all refuse an untrusted one. A name like `*.ts.net` is not
required.

- On first start `sheprd-remote-control` creates its own **certificate authority**
  (`rcgen`, P-256, key 0600 in its private state directory) and issues a
  server certificate whose SANs list every address it serves on: the LAN
  IPv4/IPv6 addresses, `HOSTNAME.local`, and, when Tailscale is up, the
  Tailscale `100.x` address (no MagicDNS name). When a new address appears
  (new Wi-Fi, Tailscale toggled), it reissues the leaf from the same CA and
  reloads it without restarting; the phone trusts the CA, so nothing changes
  there. The leaf is saved beside the CA (`tls/leaf.pem`, 0600) and kept
  across restarts and when an address goes away, so a phone that only
  accepted Safari's warning keeps working until a new address or renewal.
- The service worker never answers `/pair` from its cache: a phone that no
  longer trusts the certificate must see Safari's warning, not a cached page
  whose calls fail.
- The daemon logs to `daemon.log`: one line per request (the route, never
  the path or query, which carry claim IDs and handoff tokens), refused TLS
  handshakes, and errors phones report through `POST /api/log` (bounded,
  rate limited per address, unauthenticated because pairing fails before a
  session exists).
- The CA is name-constrained to private address ranges, `.local`, and
  `localhost` (not `ts.net`, which would cover every tailnet), and carries
  the serverAuth EKU, so a stolen CA key cannot vouch for public sites or
  sign anything but TLS servers.
- On macOS with the application firewall on, the first start asks whether
  `sheprd-remote-control` may accept incoming connections; until the user allows it,
  LAN and Tailscale requests hang (loopback works). A daemon signed with a
  developer ID keeps that approval across updates; an ad-hoc or unsigned
  one, such as a local build, is approved only as that exact build, so the
  first start after a rebuild is blocked again. After each service change
  Sheprd checks for that case (`socketfilterfw --getglobalstate` and the
  daemon's `TeamIdentifier`) and warns in Settings > Remote control and on
  the title bar's phone button, while the person is still there to act.
- On Linux with firewalld running, turning remote control on opens its port
  in firewalld, a port change moves the rule, a change of the listening
  interface raises it again where the new traffic arrives, and turning remote
  control off closes the rule again. The changes run `firewall-cmd` elevated
  with `pkexec`, so the person approves them; the port Sheprd opened is
  recorded in the daemon's state directory, so a restart knows it is already
  open and a moved port removes the old rule. A rule goes into the zones its
  traffic arrives in: a daemon bound to one address is served by the interface
  holding that address — an unspecified address, `0.0.0.0` or `::`, listens
  on every interface and is served like `all` — and a daemon listening on
  every interface by every interface outside traffic can arrive on — not the
  loopback, which firewalld
  does not filter, and not a bridge joining only the computer's own
  containers and VMs together; a bridge with a physical port behind it
  connects to the outside network and keeps the rule. firewalld may give each of them a zone of its
  own, so the rule is raised in each of those zones — interfaces sharing a
  zone share one rule — and the interfaces, the zones, and the bind are
  remembered beside the port, which is where a move and a close take it
  down, and where the rule goes when the listening interface changes. The
  plan checks the arrival interfaces before it trusts a record's zones: a
  laptop that moved from Wi-Fi to Ethernet leaves a record whose port and
  bind still match while the traffic arrives on interfaces the rule was not
  raised for, and the plan raises it again rather than leave phones on the
  new network blocked. Where the rule goes into firewalld's default zone, the
  record names that zone rather than leaving it unnamed, so a move or a close
  takes the rule down where it stands even after firewalld's default has
  changed. The record's form is marked, so an older record carrying an
  address bind is never misread as a newer one. A rezone records under no
  bind until the old zones come down, so the next sync retries the unfinished
  close. And a permanent add that gave up at its deadline may still be
  landing — firewalld finishes a request even when the client that sent it
  is killed before the reply — so the zone it may stand in is recorded under
  no bind, and a later close or the next sync takes the rule down rather than
  leaving it standing untracked. Before `pkexec` runs, Sheprd shows a
  confirmation dialog saying what the change will do, from whatever path the
  settings came (Settings, the CLI, or the config file), so the system
  password prompt never arrives unannounced; **Not now**, or closing the
  dialog, leaves the port closed. The dialog belongs to the change: turning
  remote control off offers to close the rule, but a start that finds remote
  control off and a rule standing asks nothing, leaving the rule to the next
  change. A failure or a No warns in Settings >
  Remote control beside the switch, with Retry. Whether firewalld runs is
  asked of systemd (`systemctl is-active`), not of firewalld itself: from
  firewalld 2.0 on, reading its state over D-Bus needs the same
  administrator approval as changing it, so asking firewalld would raise the
  password prompt before the dialog. The plan is recomputed when the service
  changes, so firewalld starting or stopping afterwards is noticed at the next
  settings change or restart, not before.
- The phone installs the CA once during pairing: a `.mobileconfig` profile on
  iOS (then Settings > General > About > Certificate Trust Settings), a CA
  file on Android. The pairing page walks through it and the QR carries the
  CA fingerprint, which the page shows beside the desktop's.
- A user-supplied certificate and key remain an option for people with their
  own domain.

### One app, many addresses

An origin includes the host, so a PWA installed from `https://192.168.1.20:7443`
is a different app from one at `https://100.64.0.3:7443`. To stay one app:

- The PWA is installed from the address used at pairing, its **home origin**.
  The service worker caches the app shell, so the app opens from any network.
- The shell then races the daemon's known addresses (it learns them at
  pairing and on every connection) and uses the first that answers. The API
  sends CORS headers for the home origin only.
- Requests authenticate with short-lived bearer tokens, not cookies, so
  cross-origin calls work without third-party cookies.
- Push does not care about the network: the daemon sends to the browser's
  push service, which reaches the phone anywhere.

## Pairing and authentication

Both directions are proven, and a person approves on both screens.

| Direction | Proof |
| --- | --- |
| Phone trusts the computer | TLS chain to the CA the phone installed; CA fingerprint in the QR and shown on both screens. |
| Computer trusts the phone | A non-extractable WebCrypto P-256 key, created at pairing and kept in IndexedDB, signs a server challenge for every session. |
| A person agrees | A 6-digit matching code shown on the phone and in the desktop's approval dialog. |

Passkeys (WebAuthn) would be stronger but need a domain as their relying
party, and this works by IP address. They can come later for users with their
own certificate and domain.

1. Sheprd, Remote control > Pair device, shows a QR:
   `https://ADDRESS:PORT/pair#t=TOKEN&fp=CA_SHA256`. The token is 256 random
   bits, valid 60 seconds, single use, and rotates while the dialog is open.
   It sits after `#`, so it never reaches a server or proxy log. The daemon
   mints it; Sheprd never holds secrets.
2. The phone opens `/pair` and claims it at once, asking nothing: it
   generates its key and posts the token, the public key, and a name taken
   from the browser (iPhone, iPad, Android phone). When the browser does not
   yet trust the CA, the page offers it below the code; pairing works
   without it, but the installed app and its notifications need it.
3. The daemon derives the matching code from the token, the device key, and
   a server nonce. Both screens show it. The desktop dialog reads
   "*iPhone* wants remote control of your chats. Code 428 913. Allow / Deny".
   Nothing is granted until Allow. Deny, timeout, or a second claim of the
   same token voids the pairing.
4. After approval the device is stored (public key, name, created, last seen)
   and gets session tokens by signing challenges. Revoking it in Sheprd
   ends its sessions and drops its push subscription immediately.
   The approval step also carries **Share GitHub sign-in with this phone**,
   on by default and naming the account it lends; the choice is kept with
   the device (`share_github`, which a record from before the switch reads
   as on) and changed later beside each device in Settings > Remote
   control (`Request::ShareGitHub`). Turning it off, or revoking the
   device, stops further tokens (`GET /api/v2/github/token`,
   `docs/ios-github-plan.md`); a `gh` token the phone already holds works
   until `gh` signs out.
5. iOS gives a Home Screen web app storage of its own, so the key saved in
   the browser never reaches it. While the paired browser shows home, it
   mints a single-use handoff token (24 hours, one per device, reused until
   it nears expiry) and reloads once at `/?handoff=TOKEN`: Safari reads the
   manifest when a page loads, so the daemon serves that page with
   `/manifest.webmanifest?handoff=TOKEN`, whose start address carries the
   token too. On first launch the app makes its own key and redeems the
   token: the device keeps its ID and name, takes the new key, and the
   browser's sessions end. No second approval: the desktop approved this
   device already. The daemon keeps only each token's digest, saved in
   `handoffs.json` (0600), so an icon added before the daemon restarts
   still opens paired, and a used token stays used after one.

Protections: constant-time comparisons, per-IP rate limits on `/pair` and
challenges, an `Origin` check on every write, bounded bodies and headers, a
cap on streams per device, and idle device expiry (configurable). Device
records live in the daemon's private state directory, written 0600.

## Push notifications

Standard Web Push (VAPID, RFC 8291 and 8292), implemented in `push` on
RustCrypto (`p256`, `hkdf`, `aes-gcm`) with a blocking `ureq` request that
the server runs in `spawn_blocking`. Endpoints are limited to the known push
services (Apple, Google, Mozilla, Windows), so a device cannot make the
daemon post elsewhere. Payloads are encrypted end to end, so the push services
(Apple, Google, Mozilla) relay them without reading them.

- iOS 16.4 and later deliver push only to an installed PWA (Add to Home
  Screen); the pairing page guides that. Android works installed or not.
- **Triggers**, each switchable per device, and mutable per chat:
  - an agent asks a question or a permission (high urgency);
  - a turn ends (agent, workspace, duration, cost through `display`);
  - an error notice, or the agent stops while blocked.
- **No noise**: nothing while that chat is visible on the phone (the service
  worker checks its clients); one tag per chat so a newer push replaces the
  older one; a follow-up push clears a question answered anywhere, including
  on the desktop; bursts coalesce; a per-device rate limit.
- The app icon shows the number of waiting questions (Badging API).
- **Privacy**: by default a push says "Claude needs an answer in
  sheprd · main" without the message text. A per-device setting adds a
  short excerpt.
- **Later, opt-in**: answering from the notification. Android offers
  notification actions ("Allow once", "Deny"); iOS has none, so a tap opens
  the question directly. Never offered for an "always" option.
- Sending a push is an outward request: it happens only for devices that
  granted the browser permission and with notifications on in settings.

## Mobile UI

Server-rendered with a template crate (`maud`) and `pulldown-cmark` (raw HTML
shown as text, images turned into links, unsafe link schemes dropped). The
server sends a static app shell (navigations cannot carry a bearer token),
and the shell fetches HTML fragments (`/f/...`) and a patch stream
(`/api/stream`, server-sent events read with `fetch` so the token rides in a
header) from whichever of the computer's addresses answers. Each patch
replaces regions by id; the stream's first patch brings the view up to date,
so nothing is missed between the fragment and the stream. Alpine holds only
local state (composer, sheets, folds).
Tailwind is compiled ahead of time by the standalone CLI (`just web-css`) and
committed; Alpine's CSP build is vendored; everything is embedded with
`include_bytes!` under a strict CSP (`default-src 'self'`). No CDN.

- **Home** (mockup Round 3 F, after Ghostty's mobile app): a horizontal
  strip of pending questions on top, then each computer as a section, and
  under it each workspace as an inset grouped list with ⊕ (new chat there)
  and a collapse chevron. Rows carry the agent's icon with a question dot,
  the chat title, and `•••` while working, and an unread agent's row a
  leading dot (see Unread agents). Terminal tabs show
  a terminal icon and open the terminal view (see Terminal tabs). A
  floating glass toolbar holds settings, the eye, and ＋ (new workspace),
  with search apart.
- **Workspaces and tabs, the attention board** (mockup 1D, behind the eye):
  chats across every computer grouped by state, "Needs you" first (with
  inline Allow once / Deny for a simple permission), then "Working" with
  progress, then "Idle"; the computer and workspace are labels on each card.
- **Status marks**: every tab row with an agent, a chat or a terminal
  where Herdr detects one, shows its status from the daemon's snapshot in
  the set picked in Sheprd (`status_icons`), which Sheprd sends over
  the control socket and the daemon keeps in its state directory. Dots,
  solid, outline, and tiles draw as on the desktop; the animated sets
  drawn in code (wave, braille, Orca) show as dots. Rows show no path.
- **New workspace**: the project is a field that opens a full-screen list
  with a search field (grouped: recent workspace roots, then folders under
  the project roots; one line each, the folder's name over where it sits),
  an optional new branch as a worktree, and the agent as a grid.
- **Chat, focus layout** (mockup 2C): full screen, showing the latest turn:
  its prompt, the plan or tool calls as a step timeline, and the agent's
  answer. Earlier turns fold into one-line summaries (duration, cost) that
  expand into the full transcript with markdown, tool calls, and diffs that
  scroll horizontally inside their block. Queued prompts with unqueue.
  Header with the title, status, and context ring; the line under the
  title sums up the session ("Opus 5.5 · High · Bypass Permissions"), and
  tapping the title (its chevron says so) drops the session sheet from the top: the model
  and other choices as lists, short plain ones (effort) as a segmented
  control, toggles, the mode with its descriptions, and auto-accept (with
  a confirmation). The sheet stays open while the stream redraws it.
- **Questions, bottom sheet** (mockup 3A): within thumb reach, full-width
  option buttons, "always" options set apart, opening by itself when a
  question arrives.
- **Composer**: pinned above the keyboard (`visualViewport`), safe-area
  insets, send and stop sharing one button, photo attachment, from the
  picker or a pasted screenshot; a prompt may be pictures alone. Typing `/`
  lists the first commands whose names start with what follows, with
  their descriptions; tapping one fills it in.
- System light or dark, colors exported from the desktop theme as CSS
  variables, 44 px touch targets, Dynamic Type sizes, a thin "Reconnecting"
  banner. Nothing but the app shell is cached at rest.

## Terminal tabs

Mockups: `docs/mockups/remote-control/terminal.html`. Picks: **typing B**
(two fixed key rows above the keyboard), **actions A** (an action sheet),
**size D** (fit to start, size for phone on demand).

Herdr gives each tab one geometry controller, the last active client to
type, focus, or navigate in it, and only that client's size reaches the
PTYs; an inactive client may neither type nor send endpoint requests
(`surface_inactive`). So the daemon does not drive terminals through its
shell connection. It uses Herdr's public API socket (`herdr.sock` beside
`herdr-client.sock`, newline-delimited JSON), whose pane methods neither
focus nor resize anything:

- **Screen**: `pane.read {source: visible, format: ansi}` while a phone
  shows the pane, every 300 ms, sent as a patch only when it changed. Input
  Herdr takes also reads it at once, then 50 ms and 150 ms later, so an
  echo does not wait out the timer. The ANSI (SGR only) becomes escaped
  spans on the server. No cursor position comes with it.
- **History**: a swipe down or the wheel on the screen reads `pane.read
  {source: recent, lines: 1000, format: ansi}` once, and the view scrolls
  through it. It is not streamed: 1,000 lines on every change would be far
  more than a phone should take. Live screens wait while history shows and
  return when the view reaches its end or the phone types. A program on the
  alternate screen has no history here, so its screen stays as it is. A
  Herdr 2 pane reads the history its shared emulator keeps (1,000 lines,
  painted by the core's attach when the daemon opens it).
- **Echo strip**: what was typed but is not on the screen yet shows,
  dotted, above the key rows (backspace takes back what it can). An input
  leaves it once Herdr took it and a screen arrived after, or 1 s after
  Herdr took it when the screen did not change. Typing in place on the
  screen, as mosh predicts, needs the cursor, which `pane.read` lacks.
- **Typing**: one key at a time with `pane.send_keys` (Herdr's key syntax:
  `ctrl+c`, `esc`, `up`, `pageup`), because `pane.send_text` arrives as a
  bracketed paste, which an editor inserts rather than runs; a paste uses
  `pane.send_text`.
- **Pasting**: the field that raises the keyboard is hidden, so no native
  Paste menu reaches it; a header Paste button reads the clipboard
  (Safari asks first). Text goes as a paste; a screenshot, or a picture
  from the picture button, is stored like a chat upload and its path typed
  into the pane with shell characters escaped, as a file dropped on a
  terminal is, so Claude Code and the like attach it.
- **Actions** (the sheet): `pane.split {direction: right|down, focus:
  false}`, `pane.zoom`, `pane.close`, `tab.create {focus: false}`,
  `tab.close`, and moving between panes on the phone only. A Herdr 2 pane
  has no layout in herdr-core, so its tab's keeper makes the change:
  - A tab Sheprd saves is Sheprd's. While Sheprd runs, the daemon asks it
    (`control::layout`). While it is closed, the daemon edits
    `browser-tabs.json` itself through `sheprd_session::saved::edit`,
    touching only that tab's panes, zoom, and names (or a kept workspace's
    name), and only when the file did not change meanwhile; Sheprd reads it
    when it starts. A split's shell carries the tab's workspace label, so a
    Sheprd starting meanwhile still lists it there.
  - A tab no saved tab holds (every tab on a host Sheprd does not run on, a
    terminal started outside Sheprd, a phone's new workspace) is the
    daemon's own: its splits, zoom, and tab, pane, and group names live in
    `core-tabs.json` in the daemon's state folder, for the core that made
    them. Sheprd's saved tabs win: a terminal one takes in leaves it.
  - A Herdr desktop space's tab (`herdr-app` document) is that app's. Each
    terminal row's `actions` lists what its menu may do (`rename`,
    `split`, `zoom`); such a tab lists none, and the phone hides them.
  A workspace with nothing in it gets its first tab from `POST
  /api/v2/workspaces/{workspace}/terminals`.
- The same socket now carries New workspace and New chat, which the
  inactive shell connection could never send.

**Size**: the pane keeps its desktop size and the text shrinks to fit the
width, with a zoom toggle. "Size for phone" (an active surface that takes
the tab's geometry while the phone types) is a later step; until then the
phone never disturbs the desktop's layout.

## Several computers

- The phone pairs each computer once; each pairing stores that computer's
  addresses, CA fingerprint, and device key. Home lists them all, merged.
- Built so far: the app keeps a list of computers (`herdr.hosts`, keyed by
  CA fingerprint, keys under `device:ID`). Tapping the computer's name on
  home opens Computers: each one with the address it answers at now, the
  one shown marked, and Add a computer, which scans a pairing code with
  the camera (jsQR, vendored) and pairs from inside the app. On launch the
  app shows the computer shown last when it answers, otherwise the first
  that does; a dropped stream reconnects to the same computer. `/api/ping`
  returns the fingerprint, so an address that answers as another computer
  is skipped. Home still shows one computer at a time.
- Requests use bearer tokens, so one installed app can talk to every
  computer's daemon. CORS admits a computer's own origins and the origins
  of apps its paired devices use: any origin may claim a pairing and poll
  the claim (which takes the one-minute token from the desktop's code),
  and the desktop's approval stores that app's origin on the device
  (`app` in `devices.json`), admitted until the device is revoked or
  expires. The desktop dialog names that app's origin before the user
  allows the claim. Only `/api/pair/claim` and `/api/pair/claim/ID` are
  open to any origin.
- The app adopts a pairing only when the computer that approved it reports
  the fingerprint in the scanned code, so a code cannot take or replace
  another computer's pairing. Its certificate links say to compare that
  fingerprint with the one the desktop shows before installing.
- A computer's fragments run in the app's page. The controls over the
  paired computers (switch, add, retry) answer only in views the app drew
  from its own templates, and a computer's patches replace only elements
  inside the fragment view.
- What this trusts: the computer the app was installed from serves the
  page that holds every computer's key, so it can sign in to the others
  as this phone. The keys cannot be exported, but that page can use them.
  Every computer's authority covers the same private addresses, so a
  paired computer that takes over another's saved address on some
  network can also pass as it, `/api/ping` included: the fingerprint
  check guards against an honest address that moved, not a hostile
  computer. A browser cannot bind a signature to the TLS certificate it
  checked, so pairing several computers in one app means trusting each of
  them with the others. Pairing from each computer's own page instead,
  as a single-computer app does, keeps them apart.
- Push: a push subscription is bound to one sender key (VAPID), so each
  computer gets its own subscription, through one service worker
  registration per computer under its own scope (`/m/COMPUTER/`). Phase 0
  checks that an installed iOS PWA accepts several registrations; if not,
  the home computer relays the others' notifications.
  Until then the app holds one subscription, for one computer
  (`herdr.push-host`); Settings on any other says where notifications come
  from, and a notification opens its page on the computer shown.
- **Tags.** Each computer's daemon keeps the tags that group it, such as
  `personal` and `work` (`tags.json`), for every phone and desktop that
  reaches it. No client has to match its name for a computer to another's.
  - **The rule.** A client offers its copy with the time it was edited, and
    the daemon answers with what stands: the latest edit wins, whole. An
    offer counts as made by the daemon's clock at the latest, so a fast
    clock cannot outlast later edits.
  - **Phones.** `home` carries the tags, and `PUT /api/v2/tags` offers an
    edit. An edit made while a computer is away is sent when its home next
    arrives.
  - **Sheprd.** It keeps a copy by endpoint ID, so a device away still shows
    its tags. It meets this computer's daemon over the control socket and a
    connected machine's by running `sheprd-remote-control tags --offer` over
    SSH: at once after an edit, else every two minutes. A machine without
    the program is not given one for this: no phone is paired with it, so
    the copy is all there is.
- **Favorite agents.** Each computer's daemon keeps the agents a person
  starred on any device, by pane (`favorites.json`, at most 256, the oldest
  dropped first). Phones and Sheprd list them first, in a Favorites section
  above whatever order is chosen.
  - **The rule.** A change names one pane, starred or not, so two devices
    starring different agents at once both count; the latest change to a
    pane wins. Herdr 1 numbers panes from one again when it restarts, so the
    favorites remember the primary session's boot and drop its panes when
    another boot answers. herdr-core panes carry their core's id and named
    sessions their name, so neither is mistaken for a new pane.
  - **Phones.** `home` marks a starred chat and a terminal's starred agent
    with `"favorite": true`, and `POST /api/v2/favorites` with
    `{"pane": …, "favorite": …}` makes a change. A home is sent again at once
    to every phone connected.
  - **Sheprd.** It reads this computer's daemon over the control socket
    (`Request::Favorites`) and a connected machine's by running
    `sheprd-remote-control favorites [--offer]` over SSH, with a change as
    JSON on standard input.
- **Agent and worktree labels.** A paired phone sends `POST /api/v2/labels`
  with `pane`, `workspace`, `cwd` and the agent’s opaque `label_target` from
  Home as `target`. The editor keeps this identity from when it opened, even
  for a worktree-only edit. A missing or changed target returns HTTP 409
  before either section is written, including when a restart reuses a pane.
  The phone sends only the sections it edited,
  for example `"agent": {"before": ["Review"], "after": ["Ready"]}`.
  The optional `worktree` section has the same shape. The daemon resolves
  the agent and checkout, checks the original lists and saves both in one
  write to the same store as `sheprd labels`. A changed target or conflicting
  edit returns HTTP 409. Retrying an already saved edit succeeds. Home
  subscribers receive the update. Phones suggest labels from the selected
  computer's Home, including its other worktrees.
- **Unread agents.** Each computer's daemon keeps what was read of its
  agents, by pane as favorites name them (`read.json`, at most 1024 panes,
  the oldest marks dropped first), so reading a chat on any phone or Sheprd
  clears its dot on all of them, and the agent's next reply brings it back.
  - **The rule.** A reply is known by when its turn ended, which survives
    the agent restarting. A pane is unread while it has a reply other than
    the one last read, or while someone marked it unread by hand. Replies
    from before the daemon kept marks count as read, so the first start
    lights nothing up. A terminal agent has replied while Herdr says it is
    done, dated when the daemon saw its status move (herdr-core reports no
    time, so its agents are dated the same way); one found done when the
    daemon starts has no time and is not news, and a reply already read
    stays read. Herdr 1 restarts drop that session's panes' marks, as
    favorites do, and only that session's earlier replies count as read.
    Marks past 1024 drop the oldest as they are made.
  - **What reads.** A phone reads what it shows on screen, including what
    is replied while it does; Sheprd reads an agent focused for a second in
    a window in front. The badge counts unread agents beside those that
    need an answer.
  - **Phones.** `home` marks an unread chat and a terminal's unread agent
    with `"unread": true`, and `POST /api/v2/read` with
    `{"panes": […], "read": …}` marks up to 1024 panes read or unread,
    answering `{"panes": […]}`, those unread now.
  - **Sheprd.** It reads this computer's daemon over the control socket
    (`Request::Read`) every five seconds and a connected machine's by
    running `sheprd-remote-control read [--offer]` over SSH every 30, a
    change going at once. Without a daemon nothing is unread there.
- **WSL distributions.** A distribution saved as a device on a Windows
  computer is part of that computer, not another machine: it sleeps with it,
  and a phone usually cannot reach its network. So the Windows daemon follows
  its sessions itself, beside the named ones, and the phone needs no pairing.
  - **What it follows.** Every 30 seconds it lists the running sessions of
    the saved distributions that are already running. It boots nothing and
    starts no server, and a connection that ends is not retried until the
    session is listed again. A device disabled in Sheprd is still followed
    while it runs: the daemon reads the saved list, not the window's state.
  - **How.** The layout comes over `herdr remote-client-bridge` in `wsl.exe`,
    requests over `herdr remote-api-bridge` (one `wsl.exe` each, so typing is
    slower than on a native session), and a Herdr without the API bridge
    lists its sessions read-only. Ids read `herdr:SESSION@DISTRO:ID`. A
    picture stays on Windows and is typed as the path the distribution reads
    it at, from its `wslpath`.
  - **What it cannot do.** A chat's program listens inside the distribution,
    out of this daemon's reach, so a chat there is listed as a terminal tab,
    and a phone cannot start one there, nor a new workspace in that session.
    A herdr-core inside a distribution is not followed.
- **Other machines.** Allowing a phone on one computer also pairs it with
  the SSH and cloud machines that computer's Sheprd connects to. The phone
  reaches each machine's own daemon directly, so it keeps them while that
  computer sleeps. They are not reached through it.
  - **Allow.** The Allow step lists the machines, every one ticked.
    `Approve` carries the ticked ones, and the daemon keeps them on the
    device as allowed (`links` in `devices.json`).
  - **The phone's side.** The phone reads `GET /api/v2/hosts`, which lists
    each machine as `offered`, `allowed`, `asking`, `pending`, `paired`, or
    `failed`. For each allowed machine it makes a new Secure Enclave key and
    sends it with `POST /api/v2/hosts/{host}/pair`.
  - **Sheprd's side.**
    - It takes each request (`HostPairings`) and copies its own
      `sheprd-remote-control` into the machine's home when the machine lacks
      that build (`~/.local/share/herdr-remote-control/bin/VERSION/`).
    - It runs `sheprd-remote-control enroll` there over SSH. No APNs key
      goes along: the machine notifies the phone through the push relay
      (`docs/apns-relay-plan.md`), and an older Sheprd's `apns` field is
      ignored. It starts the machine's daemon as a user service unless one is
      installed, then adds the phone, marked `via` this computer. Only then
      does it turn on `[remote]` in that machine's Sheprd settings, creating
      them if it has none, so a Sheprd installed there later keeps the
      daemon. A failed pairing leaves the settings alone.
    - It reports the machine's fingerprint and addresses back
      (`HostPaired`).
  - **Trust.** The phone pins that fingerprint because the computer it
    already pinned said so. Sheprd vouches with the user's own SSH access.
  - **Machines added later.** A machine Sheprd connects to only after the
    phone was allowed is allowed too, and the phone pairs it the next time
    it reaches this computer, without asking: the phone already runs
    terminals here, which reach that machine. The machines the Allow step
    left unticked are kept on the device (`declined`), as its dialog sent
    them, so one paused before Allow still asks when it returns; the phone offers
    those with a Pair button, Sheprd asks on the desktop before pairing
    one, and closing the question declines. A phone another computer
    enrolled here is never allowed on this computer's machines, so
    pairings do not chain. Nor is one paired before `declined` was kept:
    which machines it left unticked is unknown, so every machine its Allow
    did not tick still asks.
  - **Relays.** Once a machine holds the phone, Sheprd offers it this
    computer's relays in the same job (`relay_sharing`), before the phone
    hears it is paired, so a phone that cannot reach the machine directly
    finds it on a relay at once instead of after the next offer. That
    offer carries the relays as the job found them, so relay sharing
    offers the machine the current ones again right after, and a relay
    removed meanwhile is withdrawn there too.
  - **Revoking.** Revoking the phone here also revokes it on every machine
    it was paired with from here. Sheprd does that once each machine can
    be reached (`host-revokes.json`). An idle expiry here does not cascade:
    the phone may be using those machines while this computer sleeps.
  - **What it needs.** A machine is reachable only at an address its CA
    covers: a LAN, Tailscale, or `.local` address. A machine reached only
    through a provider's proxy is paired but unreachable from the phone.
  - **Which build a machine gets.** Sheprd copies every build over SSH,
    so the machine needs no internet:
    - A machine like this computer, or any Mac when this is a release (its
      build is universal), gets the app's own `sheprd-remote-control`.
    - A Linux machine, when this is a release, gets the release's static
      musl build for its architecture (`sheprd-remote-control-VERSION-ARCH-unknown-linux-musl`),
      which runs whatever its glibc. Sheprd downloads it once per
      version and checks it against the release's Ed25519-signed
      `host-manifest.json` (schema 4) before it leaves this computer.
    - A development build, as on a pull request, sends its checkout's
      source (uncommitted changes included, through `git stash create`)
      and builds `sheprd-remote-control` on the machine with its own Rust.
      The pinned toolchain comes from rustup, and outputs stay in
      `~/.cache/herdr-remote-control`, so the next build is incremental.
      A machine without Rust says so.

## iOS Live Activities

Running chats on the lock screen and in the Dynamic Island (mockup 5): one
activity per running turn showing the current step, elapsed time, and cost;
amber with "Needs an answer" when a question waits; ending with the turn
summary.

A web app cannot do this. Live Activities belong to ActivityKit, so they need
a native companion app. (`docs/ios-app-plan.md` now plans a full native app
that replaces the companion described here.)

- A small SwiftUI app plus widget extension, paired the same way as the PWA
  (QR, matching code, device key in the Keychain). It does not duplicate the
  chat UI; tapping an activity opens the PWA's chat.
- The daemon updates activities through APNs with an Apple Developer token
  (`.p8` key) the user provides, using ActivityKit push tokens, including
  push-to-start (iOS 17.2+) so an activity appears when a turn starts while
  the app is closed.
- Distribution needs a developer account: TestFlight or a self-built app.
  Swift files follow the same 1,000-line limit.
- Android has no equivalent; there, an ongoing notification updated by push
  covers the same ground.

### Built

The companion lives in `ios/` (see `ios/README.md` for building, signing, and
how pushes reach the phone):

- **Project**: an XcodeGen spec (`ios/project.yml`) for the `SheprdRemote` app
  (visible name Sheprd) and the `SheprdRemoteWidgets` extension, iOS 17.2+, bundle
  `so.pen.herdr.remote`. Logic without UIKit sits in the `SheprdRemoteCore`
  Swift package, whose tests run on the Mac with `swift test`.
- **Activity**: `ChatActivityAttributes` (computer name, computer id,
  workspace, chat title, agent, pane) with `ChatActivityState` as its
  content (phase working,
  question, finished, or failed; step; start time as Unix seconds; cost;
  question; summary; plan progress; the computer's working and waiting
  counts for the island). Lock screen, compact, minimal, and expanded
  layouts follow mockup 5; every tap opens `herdr-remote://chat?...`, which
  the app turns into `https://ORIGIN/chat/PANE` in Safari at the first
  address that answers. The computer id is the CA fingerprint (64
  uppercase hex digits, no colons); the app keys paired computers by it and
  routes links and activity tokens by it alone, since the name is whatever
  the computer calls itself.
- **Pairing**: the same QR as the web app (camera or pasted link), a Secure
  Enclave P-256 key (software on the simulator) whose SEC1 point is the
  claim's `public_key`, the matching code, then polling until Allow. The
  app pins the computer's CA by the QR's fingerprint in its
  `URLSessionDelegate`, anchoring the chain to that certificate alone, so it
  needs no profile; Safari still does, for the web app. Sessions sign
  `herdr-remote-session\0 || nonce` and send the P1363 signature, trying
  each stored address in order.
- **Push tokens**: the push-to-start token goes to every paired computer and
  each activity's token to its own, through `POST /api/apns` with
  `{push_to_start, activities: [{pane, token}]}`.
- **Daemon** (as first built; it now sends only through the push relay,
  `docs/apns-relay-plan.md`, and loads no key): `crates/sheprd-remote-control/src/apns` loaded `STATE_DIR/apns/AuthKey.p8`
  and `config.json` (absent: off), signs the ES256 provider token (renewed
  every fifty minutes), decides start, update, or end from the same inputs as
  `push::decide`, paces step updates to one per ten seconds per chat, and
  posts over one HTTP/2 connection (hyper's client on tokio-rustls) to
  `api.push.apple.com` or `api.sandbox.push.apple.com` only. A
  `BadDeviceToken` or `410` drops the token. JSON fixtures under
  `ios/SheprdRemoteCore/Tests/SheprdRemoteCoreTests/Fixtures` are checked by
  both the Rust and the Swift tests.

Still to do: wire `apns::Sender` into the server (a `POST /api/apns` route
storing `apns::Registration` in a new opaque `apns` slot of the device
record, and a notifier branch calling `apns::decide`), check payloads and
push-to-start on a device with a real key, and an app icon.

## Sheprd

- **Settings > Remote control**: a Pair device card first, then the
  toggle, port, addresses served (LAN, Tailscale when present), certificate
  (own CA or user files) with its fingerprint, notification defaults, device
  idle expiry, and paired devices with last seen and Revoke.
- **Title bar**, before the GitHub account, while remote control runs: a
  "Pair device" button until a phone is paired, then a phone with the number
  connected now (green while any is). It opens the list of phones, each with
  Disconnect (the revoke confirmation: a phone signs back in with its key,
  so only revoking keeps it out), plus Pair device and Settings.
- **Remote control dialog**: the QR drawn as GPUI quads from a `qrcode`
  matrix, a 60-second countdown ring, the URL and CA fingerprint, then the
  approval step with the matching code. Reachable from the palette, the
  title bar, and Settings.
- **CLI** (`docs/cli.md`): `sheprd remote status|pair|devices [--json]`.
  `pair` opens the dialog and never prints a token; `remote revoke DEVICE`
  opens the app's confirmation. Each gets its `control/protocol` request,
  `control/server` handler, `control/client` parsing and output, `--help`
  text, and tests.
- Settings live under `[remote]` in `config.toml` with sorted fields;
  secrets and device keys never do.

## Phases

0. **Spikes**
   - Read pane metadata from the daemon without attaching as a terminal
     client that could resize panes (JSON API or a non-sizing client).
   - A private CA installed on iOS and Android: PWA install, service worker,
     and a Web Push received, over a LAN IP and a Tailscale IP.
   - CORS plus bearer tokens from the home origin to a second address,
     installed PWA on iOS.
   - Several service worker registrations, each with its own push
     subscription, in one installed iOS PWA.
1. **MVP**: `sheprd-remote-control` service, own CA and leaf reissue, pairing with
   dual approval, devices and revoke, workspaces and tabs (terminals
   disabled), chat view with every chat command, new workspace with a chat,
   Settings page and dialog, `remote` CLI commands.
2. **PWA and push**: install flow, Web Push triggers and noise rules, badges,
   per-chat mute, notification privacy setting.
3. **Polish**: photo attachments, slash completion, SSH-host chats through
   `sheprd-acp connect ID`, opt-in Android notification actions, passkeys for
   users with their own domain.
4. **iOS companion**: Live Activities and Dynamic Island through
   ActivityKit and APNs.
5. **Terminal tabs**: built (see Terminal tabs); "Size for phone" later.

## Tests

- Pure logic without sockets: token TTL, single use, rotation, and
  constant-time checks; matching-code derivation; challenge signatures and
  replay; CORS and `Origin` rules; SAN set and leaf reissue; cursor to
  `Last-Event-ID`; rendering of every `EntryKind` with escaping; request,
  header, and body bounds and malformed input; push trigger and coalescing
  rules.
- Mock peers: a fake `sheprd-acp` endpoint for resume after lag, rejected
  `Ack`s, and a permission answered from phone and desktop (first wins); a
  fake daemon for workspace creation.
- Sheprd: control requests, CLI parsing and output, settings model, QR
  matrix geometry; headless tests for the dialog states.
- Manual: real iOS and Android devices on LAN and Tailscale, PWA install,
  push on a locked phone, revoke while streaming.

## Open questions

- Default port, and whether to serve on every LAN interface or let the user
  pick one.
- Project roots for "New workspace": reuse an existing Sheprd setting, or
  add one.
- Device idle expiry default (30 days?).
