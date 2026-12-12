# Live workspace tabs on iOS and Android

Choose a web tab in the paired computer’s workspace. **Request live view** asks to see the existing page on that Mac, including an agent's localhost development site. The browser keeps its cookies, storage and JavaScript state on the computer. The phone receives images of the viewport and can see whatever is drawn there. Share only a page you trust.

On iOS, **Preview on phone** renders a served page separately in the phone's web view. **Open on phone** opens a public URL locally. Neither attaches to the Mac's browser session. Older hosts keep their existing behavior. Android lists the web tabs that advertise live support.

## Use the tab together

1. On the Mac, look for **Phone request** on the tab. Check the device and page, then choose **Allow once**. The request never brings the window or tab forward. The agent can keep working while the phone watches.
2. Choose **Take control** on the phone. Approve this separate request in the same desktop tab. While the phone controls it, the Mac shows the device and a **Stop** button in place of the page. The same WebKit view stays loaded outside the window's keyboard responder chain.
3. Tap a link or button. Swipe up or down at fit size to scroll the page. Pinch or magnify to inspect details, then drag to pan locally. Return to fit size to scroll the page again. If a refresh overlaps a gesture, check the new image and try again. The phone never moves that gesture onto a newer frame. Magnifying preserves the actual desktop layout.
4. Tap a plain text field, search field or textarea, then choose the keyboard and insert a short line of text. Main-frame JavaScript alerts, confirmations and prompts appear as page dialogs. Never enter secrets, including in prompts. Controls that require trusted system keystrokes, file pickers, arbitrary drag gestures and rich editors are unsupported.
5. Use page back, forward, reload or the address button. The address omits the query and fragment. Typed addresses and **+** require the same scheme, host and port. **+** adds a background tab in the same workspace. It receives no access grant. A link or history step that leaves the approved origin ends sharing.
6. **Hand back** returns to watching. **Done** or **Stop** ends the session. Backgrounding the app, losing the connection or closing the tab requires a fresh request. After a timeout check what happened before repeating any action.

Only one phone session can be active per desktop. The tab must already be loaded in one window. A newly created or restored background tab may need to be opened on the Mac first. Local files, editors, other apps, whole displays and Linux or Windows hosts are outside live tab control. No mobile viewport emulation is applied.

Agents should read `phone_controlled` in `sheprd browser list --json` and wait for handback. Sheprd guards its tab operations during control. This does not suspend the agent, external tools, the site or its development server.

## Host contract

The Mac publishes the optional live capability with the existing browser snapshot. The paired daemon projects `live: true` on web rows. Clients send a bearer-authenticated `POST /api/v2/browser/{tab}/live` over the existing computer link. For example, an initial request could contain

```json
{"workspace":"w1","session":"2a9c9059-1054-42da-8542-d77396337d65","frame":0,"action":{"kind":"watch"}}
```

The daemon derives device identity from authentication, checks the published workspace, tab, capability and boot, and sends a bounded request through the desktop mailbox. The desktop checks the actual page instance and origin. Approvals are transient, expire after a minute pending, and lapse after six seconds without a heartbeat. Commands use a new UUID per visit.

- Poll with `frame` while `waiting`. A `ready` reply supplies a bounded base64 JPEG, control state and a fresh frame number. An `unchanged` reply renews the number without transferring another image. Keep one request in flight, slow down on identical frames and stop polling offscreen.
- `claim` requests control. `release` hands back. `stop` ends sharing. `tap` uses x and y from 0 through 9999 relative to the image. `scroll` takes a signed vertical distance. `insert`, `navigate`, `new_tab`, `reload`, `back` and `forward` require control. A `dialog` has its own single-use number for a response.
- Host input consumes the current frame. A dedicated WebKit script world checks the document, viewport, scroll, focus, DOM mutations and a two-second deadline for page interaction. Before a tap, the host compares a new capture to the image the phone received and checks element positions and nested scrolling at hit testing. Only a field tapped under the current grant can receive text. A stale action requires a fresh view and a deliberate retry. No input goes through a chat or offline queue.
- Frames and commands use the paired link. No arbitrary script, cookie export, OS input or clipboard bridge is exposed. The host refuses common password, payment, one-time code and file inputs and embedded frames. The guard inspects nested open shadow roots and, on macOS 27 and later, closed roots. Older WebKit versions cannot inspect closed roots. Pages with more than 20,000 elements are refused. These checks cannot identify every secret rendered in text, graphics or custom controls.
- On macOS, `swift scripts/check-browser-live.swift` exercises hidden capture, the isolated input script and first-responder preservation using only synthetic HTML in a nonactivating panel. Paired-device QA should also cover consent, a pending dialog on disconnect, agent contention, slow links, origin changes and desktop restoration.
