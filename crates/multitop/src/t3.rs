//! T3 Code threads: the name of the thread a process group belongs to, and a
//! link that opens it.
//!
//! Each monitored host can supply a catalog from its own T3 Code state.
//! The agent reports thread IDs and checkout paths (`proc_tag`). A catalog
//! supplies their titles and the environment ID used to open their links.
//! Hosts without a readable catalog need no T3 configuration.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use crate::config::Server;
use multitop_agent::proc_tag::{GroupKind, ProcGroup};
use tokio::process::Command;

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

/// Whether any monitored host has a readable catalog.
static WANTED: AtomicBool = AtomicBool::new(false);

#[must_use]
pub fn wanted() -> bool {
    WANTED.load(Ordering::Relaxed)
}

pub(crate) fn set_wanted(wanted: bool) {
    WANTED.store(wanted, Ordering::Relaxed);
}

/// What a process group is called, and the link that opens it, if it is a
/// thread a monitored environment knows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Named {
    pub title: String,
    pub link: Option<String>,
    /// Groups with the same identity are one row: a thread's sub-agents, and
    /// its untagged processes found by their checkout, all roll up to it.
    pub identity: String,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Catalogs(BTreeMap<String, Arc<Catalog>>);

impl Catalogs {
    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(crate) fn update(catalogs: &mut Arc<Self>, panel: &str, catalog: Option<Catalog>) -> bool {
        if catalogs.0.get(panel).map(Arc::as_ref) == catalog.as_ref() {
            return false;
        }
        let active = &mut Arc::make_mut(catalogs).0;
        if let Some(catalog) = catalog {
            active.insert(panel.to_owned(), Arc::new(catalog));
        } else {
            active.remove(panel);
        }
        true
    }

    pub(crate) fn retain(catalogs: &mut Arc<Self>, keep: impl Fn(&str) -> bool) {
        if catalogs.0.keys().any(|key| !keep(key)) {
            Arc::make_mut(catalogs).0.retain(|key, _| keep(key));
        }
    }

    fn resolve(&self, panel: &str, kind: GroupKind, key: &str) -> Option<Thread<'_>> {
        let key = match kind {
            GroupKind::Thread => key,
            GroupKind::Dir => key.trim_end_matches('/'),
        };
        if let Some((host, catalog)) = self.0.get_key_value(panel) {
            let exact = match kind {
                GroupKind::Thread => catalog.roots.get(key),
                GroupKind::Dir => catalog.worktrees.get(key),
            };
            if let Some(root) = exact {
                return Some(Thread {
                    host,
                    catalog,
                    root,
                });
            }
        }

        // A tagged process can run away from its thread's server. For paths,
        // only the worktree's generated name can identify a copy on another
        // machine: ordinary absolute paths can be identical on unrelated hosts.
        let mut found: Option<Thread<'_>> = None;
        for (host, catalog) in &self.0 {
            let root = match kind {
                GroupKind::Thread => catalog.roots.get(key),
                GroupKind::Dir => {
                    let mut matches = catalog
                        .worktrees
                        .iter()
                        .filter_map(|(path, root)| synced_worktree(key, path).then_some(root));
                    let Some(root) = matches.next() else { continue };
                    if matches.any(|other| other != root) {
                        return None;
                    }
                    Some(root)
                }
            };
            let Some(root) = root else { continue };
            let thread = Thread {
                host,
                catalog,
                root,
            };
            if found.is_some_and(|other| !thread.same_as(other)) {
                return None;
            }
            found = Some(thread);
        }
        found
    }

    pub(crate) fn name(&self, panel: &str, group: &ProcGroup) -> Named {
        self.resolve(panel, group.kind, &group.key).map_or_else(
            || match group.kind {
                GroupKind::Thread => Named {
                    title: short(&group.key),
                    link: None,
                    identity: format!("thread:{}", percent_encode(&group.key)),
                },
                GroupKind::Dir => {
                    let dir = group.key.trim_end_matches('/');
                    Named {
                        title: base_name(dir).to_string(),
                        link: None,
                        identity: format!("dir:{dir}"),
                    }
                }
            },
            Thread::named,
        )
    }

    // Expand the observed sources to include groups below the wire limit.
    // Paths belong to the process host, even when the thread lives elsewhere.
    pub(crate) fn include_group_sources(
        &self,
        panel: &str,
        identity: &str,
        groups: &mut multitop_agent::proc_terminate::Groups,
    ) {
        let Some(thread) = groups.iter().find_map(|(kind, key)| {
            let thread = self.resolve(panel, GroupKind::try_from(*kind).ok()?, key)?;
            (thread.identity() == identity).then_some(thread)
        }) else {
            return;
        };
        groups.extend(
            thread
                .catalog
                .roots
                .iter()
                .filter(|(id, root)| {
                    *root == thread.root
                        && self
                            .resolve(panel, GroupKind::Thread, id)
                            .is_some_and(|owner| thread.same_as(owner))
                })
                .map(|(id, _)| (GroupKind::Thread as u8, id.clone())),
        );
        if thread.host == panel {
            groups.extend(
                thread
                    .catalog
                    .worktrees
                    .iter()
                    .filter(|(_, root)| *root == thread.root)
                    .map(|(dir, _)| (GroupKind::Dir as u8, dir.clone())),
            );
        }
        groups.sort_unstable();
        groups.dedup();
    }
}

