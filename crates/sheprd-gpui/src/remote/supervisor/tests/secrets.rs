use super::*;
use crate::agent_interactions::{
    EscalationLevel, InteractionStore, SourceKey, UpsertInteraction, parse,
};
use sheprd_chat_protocol::EndpointId;
use sheprd_remote_control::control::vault::{Answered, Offer};
use std::sync::Mutex;

static OFFERS: Mutex<Vec<Offer>> = Mutex::new(Vec::new());

/// A daemon whose phone answers each request it hears of a second time.
fn answering(_: &Path, request: &Request) -> Result<Response, control::Error> {
    match request {
        Request::Status => Ok(Response::Status(status(1))),
        Request::Devices => Ok(Response::Devices { devices: vec![] }),
        Request::SecretRequests(offer) => {
            let mut offers = OFFERS.lock().unwrap();
            let known = |id: &str| offers.iter().flat_map(|o| &o.requests).any(|r| r.id == id);
            let answered = offer
                .requests
                .iter()
                .map(|request| &request.id)
                .chain(&offer.taking)
                .filter(|id| known(id))
                .map(|id| Answered {
                    id: id.clone(),
                    summary: "Injected API_KEY".into(),
                })
                .collect();
            offers.push(offer.clone());
            Ok(Response::SecretRequests { answered })
        }
        _ => Ok(Response::Done),
    }
}

fn ask(cx: &mut App) -> String {
    InteractionStore::global(cx).update(cx, |store, _| {
        let id = store.upsert(UpsertInteraction {
            source: SourceKey {
                window_id: None,
                pane_id: Some("p1".into()),
            },
            agent_label: "Agent".into(),
            workspace_label: "Work".into(),
            workspace_root: None,
            entry_id: None,
            source_revision: None,
            directive_index: None,
            parsed: parse::parse_block(
                parse::BlockDirective::Secret,
                "Provide the key",
                "key: API_KEY\ndest: env-file:.env.local\nRun the tests",
            ),
            display_level: EscalationLevel::WindowModal,
            manual_open: true,
            now: Instant::now(),
            volume: 0,
        });
        store.offer_secret(&id, EndpointId::random());
        id
    })
}

fn offered(cx: &mut App) -> usize {
    InteractionStore::global(cx)
        .read(cx)
        .offered_secrets()
        .len()
}

#[gpui::test]
async fn a_modal_secret_is_offered_until_a_phone_answers(cx: &mut TestAppContext) {
    cx.update(|cx| {
        Supervisor::fixture(cx, on(), answering);
        Supervisor::set_health(cx, Health::Running(Box::new(status(1))), None);
    });
    let offers = || OFFERS.lock().unwrap().len();

    // Nothing asked, nothing sent.
    cx.update(Supervisor::poll_secrets);
    cx.run_until_parked();
    assert_eq!(offers(), 0);

    cx.update(ask);
    cx.update(Supervisor::poll_secrets);
    cx.run_until_parked();
    let first = OFFERS.lock().unwrap()[0].requests[0].clone();
    assert_eq!(
        (&*first.key, &*first.dest, &*first.title, &*first.reason),
        (
            "API_KEY",
            "env-file:.env.local",
            "Provide the key",
            "Run the tests"
        )
    );
    // Not again until it is due, and the phone's answer closes it.
    cx.update(Supervisor::poll_secrets);
    cx.run_until_parked();
    assert_eq!(offers(), 1);
    assert_eq!(cx.update(offered), 1);
    cx.update(|cx| cx.global_mut::<Supervisor>().secrets.due = None);
    cx.update(Supervisor::poll_secrets);
    cx.run_until_parked();
    assert_eq!(cx.update(offered), 0);

    // The next offer says nothing is open.
    cx.update(|cx| cx.global_mut::<Supervisor>().secrets.due = None);
    cx.update(Supervisor::poll_secrets);
    cx.run_until_parked();
    assert_eq!(OFFERS.lock().unwrap().last().unwrap().requests, []);

    // Taken here after a phone was first, the phone's receipt stands.
    let taken = cx.update(|cx| Supervisor::take_secret(cx, &first.id)).await;
    assert_eq!(taken, Take::Phone("Injected API_KEY".into()));
    let taken = cx.update(|cx| Supervisor::take_secret(cx, "cmd-new")).await;
    assert_eq!(taken, Take::Ours);
}

/// A daemon that cannot say whether a phone answered.
fn silent(_: &Path, request: &Request) -> Result<Response, control::Error> {
    match request {
        Request::Status => Ok(Response::Status(status(1))),
        Request::SecretRequests(_) => Err(control::Error::NoAnswer),
        _ => Ok(Response::Done),
    }
}

/// No daemon listens.
fn away(_: &Path, _: &Request) -> Result<Response, control::Error> {
    Err(control::Error::Connect(std::io::ErrorKind::NotFound.into()))
}

#[gpui::test]
async fn a_take_the_daemon_cannot_confirm_writes_nothing(cx: &mut TestAppContext) {
    cx.update(|cx| {
        Supervisor::fixture(cx, on(), silent);
        Supervisor::set_health(cx, Health::Running(Box::new(status(1))), None);
        // The daemon took an offer before, so phones may have seen it.
        cx.global_mut::<Supervisor>().secrets.supported = true;
    });
    let taken = cx.update(|cx| Supervisor::take_secret(cx, "cmd-a")).await;
    assert!(matches!(taken, Take::Unknown(_)), "{taken:?}");
}

#[gpui::test]
async fn a_daemon_older_than_offers_leaves_the_answer_to_the_desktop(cx: &mut TestAppContext) {
    cx.update(|cx| {
        Supervisor::fixture(cx, on(), silent);
        Supervisor::set_health(cx, Health::Running(Box::new(status(1))), None);
    });
    cx.update(ask);
    // Its renewal is refused as an older daemon refuses what it cannot read.
    cx.update(Supervisor::poll_secrets);
    cx.run_until_parked();
    assert!(!cx.update(|cx| cx.global::<Supervisor>().secrets.supported));
    let taken = cx.update(|cx| Supervisor::take_secret(cx, "cmd-a")).await;
    assert_eq!(taken, Take::Ours);
}

#[gpui::test]
async fn without_a_daemon_the_desktop_answers(cx: &mut TestAppContext) {
    cx.update(|cx| {
        Supervisor::fixture(cx, on(), away);
        Supervisor::set_health(cx, Health::NotRunning("stopped".into()), None);
    });
    let taken = cx.update(|cx| Supervisor::take_secret(cx, "cmd-a")).await;
    assert_eq!(taken, Take::Ours);
}
