//! T3 Code threads: the name of the thread a process group belongs to, and a
//! link that opens it.
//!
//! OPTIONAL, AND SILENT WHEN ABSENT. Not everyone who runs this dashboard
//! runs T3 Code. With no T3 Code state on this machine -- or no `sqlite3` to
//! read it with, or a database this cannot make sense of -- there is no
//! catalog, the agents are never asked to group processes, and the process
//! table is the plain one it always was. Nothing here reports an error,
//! because none of it is one.
//!
//! The agent says which thread id (or which checkout) a group of processes
//! belongs to (`multitop_agent::proc_tag`). T3 Code keeps its threads in a
//! SQLite file, read here with the system's `sqlite3`, read-only, so this
//! crate takes on no database dependency for an optional feature.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use multitop_agent::proc_tag::{GroupKind, ProcGroup};

/// How often the thread list is read again: titles change and threads start.
pub const REFRESH: Duration = Duration::from_secs(20);
const QUERY_TIMEOUT: Duration = Duration::from_secs(5);
/// Between the columns of a row `sqlite3` prints: no title contains it.
const FIELD: char = '\u{1f}';
/// Hex digits T3 Code appends to a worktree's directory name.
const WORKTREE_SUFFIX_HEX: usize = 16;
/// Characters of a thread id shown when its title is not known.
const SHORT_ID: usize = 8;

/// One row per live thread: its id, the thread it descends from, its
/// worktree, and its title on one line. Oldest first, so the thread touched
/// most recently is the one a shared worktree resolves to.
const QUERY: &str = "select thread_id, \
    coalesce(json_extract(payload_json, '$.lineage.rootThreadId'), thread_id), \
    coalesce(json_extract(payload_json, '$.worktreePath'), ''), \
    replace(replace(replace(title, char(31), ' '), char(10), ' '), char(13), ' ') \
    from orchestration_v2_projection_threads \
    where deleted_at is null and json_valid(payload_json) \
    order by updated_at";

/// Whether the agents should be asked to group processes: set once a catalog
/// has been read, and never on a machine without T3 Code.
static WANTED: AtomicBool = AtomicBool::new(false);

#[must_use]
pub fn wanted() -> bool {
    WANTED.load(Ordering::Relaxed)
}

/// What a process group is called, and the link that opens it, if it is a
/// thread this machine's T3 Code knows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Named {
    pub title: String,
    pub link: Option<String>,
    /// Groups with the same identity are one row: a thread's sub-agents, and
    /// its untagged processes found by their checkout, all roll up to it.
    pub identity: String,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Catalog {
    environment: String,
    /// Thread id -> the id of the thread it descends from.
    roots: HashMap<String, String>,
    titles: HashMap<String, String>,
    /// Worktree path -> the root thread working in it.
    worktrees: HashMap<String, String>,
}

impl Catalog {
    /// Build from `sqlite3`'s rows. A row that is not four fields is skipped.
    #[must_use]
    pub fn parse(environment: &str, rows: &str) -> Self {
        let mut catalog = Self {
            environment: environment.trim().to_string(),
            ..Self::default()
        };
        for row in rows.lines() {
            let mut fields = row.split(FIELD);
            let (Some(id), Some(root), Some(worktree), Some(title), None) = (
                fields.next(),
                fields.next(),
                fields.next(),
                fields.next(),
                fields.next(),
            ) else {
                continue;
            };
            if id.is_empty() || root.is_empty() {
                continue;
            }
            catalog.roots.insert(id.to_string(), root.to_string());
            catalog.titles.insert(id.to_string(), title.to_string());
            let worktree = worktree.trim_end_matches('/');
            if !worktree.is_empty() {
                catalog
                    .worktrees
                    .insert(worktree.to_string(), root.to_string());
            }
        }
        catalog
    }

    fn thread(&self, root: &str) -> Named {
        let title = self
            .titles
            .get(root)
            .filter(|title| !title.trim().is_empty())
            .map_or_else(|| short(root), |title| title.trim().to_string());
        let link = (!self.environment.is_empty()).then(|| {
            format!(
                "t3code://threads/{}/{}",
                percent_encode(&self.environment),
                percent_encode(root)
            )
        });
        Named {
            title,
            link,
            identity: format!("thread:{root}"),
        }
    }

    /// The thread working in the checkout at `dir`: the one whose worktree it
    /// is, or -- for a copy of a worktree synced to another machine under its
    /// short name -- the one whose worktree is that name plus T3 Code's
    /// suffix.
    fn worktree_thread(&self, dir: &str) -> Option<&str> {
        if let Some(root) = self.worktrees.get(dir) {
            return Some(root);
        }
        let name = base_name(dir);
        self.worktrees.iter().find_map(|(path, root)| {
            let suffix = base_name(path).strip_prefix(name)?.strip_prefix('-')?;
            (suffix.len() == WORKTREE_SUFFIX_HEX && suffix.bytes().all(|b| b.is_ascii_hexdigit()))
                .then_some(root.as_str())
        })
    }

