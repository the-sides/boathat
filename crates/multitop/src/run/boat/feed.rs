//! Background reads for fleet inventory, usage, and T3 thread catalogs.

use std::path::PathBuf;

use crate::app::App;
use crate::boat::{Sandbox, Usage, USAGE_INTERVAL};
use crate::boat_fleet::panel_key;
use crate::config::Server;
use crate::t3::{self, Catalogs};
use tokio::sync::{mpsc, watch};
use tokio::task::{JoinHandle, JoinSet};

use super::{high_score::HighScore, reconcile};

const USAGE_CONCURRENCY: usize = 4;
const THREAD_CONCURRENCY: usize = 4;

pub(in crate::run) enum Update {
    Inventory(Result<Vec<Sandbox>, String>),
    Usage(String, Option<Usage>),
    Threads(String, Option<t3::Catalog>),
}

pub(in crate::run) struct Feed {
    rx: mpsc::Receiver<Update>,
    high_score: HighScore,
    usage_targets: watch::Sender<Vec<String>>,
    thread_targets: watch::Sender<Vec<Server>>,
    task: JoinHandle<()>,
}

impl Feed {
    pub fn start(app: &App, high_score_path: PathBuf) -> Self {
        let (tx, rx) = mpsc::channel(1);
        let (usage_targets, targets) = watch::channel(Vec::new());
        let (thread_targets, servers) = watch::channel(thread_servers(app));
        t3::set_wanted(false);
        let task = tokio::spawn(async move {
            tokio::join!(
                poll_inventory(&tx),
                poll_usage(&tx, targets),
                poll_threads(&tx, servers)
            );
        });
        Self {
            rx,
            high_score: HighScore::new(high_score_path),
            usage_targets,
            thread_targets,
            task,
        }
    }

    pub fn apply(&mut self, app: &mut App, update: Update) -> bool {
        match update {
            Update::Inventory(inventory) => {
                if let (Ok(boats), Some(state)) = (&inventory, &mut app.boat) {
                    match self.high_score.observe(boats) {
                        Ok(Some(score)) => state.new_high_score = Some(score),
                        Ok(None) => {}
                        Err(error) => {
                            crate::diag::report(&format!("Cannot save Boat high score: {error}"));
                        }
                    }
                }
                reconcile(app, inventory);
                self.sync_usage_targets(app);
                self.sync_thread_targets(app);
                true
            }
            Update::Usage(id, usage) => apply_usage(app, id, usage),
            Update::Threads(panel, catalog) => {
                let changed = self
                    .thread_targets
                    .borrow()
                    .iter()
                    .any(|server| panel_key(server) == panel)
                    && apply_threads(app, &panel, catalog);
                if changed {
                    t3::set_wanted(
                        app.boat
                            .as_ref()
                            .is_some_and(|state| !state.threads.is_empty()),
                    );
                }
                changed
            }
        }
    }

    pub fn sync_usage_targets(&self, app: &App) {
        let targets = app
            .boat
            .as_ref()
            .filter(|state| state.list_open && state.discovery_notice.is_none())
            .map_or_else(Vec::new, |state| {
                state
                    .inventory
                    .iter()
                    .filter(|boat| boat.is_running())
                    .map(|boat| boat.id.clone())
                    .collect()
            });
        self.usage_targets.send_if_modified(|previous| {
            if *previous == targets {
                return false;
            }
            *previous = targets;
            true
        });
    }

    fn sync_thread_targets(&self, app: &mut App) {
        let servers = thread_servers(app);
        if let Some(state) = &mut app.boat {
            Catalogs::retain(&mut state.threads, |key| {
                servers.iter().any(|server| panel_key(server) == key)
            });
            t3::set_wanted(!state.threads.is_empty());
        }
        self.thread_targets.send_if_modified(|previous| {
            if *previous == servers {
                return false;
            }
            *previous = servers;
            true
        });
    }
}

async fn poll_inventory(tx: &mpsc::Sender<Update>) {
    loop {
        let result = crate::boat::discover().await;
        if tx.send(Update::Inventory(result)).await.is_err() {
            return;
        }
        tokio::time::sleep(crate::boat::POLL_INTERVAL).await;
    }
}

fn thread_servers(app: &App) -> Vec<Server> {
    app.panels
        .iter()
        .filter(|panel| !crate::boat::offline(&panel.server.host))
        .map(|panel| panel.server.clone())
        .collect()
}

async fn poll_threads(tx: &mpsc::Sender<Update>, mut targets: watch::Receiver<Vec<Server>>) {
    loop {
        let servers = targets.borrow_and_update().clone();
        tokio::select! {
            () = thread_round(tx, &servers) => {}
            changed = targets.changed() => {
                if changed.is_err() {
                    return;
                }
            }
        }
    }
}

async fn thread_round(tx: &mpsc::Sender<Update>, servers: &[Server]) {
    let mut pending = JoinSet::new();
    for batch in servers.chunks(THREAD_CONCURRENCY) {
        for server in batch {
            let server = server.clone();
            pending.spawn(async move {
                let catalog = t3::load(&server).await;
                Update::Threads(panel_key(&server).into_owned(), catalog)
            });
        }
        while let Some(result) = pending.join_next().await {
            let Ok(update) = result else { continue };
            if tx.send(update).await.is_err() {
                return;
            }
        }
    }
    tokio::time::sleep(t3::REFRESH).await;
}

pub(super) fn apply_threads(app: &mut App, panel: &str, catalog: Option<t3::Catalog>) -> bool {
    let Some(state) = &mut app.boat else {
        return false;
    };
    Catalogs::update(&mut state.threads, panel, catalog)
}

async fn poll_usage(tx: &mpsc::Sender<Update>, mut targets: watch::Receiver<Vec<String>>) {
    loop {
        let ids = targets.borrow_and_update().clone();
        tokio::select! {
            () = usage_round(tx, &ids), if !ids.is_empty() => {}
            changed = targets.changed() => {
                if changed.is_err() {
                    return;
                }
            }
        }
    }
}

async fn usage_round(tx: &mpsc::Sender<Update>, ids: &[String]) {
    let mut pending = JoinSet::new();
    for group in ids.chunks(USAGE_CONCURRENCY) {
        for id in group.iter().cloned() {
            pending.spawn(async move {
                let usage = crate::boat::usage(&id).await;
                Update::Usage(id, usage)
            });
        }
        while let Some(result) = pending.join_next().await {
            let Ok(update) = result else { continue };
            if tx.send(update).await.is_err() {
                return;
            }
        }
    }
    tokio::time::sleep(USAGE_INTERVAL).await;
}

impl Drop for Feed {
    fn drop(&mut self) {
        self.task.abort();
        t3::set_wanted(false);
    }
}

pub(in crate::run) async fn next(feed: &mut Option<Feed>) -> Update {
    match feed {
        Some(feed) => match feed.rx.recv().await {
            Some(update) => update,
            None => std::future::pending().await,
        },
        None => std::future::pending().await,
    }
}

fn apply_usage(app: &mut App, id: String, usage: Option<Usage>) -> bool {
    let Some(state) = &mut app.boat else {
        return false;
    };
    if state.discovery_notice.is_some()
        || !state
            .inventory
            .iter()
            .any(|boat| boat.id == id && boat.is_running())
    {
        return false;
    }
    if let Some(usage) = usage {
        state.usage.insert(id, usage);
    } else {
        state.usage.remove(&id);
    }
    state.list_open
}
