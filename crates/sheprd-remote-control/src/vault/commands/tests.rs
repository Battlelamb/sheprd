use super::*;
use sheprd_chat_protocol::EndpointId;

fn request(id: &str) -> CommandRequest {
    CommandRequest {
        id: id.into(),
        endpoint: EndpointId::random(),
        key: "API_KEY".into(),
        dest: "env-file:.env.local".into(),
        title: "Provide API_KEY".into(),
        reason: String::new(),
    }
}

fn offer(requests: &[&CommandRequest], taking: Option<&str>) -> Offer {
    Offer {
        requests: requests.iter().copied().cloned().collect(),
        taking: taking.map(str::to_owned),
    }
}

#[test]
fn an_offer_lapses_unless_renewed() {
    let commands = Commands::default();
    let (a, now) = (request("a"), Instant::now());
    assert_eq!(commands.open(now), []);
    commands.offer(offer(&[&a], None), now);
    assert_eq!(commands.open(now), std::slice::from_ref(&a));
    assert_eq!(commands.open(now + LEASE), []);
    commands.offer(offer(&[&a], None), now + LEASE);
    assert_eq!(commands.open(now + LEASE), [a]);
}

#[test]
fn sheprd_hears_of_a_phones_answer_until_it_closes_the_card() {
    let commands = Commands::default();
    let (a, b, now) = (request("a"), request("b"), Instant::now());
    commands.offer(offer(&[&a, &b], None), now);
    commands.answer("a", "Injected");
    assert_eq!(commands.open(now), std::slice::from_ref(&b));
    for _ in 0..2 {
        let heard = commands.offer(offer(&[&a, &b], None), now);
        assert_eq!(heard.len(), 1);
        assert_eq!((&*heard[0].id, &*heard[0].summary), ("a", "Injected"));
        // Offered by a Sheprd that had not heard, it does not open again.
        assert_eq!(commands.open(now), std::slice::from_ref(&b));
    }
    assert_eq!(commands.offer(offer(&[&b], None), now), []);
}

#[test]
fn a_request_taken_by_the_desktop_is_closed_unless_a_phone_was_first() {
    let commands = Commands::default();
    let (a, b, now) = (request("a"), request("b"), Instant::now());
    commands.offer(offer(&[&a, &b], None), now);
    assert_eq!(commands.offer(offer(&[&a, &b], Some("a")), now), []);
    assert_eq!(commands.open(now), std::slice::from_ref(&b));
    commands.answer("b", "Injected");
    let heard = commands.offer(offer(&[], Some("b")), now);
    assert_eq!(heard[0].id, "b");
}

#[test]
fn an_offer_sent_before_a_take_does_not_open_it_again() {
    let commands = Commands::default();
    let (a, b, now) = (request("a"), request("b"), Instant::now());
    commands.offer(offer(&[&a, &b], None), now);
    commands.offer(offer(&[&b], Some("a")), now);
    // A renewal built before the take arrives after it.
    assert_eq!(commands.offer(offer(&[&a, &b], None), now), []);
    assert_eq!(commands.open(now), std::slice::from_ref(&b));
    // Taken again, it is still the desktop's.
    assert_eq!(commands.offer(offer(&[&b], Some("a")), now), []);
    assert_eq!(commands.open(now), [b]);
}
