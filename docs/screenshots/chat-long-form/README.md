# Long-form chat composer

macOS captures of the native chat with its composer grown into the
long-form Markdown editor. The conversation and draft are synthetic; no
personal session is included.

- [Composer with the expand button](collapsed-dark.png), beside the
  microphone.
- [Write, dark theme](write-dark.png): the Markdown toolbar, the draft's
  save state, and its word count.
- [Preview, dark theme](preview-dark.png).
- [Write, light theme](write-light.png).
- [Preview, light theme](preview-light.png).
- [Narrow window](narrow.png): the toolbar stays on one row; the buttons
  that do not fit move under "…".
- [Narrow window, "…" open](narrow-more.png).

There is no before capture: the composer had no expanded editor.

Build the fixture with:

```sh
cargo build --locked -p sheprd-gpui --bin sheprd --features integration-test,mockup
```

Run it with `HERDR_TEST_RICH_CHAT=conversation`,
`HERDR_TEST_RICH_CHAT_DRAFT` set to the draft,
`HERDR_TEST_RICH_CHAT_LONG_FORM=write`, `preview`, or `more` (the "…" menu
open),
`HERDR_TEST_RICH_CHAT_CAPTURE=/absolute/output.png`, and `--sidebar-test`.
Set `HERDR_TEST_RICH_CHAT_THEME=light` or `HERDR_TEST_RICH_CHAT_SIZE=narrow`
for the other variants; the collapsed capture uses `HERDR_TEST_RICH_CHAT=user`
without `HERDR_TEST_RICH_CHAT_LONG_FORM`. Use private `HOME`,
`XDG_CONFIG_HOME`, `XDG_STATE_HOME`, `XDG_CACHE_HOME`, `XDG_DATA_HOME`, and
`HERDR_CONFIG_PATH` when capturing. Captures were resized to 1600 px wide.
