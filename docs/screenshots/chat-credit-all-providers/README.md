# Chat credit across all models and providers

macOS captures of the native chat renderer showing the composer credit line and
24-hour usage bars across plan-read-only providers and unsupported providers.
All transcripts and usage numbers are synthetic; no personal session is
included.

- [Before](before.png): chat without a credit estimate shown.
- [Plan-read provider (dark)](plan-dark.png): Antigravity (`Gemini Neon`) showing last-hour `%`, weekly pace, and 24-hour `%` bars.
- [Plan-read provider (light)](plan-light.png): same Antigravity view in light mode.
- [Unsupported provider with tokens (dark)](unsupported-dark.png): Pi (`Qwen3 Coder`) showing `usage: provider not supported`, token counts without cost, and 24-hour token bars.
- [Unsupported provider (narrow)](unsupported-narrow.png): narrow window verifying text stays readable without overlapping bars.

Build the fixture with:

```sh
cargo build --locked -p sheprd-gpui --bin sheprd --features integration-test,mockup
```

Run with `HERDR_TEST_RICH_CHAT=credit-before`, `credit-plan`, or
`credit-unsupported`, `HERDR_TEST_RICH_CHAT_CAPTURE=/absolute/output.png`, and
`--sidebar-test` (plus `HERDR_TEST_RICH_CHAT_THEME=light` or
`HERDR_TEST_RICH_CHAT_SIZE=narrow`). Use private `HOME`, `XDG_CONFIG_HOME`,
`XDG_STATE_HOME`, and `HERDR_CONFIG_PATH`.
