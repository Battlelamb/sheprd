# Plan: agent tabs in the chat rail

Agents can open their own tabs in a chat's right pane (the rail) and fill them
with small interactive views: a logo with sliders, a benchmark chart, a diff
summary. The person asks for this with one click on **+**, and from then on
the agent shows results there. The idea comes from Pi Roam's HTML widgets
(`earendil-works/pi`, `apps/roam/plugins/html-widgets`), where the agent writes
a whole HTML document that runs beside the chat, keeps every version, and shares
one JSON state with the person. Read `AGENTS.md` first; its rules apply
throughout.

## Decisions

| Question | Decision |
| --- | --- |
| Layout | Text tabs along the top of the rail (mockup A). **Context** (the rail's existing name, called Session in the mockups) comes first: today's rail (pull requests, TODO, shells, changed files), never closable. Agent tabs follow; past three, the rest go in a `▾` menu that also lists recently closed tabs. |
| Kinds | Three, marked by a small colored square on the tab: **Luau** (a `sheprd.mod` chunk drawn with `@sheprd/ui`, as chat Luau widgets are), **HTML static** (drawn natively with litehtml, no scripts), **HTML live** (a `wry` web view with scripts). |
| **+** button | Behavior 3: one click opens a placeholder tab ("Claude is building…") at once and sends the agent "show me this as UI"; the agent picks what to build from the conversation. |
| Mode | Pressing **+** turns on a per-chat mode, shown as a thin bar under the tabs ("Claude shows results in tabs here") with a switch. While on, each turn's Sheprd note carries a `<rail-tabs mode="on">` section listing open and closed tabs. |
| Closing | ✕ on agent tabs (on hover, always on the front tab). Undo for 4 s, then **Recently closed** in `▾`, with versions and state kept. The note tells the agent which tabs the person closed and not to reopen them unless asked. Closing the last agent tab turns the mode off. |
| Versions | Every write is a new version; an HTML tab shows a version bar (‹ v3 of 3 ›). A blue dot marks a tab written while it was not in front. |
| State | One JSON object per tab, shared between the person's controls and the agent (`state` / `change_state`), like Roam's `pi.state`. Sending values into the chat stays explicit (`send`). |

## Shape

```text
agent writes <chat>.tabs/ID.luau, then rail_tab_write(id, title)
                                                    │ sheprd-acp checks the file,
                                                    │ keeps it as .versions/ID.N.luau
                                                    ▼
          transcript: id, title, version, hash ──► rail tab bar
          LoadRailTab when a tab comes to the front ──► tab body
                                                    │
         Luau: chat widget runtime   HTML static: litehtml → GPUI   HTML live: wry, only while in front
```

- **Files.** A tab is a file, not part of the transcript: the agent writes
  `ID.luau` in the chat's own folder (`<endpoint dir>/<chat>.tabs`, mode
  0700), and the note names that folder. `rail_tab_write(id, title)` checks the
  file and runs it once; the chat program copies each changed source to
  `.versions/ID.N.luau`, keeps the last four, and records only `id`, `title`,
  `version`, and the SHA-256 of the source. An unchanged file keeps its version.
- **Loading.** Clients send `Command::LoadRailTab { id }` when a tab comes to
  the front and get `ServerMessage::RailTabSource` on their own connection,
  like `LoadMedia`. The GUI keeps sources by hash, shows "Loading this tab…"
  until one arrives, and does not ask again for a version that failed.
- **Tool.** Add `rail_tab_write`, `rail_tab_state`, and `rail_tab_close` beside
  `rail_upsert` and `show` in `crates/sheprd-acp/src/rail_mcp`. Bounds follow
  the existing rail and widget limits (source size, tabs per chat, versions
  kept per tab).
- **Note.** `crates/sheprd-acp/src/context/note.rs` gains the `rail-tabs`
  section, sent only when the mode or the set of tabs changed since the last
  note, as other sections are.
- **Rail.** `crates/sheprd-gpui/src/chat/rail_state.rs` keeps the tabs, the
  front tab, the mode, and recently closed tabs; the rail view draws the tab
  bar. The tab, placeholder, and close all show within 50 ms, before the agent
  answers (`docs/engineering-guide.md#ui-feedback`).
- **Luau.** Reuse the chat Luau widget runtime (`chat/widgets/luau.rs`) for
  tab bodies, so the person sees one look and one set of controls.
- **HTML static.** Use Moonmail's native renderer once Moonframe offers it as
  shared components (below), not a copy: litehtml layout off the UI thread,
  flat display primitives drawn in GPUI, its byte, element, and depth caps, and
  remote resources blocked. Sheprd takes it through its existing pinned
  `moonframe` git dependency, behind a Cargo feature; litehtml is C++ built with
  `cc`, so check the Linux and Windows CI builds and review the dependency
  (`docs/engineering-guide.md#dependencies-and-features`).

## Moonframe HTML components

Moonmail's renderer is split between `moonmail-render` (layout, no GPUI) and
`moonmail-app`'s `native_reader` (GPUI painting, selection, text measuring).
Moltis needs it too, so it moves into Moonframe as two crates, with Moonmail as
their first client:

| Crate | From | Holds |
| --- | --- | --- |
| `moonframe-html` | `moonmail-render` | litehtml layout to a `DisplayList` on a `LayoutWorker`, the HTML limits, plain-text fallback, image decoding with limits. No GPUI, so non-GPUI apps can use it. Email words become general: `cid_images` turns into resources the caller resolves, and a policy says what may load. |
| `moonframe-html-view` | `native_reader` (+ `paint`, `measure`) | A GPUI element: paints the display list, text selection and copy, link clicks as events, the image texture cache, the GPUI text measurer, theme colors. |

Moonmail keeps what is about mail: finding `cid:` parts, **Load images**, and
its reader style. A Luau element for Moonframe's UI (`html { source = … }`)
can follow so mods and layouts can show a document too. Sheprd's static HTML
tabs wait for these crates.
- **HTML live.** Reuse the inline chat page's `wry` web view and its
  `sheprd.send` bridge, extended with `sheprd.state`. Start it only while the
  tab is in front and drop it when hidden, so many tabs stay cheap.
- **Phone.** Tabs and their state travel with the chat; the phone shows Luau
  and static HTML natively, and live HTML in its web view.

## Order

1. Done (with step 2): protocol revision 19 (`Transcript::rail_tabs`,
   `Change::RailTab*`, `Command::{Write,Close,Reopen}RailTab`,
   `Command::SetRailTabs`, `Command::LoadRailTab`), tabs as files with kept
   versions, `rail_tab_write`, the note section, and the rail's
   tab row with Context, agent Luau tabs, close, undo, recently closed, and
   the mode bar.
2. Done: **+** (behavior 3) with its placeholder tab.
   Still owed: a `sheprd chat rail` command for tabs, the phone, and the
   custom Luau rail layout (it shows no tabs yet), and removing a chat's tab
   folder when the chat is deleted.
3. Shared state (`rail_tab_state`, `sheprd.state`) and versions.
4. HTML live tabs.
5. In Moonframe: `moonframe-html` and `moonframe-html-view`, with Moonmail
   moved onto them.
6. HTML static tabs on those crates.

## Later

- **+** behaviors 1 (an empty tab with ideas and a prompt box) and 2 (a menu
  with ideas and a "keep adding tabs" checkbox), if one click proves too blunt.
- Moving a tab into its own Sheprd tab or window.
