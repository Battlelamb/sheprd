//! One outstanding virtual device operation, including capture and delivery. An old
//! daemon rejects the optional poll, so back off independently of chat.
use super::*;
use crate::display::simulator;
use sheprd_remote_control::control::device_live::Answer;

#[derive(Default)]
struct Poll {
    running: bool,
    retry: Option<Instant>,
}
impl Global for Poll {}

impl Supervisor {
    pub(super) fn poll_device_live(cx: &mut App) {
        let poll = cx.default_global::<Poll>();
        if poll.running || poll.retry.is_some_and(|at| Instant::now() < at) {
            return;
        }
        let this = cx.global::<Self>();
        if !this.config.enabled
            || !matches!(&this.health, Health::Running(s) if s.connected > 0)
            || !this
                .displays
                .as_ref()
                .is_some_and(|tabs| !tabs.simulators.is_empty())
        {
            return;
        }
        let Some(address) = this.address.clone() else {
            return;
        };
        let send = this.send;
        cx.global_mut::<Poll>().running = true;
        let executor = cx.background_executor().clone();
        cx.spawn(async move |cx| {
            let endpoint = address.clone();
            let response = executor
                .spawn(async move { send(&endpoint, &Request::DeviceLiveAsk) })
                .await;
            let ok = match response {
                Ok(Response::DeviceLiveAsk { ask: Some(ask) }) => {
                    let id = ask.id;
                    let boot = ask.boot.clone();
                    let task = cx.update(|cx| {
                        let this = cx.global::<Self>();
                        let running = matches!(&this.health, Health::Running(s)
                            if s.boot_id == ask.boot && s.connected > 0);
                        let published = this.displays.as_ref().is_some_and(|tabs| {
                            tabs.boot_id == ask.boot
                                && tabs
                                    .simulators
                                    .iter()
                                    .any(|row| row.id == ask.target && row.pane == ask.command.pane)
                        });
                        if this.config.enabled
                            && this.address.as_ref() == Some(&address)
                            && running
                            && published
                        {
                            simulator::perform(*ask, cx)
                        } else {
                            Task::ready(Answer::Ended)
                        }
                    });
                    let answer = task.await;
                    executor
                        .spawn(async move {
                            let reply = Request::DeviceLiveAnswer { boot, id, answer };
                            matches!(send(&address, &reply), Ok(Response::Done))
                        })
                        .await
                }
                Ok(Response::DeviceLiveAsk { ask: None }) => true,
                _ => false,
            };
            cx.update(|cx| {
                let poll = cx.global_mut::<Poll>();
                poll.running = false;
                poll.retry = (!ok).then(|| Instant::now() + Duration::from_secs(15));
                Self::poll_device_live(cx);
            });
        })
        .detach();
    }
}
