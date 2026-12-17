//! Fleet panels can scroll the process table and full Fastfetch output.

use super::App;
use crate::panel::{Mode, Panel};

impl App {
    fn scrollable_panel(&mut self, index: usize) -> Option<(&mut Panel, bool)> {
        let panel = self.panels.get_mut(index)?;
        let scroll_from_top = self.boat.is_some() && !panel.showing_fastfetch();
        let processes = matches!(&panel.last_monitor,
            Some(multitop_agent::proto::Payload::Monitor(snap)) if !snap.procs.is_empty());
        if scroll_from_top && (panel.mode != Mode::Monitor || !processes) {
            panel.scroll_offset = 0;
            return None;
        }
        Some((panel, scroll_from_top))
    }

    pub fn scroll_up(&mut self, delta: usize) {
        self.scroll_panel_up(self.selected_panel, delta);
    }

    pub fn scroll_down(&mut self, delta: usize) {
        self.scroll_panel_down(self.selected_panel, delta);
    }

    pub fn scroll_panel_up(&mut self, index: usize, delta: usize) {
        if let Some((panel, from_top)) = self.scrollable_panel(index) {
            panel.scroll_offset = if from_top {
                panel.scroll_offset.saturating_sub(delta)
            } else {
                panel.scroll_offset.saturating_add(delta)
            };
        }
    }

    pub fn scroll_panel_down(&mut self, index: usize, delta: usize) {
        if let Some((panel, from_top)) = self.scrollable_panel(index) {
            panel.scroll_offset = if from_top {
                panel.scroll_offset.saturating_add(delta)
            } else {
                panel.scroll_offset.saturating_sub(delta)
            };
        }
    }

    pub fn scroll_to_top(&mut self) {
        if let Some((panel, from_top)) = self.scrollable_panel(self.selected_panel) {
            panel.scroll_offset = if from_top { 0 } else { Self::SCROLL_TOP };
        }
    }

    pub fn scroll_to_bottom(&mut self) {
        if let Some((panel, from_top)) = self.scrollable_panel(self.selected_panel) {
            panel.scroll_offset = if from_top { Self::SCROLL_TOP } else { 0 };
        }
    }
}
