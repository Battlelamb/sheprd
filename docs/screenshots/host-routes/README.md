# Host connection route menu and picker

Native macOS screenshots for deduplicated hosts, the host right-click menu's
active transport indicator, and the **Connection…** route picker (`Page::DeviceRoute`).

- `host-menu-{dark,light}.png`: sidebar with deduplicated hosts (`studio-1` via
  Local LAN, `studio-2` via Tailscale, `build-01` via Relay) and the right-click
  context menu showing the currently used transport and ping (`Local · 1 ms`).
- `route-picker-{dark,light}.png`: the **Connection · studio-1** route picker
  listing **Auto (local, relay, Tailscale)** alongside Local (`1 ms`, Active),
  Relay (`fra1`, `45 ms`), and Tailscale (`8 ms`) with **Re-check**.

Themes are Catppuccin Mocha and Catppuccin Latte at 760×560 points. The fixture
is isolated and does not contact any network host or daemon. Reproduce with an
absolute output directory:

```sh
HERDR_TEST_HOST_ROUTES_CAPTURE=/absolute/path/docs/screenshots/host-routes \
  cargo test --locked -p sheprd-gpui --features integration-test,mockup \
  --test live_gui native_host_routes -- --ignored --nocapture --test-threads=1
```
