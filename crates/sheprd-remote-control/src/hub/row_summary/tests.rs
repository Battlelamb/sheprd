use crate::hub::row_summary::*;

#[test]
fn running_summaries_are_bounded() {
    let slots: Vec<Slot> = (0..MAX_RUNNING).map(|_| Slot::take().unwrap()).collect();
    assert!(matches!(Slot::take(), Err(Error::Busy)));
    drop(slots);
    assert!(Slot::take().is_ok());
}

#[test]
fn failures_answer_with_their_own_status() {
    use axum::http::StatusCode;
    assert_eq!(Error::Busy.status(), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(
        Error::from(one_shot::Error::NoAgent).status(),
        StatusCode::CONFLICT
    );
    assert_eq!(
        Error::from(one_shot::Error::TimedOut).status(),
        StatusCode::GATEWAY_TIMEOUT
    );
    assert_eq!(
        Error::from(one_shot::Error::Empty).status(),
        StatusCode::BAD_GATEWAY
    );
}

#[test]
fn summary_failures_name_the_right_agent_and_explain_recovery() {
    let reason = |requested, agent, error| {
        Error::unanswered(requested, one_shot::Unanswered { agent, error }).reason()
    };
    let codex = one_shot::agent_for("Codex");
    let claude = one_shot::agent_for("Claude");
    assert_eq!(
        reason(codex, codex, one_shot::Error::TimedOut),
        "Codex took too long to answer"
    );
    assert_eq!(
        reason(codex, claude, one_shot::Error::Api(429)),
        "Codex gave no summary. Claude rate limit reached. Try again later."
    );
    assert_eq!(
        reason(claude, claude, one_shot::Error::Api(401)),
        "Sign in to Claude on this computer."
    );
    assert_eq!(one_shot::agent_for("codex"), Agent::Codex);
    assert_eq!(one_shot::agent_for("Gemini"), Agent::Claude);
    assert_eq!(one_shot::agent_for("unknown"), Agent::Claude);
}
