# `sheprd-machine-broker-client`

Standalone protocol types and blocking local-socket client for
`sheprd-machine-broker`.

Designed for reuse by Sheprd, Moltis, ms-hub, menu bar apps, and standalone
MCP servers without depending on GPUI, Tokio, or macOS frameworks.

## Quick start

```rust,no_run
use sheprd_machine_broker_client::{
    Client,
    protocol::{ClaimTarget, LeasePolicy, Owner, OwnerKind},
};

let mut client = Client::connect_default()?;
let owner = Owner::new("moltis-1", "Moltis", OwnerKind::Agent)?;
let lease = client.claim(
    ClaimTarget::Image {
        image: "macos-dev".into(),
        name_prefix: Some("moltis".into()),
    },
    owner,
    LeasePolicy::disposable(120),
)?;
client.start(&lease.lease_id)?;
let exec = client.agent_exec(&lease.lease_id, vec!["uname".into(), "-a".into()], None, 30_000)?;
println!("{}", exec.stdout);
client.release(&lease.lease_id)?;
# Ok::<(), sheprd_machine_broker_client::Error>(())
```
