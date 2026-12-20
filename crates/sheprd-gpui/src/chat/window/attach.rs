//! Window-side attachment helpers: cross-host resting targets, proactive SSH
//! multiplexer warming, and async local disk transcript cache I/O.

use crate::{
    SheprdWindow,
    chat::{Route, Target, cache, discovery, link},
};
use gpui::{AppContext as _, Context};
use std::{collections::HashSet, sync::Arc, time::Instant};

impl SheprdWindow {
    /// Every live chat target across all connected endpoints plus herdr-core
    /// tabs, so switching between connected hosts rests the previous host's
    /// chats instead of dropping their transcripts and cursors.
    pub(super) fn resting_known_chat_targets(
        &self,
        enabled: bool,
        selected_known: &[Target],
    ) -> Vec<Target> {
        if !enabled {
            return Vec::new();
        }
        let mut resting = selected_known.to_vec();
        // A host reconnecting lists no chats, though its programs still run:
        // theirs rest until it answers, rather than loading from nothing.
        for endpoint in &self.endpoints {
            if endpoint.enabled
                && endpoint.outage().is_some()
                && let Some(route) = discovery::remote_route(&endpoint.connection.target)
            {
                for target in self.chats.herdr_chats_on(&route) {
                    if !resting.contains(&target) {
                        resting.push(target);
                    }
                }
            }
        }
        for (index, endpoint) in self.endpoints.iter().enumerate() {
            if index == self.selected_endpoint || endpoint.outage().is_some() {
                continue;
            }
            let Some(other_route) = discovery::route(&endpoint.connection.target, &endpoint.live)
            else {
                continue;
            };
            let Some(snapshot) = endpoint.live.snapshot.as_deref() else {
                continue;
            };
            let targets = discovery::with_mirrors(
                discovery::targets(snapshot, Some(&other_route)),
                snapshot,
                Some(&other_route),
                &self.config.chat.mirrors,
                self.config.chat.render_existing,
            );
            for target in targets {
                if !resting.contains(&target) {
                    resting.push(target);
                }
            }
        }
        resting
    }

    /// Proactively warms `sheprd-acp multiplex` off the UI thread for every
    /// online SSH host that currently reports at least one ACP chat endpoint.
    pub(super) fn prewarm_chat_multiplexers(&self) {
        self.prewarm_chat_multiplexers_with(link::prewarm_mux);
    }

    pub(in crate::chat) fn prewarm_chat_multiplexers_with(
        &self,
        mut warm: impl FnMut(&str) -> bool,
    ) {
        if !self.config.features.acp_chats {
            return;
        }
        let mut hosts: HashSet<String> = HashSet::new();
        for endpoint in &self.endpoints {
            if endpoint.outage().is_some() {
                continue;
            }
            let Some(Route::Ssh(host)) =
                discovery::route(&endpoint.connection.target, &endpoint.live)
            else {
                continue;
            };
            let has_acp = endpoint.live.snapshot.as_deref().is_some_and(|snapshot| {
                snapshot
                    .agents
                    .iter()
                    .any(|agent| discovery::endpoint(&agent.tokens).is_some())
            });
            if has_acp {
                hosts.insert(host);
            }
        }
        for target in self.core_chat_targets() {
            if target.existing.is_none()
                && let Route::Ssh(host) = target.route
            {
                hosts.insert(host);
            }
        }
        for host in hosts {
            let _ = warm(&host);
        }
    }

    /// Dispatches one-time background disk cache reads for newly attached cold
    /// `herdr-acp` panes so they can render immediately and dial with `since`.
    pub(super) fn dispatch_chat_cache_loads(&mut self, cx: &mut Context<Self>) {
        let Some(store) = cache::TranscriptCache::store(cx) else {
            return;
        };
        for target in self.chats.take_cache_lookups() {
            let key = cache::Key::for_target(&target);
            let store = Arc::clone(&store);
            let task = cx.background_spawn(async move { store.load(&key) });
            cx.spawn(async move |this, cx| {
                let loaded = task.await;
                let _ = this.update(cx, |this, cx| {
                    this.finish_chat_cache_load(&target, loaded, cx);
                });
            })
            .detach();
        }
    }

    fn finish_chat_cache_load(
        &mut self,
        target: &Target,
        loaded: Option<cache::CachedTranscript>,
        cx: &mut Context<Self>,
    ) {
        let selected_route = self
            .endpoints
            .get(self.selected_endpoint)
            .and_then(|endpoint| discovery::route(&endpoint.connection.target, &self.live));
        let on_screen = self.on_screen_chat_panes(cx);
        let painted = self.chat_turns.panes();
        let shown = crate::chat::background::is_shown_target(
            target,
            selected_route.as_ref(),
            &on_screen,
            &painted,
        );
        if self.chats.finish_cache_lookup(target, loaded, shown) {
            self.redraw_terminal(cx);
        }
    }

    /// Hands debounced live and rested transcript snapshots to the background
    /// cache writer without blocking the UI thread.
    pub(in crate::chat) fn flush_chat_cache_writes(&mut self, now: Instant, cx: &gpui::App) {
        for (target, item) in self.chats.take_cache_writes(now) {
            cache::TranscriptCache::save(cx, &target, item);
        }
    }
}