#[derive(Clone, Copy)]
struct Thread<'a> {
    host: &'a str,
    catalog: &'a Catalog,
    root: &'a str,
}

impl Thread<'_> {
    fn same_as(self, other: Self) -> bool {
        self.root == other.root
            && self.catalog.environment == other.catalog.environment
            && (!self.catalog.environment.is_empty() || self.host == other.host)
    }

    fn identity(self) -> String {
        let scope = if self.catalog.environment.is_empty() {
            format!("host:{}", percent_encode(self.host))
        } else {
            percent_encode(&self.catalog.environment)
        };
        format!("thread:{scope}/{}", percent_encode(self.root))
    }

    fn named(self) -> Named {
        let title = self
            .catalog
            .titles
            .get(self.root)
            .filter(|title| !title.trim().is_empty())
            .map_or_else(|| short(self.root), |title| title.trim().to_string());
        let link = (!self.catalog.environment.is_empty()).then(|| {
            format!(
                "t3code://threads/{}/{}",
                percent_encode(&self.catalog.environment),
                percent_encode(self.root)
            )
        });
        Named {
            title,
            link,
            identity: self.identity(),
        }
    }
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
}

fn synced_worktree(dir: &str, path: &str) -> bool {
    let name = base_name(dir);
    let worktree = base_name(path);
    worktree.rsplit_once('-').is_some_and(|(short, suffix)| {
        (name == short || name == worktree)
            && suffix.len() == WORKTREE_SUFFIX_HEX
            && suffix.bytes().all(|b| b.is_ascii_hexdigit())
    })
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
const ENVIRONMENT_ID: &str = "environment-id";

/// Read the catalog from the T3 Code state under `dir`. `None` for anything
/// short of a readable thread list.
async fn read(dir: &Path) -> Option<Catalog> {
    let environment = std::fs::read_to_string(dir.join(ENVIRONMENT_ID)).unwrap_or_default();
    let mut query = Command::new("sqlite3");
    query
        .args([
            "-readonly",
            "-init",
            "/dev/null",
            "-separator",
            &FIELD.to_string(),
        ])
        .arg(dir.join(DATABASE))
        .arg(QUERY);
    Some(Catalog::parse(&environment, &query_output(query).await?))
}

async fn query_output(mut query: Command) -> Option<String> {
    query
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let output = tokio::time::timeout(QUERY_TIMEOUT, query.output())
        .await
        .ok()?
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Read just the catalog rows and environment ID over the existing SSH transport.
async fn read_remote(mut command: Command) -> Option<Catalog> {
    use crate::ssh::sh_quote;

    const HEADER: &str = "t3-environment:";
    let script = format!(
        "dir=\"${{T3CODE_HOME:-$HOME/.t3}}/userdata\"\n\
         [ -f \"$dir/{DATABASE}\" ] || exit 1\n\
         printf '%s%s\\n' '{HEADER}' \"$(cat \"$dir/{ENVIRONMENT_ID}\" 2>/dev/null)\"\n\
         exec sqlite3 -readonly -init /dev/null -separator {} \"$dir/{DATABASE}\" {}",
        sh_quote(&FIELD.to_string()),
        sh_quote(QUERY),
    );
    command.arg(format!("sh -c {}", sh_quote(&script)));
    let output = query_output(command).await?;
    let (header, rows) = output.split_once('\n')?;
    Some(Catalog::parse(header.strip_prefix(HEADER)?, rows))
}

pub(crate) async fn load(server: &Server) -> Option<Catalog> {
    if crate::ssh::is_local(server) {
        let env = |name| std::env::var_os(name).map(PathBuf::from);
        read(&state_dir(env("T3CODE_HOME"), env("HOME"))?).await
    } else {
        read_remote(crate::ssh::ssh_command(server)).await
    }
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
