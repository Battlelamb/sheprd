//! Keyboard navigation follows the same rows as the pointer. A highlighted
//! file is only a cursor, never permission to send it.
use super::*;

/// The review body contains the destination, ignored files, then tab details.
pub(super) const FILE_SECTION: usize = 1;

impl Teleport {
    fn navigate(&mut self, up: bool) {
        let count = match &self.stage {
            Stage::Choosing => self.hosts.len(),
            Stage::Projects(projects) => projects.len(),
            Stage::Ready(_, review) => match self.scan {
                Scan::Idle | Scan::Failed(_) => 1,
                Scan::Ready => review.ignored.entries().len(),
                Scan::Pending => 0,
            },
            _ => 0,
        };
        if count == 0 {
            return;
        }
        let index = match self.selected {
            None if up => count - 1,
            None => 0,
            Some(index) if up => (index + count - 1) % count,
            Some(index) => (index + 1) % count,
        };
        self.selected = Some(index);
        match self.stage {
            Stage::Choosing => self.scroll.scroll_to_item(index),
            // The project list begins with an instruction.
            Stage::Projects(_) => self.scroll.scroll_to_item(index + 1),
            Stage::Ready(..) => {
                self.scroll.scroll_to_item(FILE_SECTION);
                if matches!(self.scan, Scan::Ready) {
                    self.file_scroll.scroll_to_item(index);
                }
            }
            _ => {}
        }
    }

    fn activate_file(&mut self) {
        let (Stage::Ready(_, review), Some(index)) = (&mut self.stage, self.selected) else {
            return;
        };
        match self.scan {
            Scan::Idle | Scan::Failed(_) => self.scan(),
            Scan::Pending => {}
            Scan::Ready => review.ignored.toggle(index),
        }
    }
}

impl SheprdWindow {
    pub(crate) fn teleport_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.stop_propagation();
        window.prevent_default();
        let Some(teleport) = &mut self.teleport else {
            self.dismiss_menu(window, cx);
            return;
        };
        let key = event.keystroke.key.as_str();
        match key {
            "escape" => self.dismiss_menu(window, cx),
            "backspace" if !event.is_held && event.keystroke.modifiers == Modifiers::default() => {
                teleport.choose_again();
                window.focus(&self.menu.focus, cx);
                cx.notify();
            }
            "up" | "down" => {
                window.focus(&self.menu.focus, cx);
                teleport.navigate(key == "up");
                cx.notify();
            }
            "space" if !event.is_held && event.keystroke.modifiers == Modifiers::default() => {
                teleport.activate_file();
                cx.notify();
            }
            "enter" if !teleport.needs_focus() => self.submit_teleport(window, cx),
            _ => {}
        }
    }
}
