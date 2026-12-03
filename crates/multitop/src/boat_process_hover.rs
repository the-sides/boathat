//! Keep the hovered Stats process table steady while live metrics keep coming in.

use std::sync::Arc;
use std::time::Duration;

use multitop_agent::{proc::Proc, proc_tag::ProcGroups, render::Snapshot};
use ratatui::layout::{Position, Rect};
use tokio::time::Instant;

use crate::t3::Catalog;

const REFRESH: Duration = Duration::from_secs(6);

#[derive(Default)]
pub struct ProcessHover {
    pub pointer: Option<Position>,
    drawn: bool,
    held: Option<Held>,
}

struct Held {
    panel: String,
    refresh_at: Instant,
    procs: Vec<Proc>,
    groups: ProcGroups,
    catalog: Option<Arc<Catalog>>,
    cores: usize,
}

pub struct ProcessRows<'a> {
    pub procs: &'a [Proc],
    pub groups: &'a ProcGroups,
    pub catalog: Option<&'a Catalog>,
    pub cores: usize,
}

impl ProcessHover {
    pub const fn begin_frame(&mut self) {
        self.drawn = false;
    }

    pub fn finish_frame(&mut self) {
        if !self.drawn {
            self.held = None;
        }
    }

    pub fn refresh_at(&self) -> Option<Instant> {
        self.held.as_ref().map(|held| held.refresh_at)
    }

    /// `None` means this table should display the newest sample on every frame.
    pub fn rows<'a>(
        &'a mut self,
        area: Rect,
        panel: &str,
        snap: &Snapshot,
        catalog: Option<&Arc<Catalog>>,
    ) -> Option<ProcessRows<'a>> {
        if !self.pointer.is_some_and(|point| area.contains(point)) {
            return None;
        }
        self.drawn = true;
        let now = Instant::now();
        if self
            .held
            .as_ref()
            .is_none_or(|held| held.panel != panel || now >= held.refresh_at)
        {
            self.held = Some(Held {
                panel: panel.to_owned(),
                refresh_at: now + REFRESH,
                procs: snap.procs.clone(),
                groups: snap.groups.clone(),
                catalog: catalog.cloned(),
                cores: snap.cores.len(),
            });
        }
        self.held.as_ref().map(|held| ProcessRows {
            procs: &held.procs,
            groups: &held.groups,
            catalog: held.catalog.as_deref(),
            cores: held.cores,
        })
    }
}
