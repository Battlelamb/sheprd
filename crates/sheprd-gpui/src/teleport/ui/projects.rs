//! A host can have several clones of the same repository. Only ask for
//! another choice when discovery finds more than one possible landing.
use super::*;

impl Teleport {
    pub(super) fn choose_again(&mut self) {
        if !matches!(self.stage, Stage::Projects(_) | Stage::Ready(..)) {
            return;
        }
        self.cancelled.store(true, Ordering::Release);
        // Discard late scan results and the entire old selection, including
        // permission to send any private files to the previous destination.
        self.events = mpsc::channel().1;
        self.scan = Scan::Idle;
        self.selected = None;
        self.scroll = ScrollHandle::new();
        self.file_scroll = ScrollHandle::new();
        self.stage = Stage::Choosing;
    }

    pub(super) fn review(&mut self) {
        let Some(index) = self.selected else { return };
        let source = self.source.clone();
        let place = match &self.stage {
            Stage::Choosing => {
                let Some(host) = self.hosts.get(index).cloned() else {
                    return;
                };
                let place = host.place.clone();
                self.restart(move |sender, cancelled| {
                    let reviewed =
                        job::destinations(&source, &host, cancelled).and_then(|mut choices| {
                            if choices.len() > 1 {
                                return Ok(Event::Projects(choices));
                            }
                            let candidate = choices.pop().ok_or(Error::WorkspaceGone)?;
                            Ok(review_project(&source, candidate, cancelled))
                        });
                    let _ =
                        sender.send(reviewed.unwrap_or_else(|error| Event::Reviewed(Err(error))));
                });
                place
            }
            Stage::Projects(projects) => {
                let Some(project) = projects.get(index).cloned() else {
                    return;
                };
                let place = project.place.clone();
                self.restart(move |sender, cancelled| {
                    let _ = sender.send(review_project(&source, project, cancelled));
                });
                place
            }
            _ => return,
        };
        self.selected = None;
        self.scroll = ScrollHandle::new();
        self.stage = Stage::Reviewing(place);
    }
}

fn review_project(source: &Source, candidate: Candidate, cancelled: &AtomicBool) -> Event {
    Event::Reviewed(
        job::review(source, &candidate, cancelled).map(|review| Box::new((candidate, review))),
    )
}

impl SheprdWindow {
    pub(super) fn render_projects(
        &self,
        body: Div,
        projects: &[Candidate],
        selected: Option<usize>,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = &self.theme;
        let mut body = body.child(div().flex_none().child(fl!("teleport-choose-project")));
        for (index, candidate) in projects.iter().enumerate() {
            let job::Destination::Open { repository, .. } = &candidate.destination else {
                continue;
            };
            body = body.child(
                div()
                    .id(("teleport-project", index))
                    .flex_none()
                    .debug_selector(move || format!("teleport-project-{index}"))
                    .px(px(10.))
                    .py(px(6.))
                    .rounded(px(crate::config::corners::CONTROL))
                    .cursor_pointer()
                    .when(selected == Some(index), |row| row.bg(rgb(theme.active)))
                    .hover(|row| row.bg(rgb(theme.active)))
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(text::destination(candidate)),
                    )
                    .child(
                        div()
                            .text_color(rgb(theme.subtext()))
                            .whitespace_normal()
                            .child(repository.key.clone()),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        if let Some(teleport) = &mut this.teleport
                            && matches!(teleport.stage, Stage::Projects(_))
                        {
                            teleport.selected = Some(index);
                            teleport.review();
                            cx.notify();
                        }
                    })),
            );
        }
        body
    }
}
