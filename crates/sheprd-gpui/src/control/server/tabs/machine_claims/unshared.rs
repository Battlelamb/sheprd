//! What a reservation shares with a machine broker where there is none:
//! nothing. Only the tests of the reservations themselves use it.
#![allow(dead_code)]

pub(super) struct Lease;

#[derive(Default)]
pub(super) struct Shared {
    pub(super) lease: Option<Lease>,
    pub(super) state: State,
}

#[derive(Default)]
pub(super) enum State {
    #[default]
    Driving,
    Paused(String),
    Ended(String),
}