    /// What to call `group`. A thread this catalog does not hold keeps a
    /// short form of its id and no link; a checkout no thread works in is
    /// called by its directory.
    #[must_use]
    pub fn name(&self, group: &ProcGroup) -> Named {
        let dir = group.key.trim_end_matches('/');
        match group.kind {
            GroupKind::Thread => self.roots.get(&group.key).map_or_else(
                || Named {
                    title: short(&group.key),
                    link: None,
                    identity: format!("thread:{}", group.key),
                },
                |root| self.thread(root),
            ),
            GroupKind::Dir => self.worktree_thread(dir).map_or_else(
                || Named {
                    title: base_name(dir).to_string(),
                    link: None,
                    identity: format!("dir:{dir}"),
                },
                |root| self.thread(root),
            ),
        }
    }

    // Some sub-agents may rank below the wire limit for groups. Their exact
    // thread IDs and checkout paths can still be matched by the host.
    pub(crate) fn include_group_sources(
        &self,
        identity: &str,
        groups: &mut multitop_agent::proc_terminate::Groups,
    ) {
        let Some(root) = identity.strip_prefix("thread:") else {
            return;
        };
        groups.push((GroupKind::Thread as u8, root.to_owned()));
        groups.extend(
            self.roots
                .iter()
                .filter(|(_, id)| *id == root)
                .map(|(id, _)| (GroupKind::Thread as u8, id.clone())),
        );
        groups.extend(
            self.worktrees
                .iter()
                .filter(|(_, id)| *id == root)
                .map(|(dir, _)| (GroupKind::Dir as u8, dir.clone())),
        );
        groups.sort_unstable();
        groups.dedup();
    }
}

fn base_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn short(id: &str) -> String {
    let head: String = id.chars().take(SHORT_ID).collect();
    format!("T3 thread {head}")
}

/// Everything but the unreserved characters, as `%XX`: a thread id may hold
/// `:` and `%`, and it is one segment of the link's path.
fn percent_encode(s: &str) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(b));
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

/// T3 Code's state directory, when this machine has one: under `t3_home`
/// (`T3CODE_HOME`) if that is set, else under `home`'s `.t3`.
fn state_dir(t3_home: Option<PathBuf>, home: Option<PathBuf>) -> Option<PathBuf> {
    let root = t3_home
        .filter(|dir| !dir.as_os_str().is_empty())
        .or_else(|| Some(home?.join(".t3")))?;
    let dir = root.join("userdata");
    dir.join(DATABASE).is_file().then_some(dir)
}

const DATABASE: &str = "statev2.sqlite";

/// Read the catalog from the T3 Code state under `dir`. `None` for anything
/// short of a readable thread list.
async fn read(dir: &Path) -> Option<Catalog> {
    let environment = std::fs::read_to_string(dir.join("environment-id")).unwrap_or_default();
    let mut query = tokio::process::Command::new("sqlite3");
    query
        .arg("-readonly")
        .args(["-separator", &FIELD.to_string()])
        .arg(dir.join(DATABASE))
        .arg(QUERY)
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true);
    let output = tokio::time::timeout(QUERY_TIMEOUT, query.output())
        .await
        .ok()?
        .ok()?;
    if !output.status.success() {
        return None;
    }
    Some(Catalog::parse(
        &environment,
        &String::from_utf8_lossy(&output.stdout),
    ))
}

/// The current catalog, or `None` on a machine with no T3 Code to read.
/// Reading one is what turns process grouping on.
pub async fn load() -> Option<Catalog> {
    let env = |name| std::env::var_os(name).map(PathBuf::from);
    let catalog = read(&state_dir(env("T3CODE_HOME"), env("HOME"))?).await?;
    WANTED.store(true, Ordering::Relaxed);
    Some(catalog)
}

/// Hand `link` to the system to open, which brings T3 Code to that thread.
/// Fire and forget: a machine with nothing registered for the link does
/// nothing, quietly.
pub fn open(link: &str) {
    let opener = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let spawned = std::process::Command::new(opener)
        .arg(link)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
    if let Ok(mut child) = spawned {
        // Reaped, not left a zombie for as long as the dashboard runs.
        std::thread::spawn(move || {
            let _ = child.wait();
        });
    }
}

#[cfg(test)]
#[path = "t3_tests.rs"]
mod tests;
