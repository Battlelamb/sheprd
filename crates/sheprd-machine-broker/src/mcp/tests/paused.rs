//! What an agent sees while a person uses its machine.

use super::*;
use crate::mcp::SocketTransport;
use sheprd_machine_broker_client::protocol::{LeaseId, Reply};
use sheprd_mcp::{Call, Handler, ToolResult};

fn call<T: super::super::BrokerTransport>(
    handler: &mut BrokerMcpHandler<T>,
    name: &str,
    arguments: Value,
) -> ToolResult {
    handler
        .call(Call {
            name: name.into(),
            arguments: arguments.as_object().cloned().unwrap_or_default(),
            client: None,
        })
        .unwrap()
}

fn take_over(engine: &BrokerEngine<MockBackend>) -> LeaseId {
    let request = Request::TakeOver {
        machine: "dev-mac".into(),
        owner: Owner::new("person", "Fabien", OwnerKind::Human).unwrap(),
        ttl_seconds: None,
        keep_machine: false,
        keep_driver: true,
    };
    let Reply::Claimed { lease } = engine.handle(request).unwrap() else {
        panic!("expected claimed");
    };
    lease.lease_id
}

/// Over the real socket, where only a client that says hello gets `paused`.
#[cfg(unix)]
#[test]
fn an_agent_waits_for_a_person_and_keeps_its_lease() {
    let dir = TempDir::new().unwrap();
    let socket = dir.path().join("broker.sock");
    let engine = Arc::new(BrokerEngine::new(MockBackend::new(2)));
    let _server = crate::server::serve_on(&socket, Arc::clone(&engine)).unwrap();
    let owner = Owner::new("mcp-test", "Claude", OwnerKind::Agent).unwrap();
    let transport = SocketTransport::new(socket, owner.clone());
    let mut agent = BrokerMcpHandler::new(transport, owner, false, None);
    let name = json!({ "name": "dev-mac" });
    assert!(!call(&mut agent, "vm_claim", name.clone()).is_error);
    assert!(!call(&mut agent, "vm_start", name.clone()).is_error);

    let person = take_over(&engine);
    let refused = call(&mut agent, "vm_agent", name.clone());
    assert!(refused.is_error);
    let text = format!("{refused:?}");
    assert!(
        text.contains("Fabien") && text.contains("vm_wait"),
        "{text}"
    );

    let still = call(
        &mut agent,
        "vm_wait",
        json!({ "name": "dev-mac", "timeout_seconds": 1 }),
    );
    assert!(!still.is_error, "{still:?}");
    assert!(format!("{still:?}").contains("still using"), "{still:?}");

    let hand_back = {
        let engine = Arc::clone(&engine);
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(400));
            engine
                .handle(Request::HandBack { lease_id: person })
                .unwrap();
        })
    };
    let settled = call(
        &mut agent,
        "vm_wait",
        json!({ "name": "dev-mac", "timeout_seconds": 20 }),
    );
    hand_back.join().unwrap();
    assert!(format!("{settled:?}").contains("settled"), "{settled:?}");
    assert!(!call(&mut agent, "vm_agent", name).is_error);
}
