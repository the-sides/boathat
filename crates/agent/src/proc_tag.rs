//! Which T3 Code thread, or failing that which checkout, each process
//! belongs to, and what every such group is using.
//!
//! OFF until the client asks (`stdin_watch`): a client with no T3 Code never
//! asks, and then none of this runs and a snapshot carries no groups.
//!
//! A thread is named exactly: T3 Code sets `T3CODE_THREAD_ID` on everything a
//! thread starts, and the environment is inherited down the whole tree. macOS
//! will not show the environment of Apple's own binaries (`sh`, `zsh`,
//! `sleep`), so such a process takes its parent's thread. A process init has
//! adopted is no longer the thread's work, whatever its environment says: a
//! daemon one thread happened to start serves them all. A process with no
//! thread -- started over ssh, or by launchd, or adopted -- is grouped by the git
//! checkout its working directory is in, which the client can often match to
//! a thread's worktree. All of it is read once per process and remembered
//! while it lives: an environment never changes after `exec`, and a build's
//! workers do not change directory.
//!
//! Every read here fails to "no group". A process this user may not read,
//! one that exited mid-scan, a directory that is gone: each is simply a
//! process shown ungrouped, as all of them were before this existed.

use std::collections::HashMap;
use std::io::{Read, Write};

use crate::consts::{
    CHECKOUT_WALK_DEPTH, MAX_GROUP_KEYS, MAX_PROC_GROUPS, PROC_CHUNK_BUF, PROC_PATH_BUF,
    PROC_PID_STAT_BUF, THREAD_ENV, THREAD_ID_CAP, THREAD_PARENT_HOPS,
};
use crate::proc::Proc;

/// What a group's key names.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum GroupKind {
    /// A T3 Code thread id, from the process's environment.
    #[default]
    Thread = 0,
    /// The root of the git checkout the process is working in.
    Dir = 1,
}

impl TryFrom<u8> for GroupKind {
    type Error = u8;
    fn try_from(v: u8) -> Result<Self, u8> {
        match v {
            0 => Ok(Self::Thread),
            1 => Ok(Self::Dir),
            other => Err(other),
        }
    }
}

/// One group's totals over EVERY process in it, not only the rows drawn.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProcGroup {
    pub kind: GroupKind,
    pub key: String,
    pub cpu: f64,
    pub mem: u64,
    pub procs: u32,
}

/// A row that belongs to no group the snapshot carries.
pub const NO_GROUP: u8 = u8::MAX;

/// The groups a snapshot carries, busiest first, and which one each row of
/// `Snapshot::procs` belongs to.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProcGroups {
    pub list: Vec<ProcGroup>,
    /// One entry per row of `Snapshot::procs`, in its order: an index into
    /// `list`, or [`NO_GROUP`]. Empty when nothing is grouped.
    pub rows: Vec<u8>,
}

impl ProcGroups {
    pub fn clear(&mut self) {
        self.list.clear();
        self.rows.clear();
    }

    /// The group row `i` of the process table belongs to.
    #[must_use]
    pub fn of_row(&self, i: usize) -> Option<usize> {
        let slot = usize::from(*self.rows.get(i)?);
        (slot < self.list.len()).then_some(slot)
    }
}

/// Finds one variable's value in a NUL-separated environment fed in pieces.
pub struct EnvScan {
    mode: ScanMode,
    value: [u8; THREAD_ID_CAP],
    len: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ScanMode {
    /// This many bytes of `THREAD_ENV=` matched at the start of an entry.
    Name(usize),
    /// Some other entry; wait for its NUL.
    Skip,
    Value,
    Done,
}

impl Default for EnvScan {
    fn default() -> Self {
        Self {
            mode: ScanMode::Name(0),
            value: [0; THREAD_ID_CAP],
            len: 0,
        }
    }
}

impl EnvScan {
    /// Take the next piece. `true` once the value is complete.
    pub fn feed(&mut self, chunk: &[u8]) -> bool {
        let name = THREAD_ENV.as_bytes();
        for &b in chunk {
            self.mode = match self.mode {
                ScanMode::Done => return true,
                ScanMode::Name(n) if n == name.len() && b == b'=' => ScanMode::Value,
                ScanMode::Name(n) if n < name.len() && b == name[n] => ScanMode::Name(n + 1),
                ScanMode::Name(_) | ScanMode::Skip if b == 0 => ScanMode::Name(0),
                ScanMode::Name(_) | ScanMode::Skip => ScanMode::Skip,
                ScanMode::Value if b == 0 => ScanMode::Done,
                // An id is short and plain. Anything else is not one, and the
                // scan carries on to a later entry rather than keep half.
                ScanMode::Value if self.len == THREAD_ID_CAP || !is_id_byte(b) => {
                    self.len = 0;
                    ScanMode::Skip
                }
                ScanMode::Value => {
                    self.value[self.len] = b;
                    self.len += 1;
                    ScanMode::Value
                }
            };
        }
        self.mode == ScanMode::Done
    }

    /// The value, once the input is exhausted. An entry cut off by the end of
    /// the input counts: the last one need not carry its NUL.
    #[must_use]
    pub fn value(&self) -> Option<&str> {
        if !matches!(self.mode, ScanMode::Done | ScanMode::Value) || self.len == 0 {
            return None;
        }
        std::str::from_utf8(&self.value[..self.len]).ok()
    }
}

/// T3 Code's ids are letters, digits and punctuation (`:`, `-`, `%`); none
/// holds a space or a control character.
const fn is_id_byte(b: u8) -> bool {
    b.is_ascii_graphic()
}

/// `/proc/<pid>/<leaf>`, on the stack.
fn proc_path<'a>(pid: u32, leaf: &str, buf: &'a mut [u8; PROC_PATH_BUF]) -> &'a str {
    let mut w = &mut buf[..];
    let _ = write!(w, "/proc/{pid}/{leaf}");
    let n = PROC_PATH_BUF - w.len();
    std::str::from_utf8(&buf[..n]).unwrap_or_default()
}

/// Feed the environment file at `path` (Linux's `/proc/<pid>/environ`) to
/// `scan`. `false` when there is no such file to read.
pub fn scan_environ_file(path: &str, scan: &mut EnvScan) -> bool {
    let Ok(mut file) = std::fs::File::open(path) else {
        return false;
    };
    let mut chunk = [0u8; PROC_CHUNK_BUF];
    while let Ok(n) = file.read(&mut chunk) {
        if n == 0 || scan.feed(&chunk[..n]) {
            break;
        }
    }
    true
}

/// The root of the git checkout `cwd` is inside: the nearest directory, going
/// up, that holds a `.git`. Never `/`, and never `home` itself -- a dotfiles
/// repository there would claim every process on the machine.
#[must_use]
pub fn checkout_root<'a>(cwd: &'a str, home: Option<&str>) -> Option<&'a str> {
    let mut dir = std::path::Path::new(cwd);
    for _ in 0..CHECKOUT_WALK_DEPTH {
        let parent = dir.parent()?;
        let text = dir.to_str()?;
        if home != Some(text) && dir.join(".git").symlink_metadata().is_ok() {
            return Some(text);
        }
        dir = parent;
    }
    None
}

/// A key index that means "no group".
const NO_KEY: u16 = u16::MAX;
/// The process every orphan is handed to: launchd, or init.
const INIT_PID: u32 = 1;

/// What one process was found to be.
#[derive(Clone, Copy)]
struct Tag {
    /// Its group's key index, or [`NO_KEY`].
    key: u16,
    /// It carries a thread's id, or descends from one that does, but init
    /// has adopted it: a daemon the thread left behind, not the thread's work.
    adopted: bool,
}

const UNTAGGED: Tag = Tag {
    key: NO_KEY,
    adopted: false,
};

/// The `ppid` in one `/proc/<pid>/stat` line: the second field after the
/// name, which is parenthesised and may itself hold spaces and parentheses.
#[must_use]
pub fn stat_ppid(stat: &str) -> Option<u32> {
    let after_name = &stat[stat.rfind(')')? + 1..];
    after_name.split_ascii_whitespace().nth(1)?.parse().ok()
}

/// The process that started `pid`: from `/proc` where there is one, else
/// from the kernel the way macOS tells it.
fn parent_pid(pid: u32) -> Option<u32> {
    let mut path = [0u8; PROC_PATH_BUF];
    let mut stat = [0u8; PROC_PID_STAT_BUF];
    let n = crate::proc::read_proc_bytes(proc_path(pid, "stat", &mut path), &mut stat);
    if n == 0 {
        return crate::sys::proc_ppid_macos(pid);
    }
    stat_ppid(std::str::from_utf8(&stat[..n]).ok()?)
}

/// The current agent and its launcher chain, which must survive the action.
pub(crate) fn ancestors(pid: u32) -> Vec<u32> {
    std::iter::successors(Some(pid), |&pid| parent_pid(pid))
        .take(THREAD_PARENT_HOPS)
        .collect()
}

struct Key {
    kind: GroupKind,
    text: String,
    cpu: f64,
    mem: u64,
    procs: u32,
    /// Where this key sits in the snapshot's list this tick, or [`NO_GROUP`].
    slot: u8,
}

/// Remembers each live process's group and totals the groups every tick.
#[derive(Default)]
pub struct Tagger {
    enabled: bool,
    /// pid -> (start time, what it was found to be).
    pids: HashMap<u32, (u64, Tag)>,
    keys: Vec<Key>,
    threads: HashMap<String, u16>,
    dirs: HashMap<String, u16>,
    /// Working directory -> the key of its checkout, or [`NO_KEY`].
    cwds: HashMap<String, u16>,
    order: Vec<u16>,
    home: Option<String>,
    /// macOS's argument block, sized on first use.
    args: Vec<u8>,
}

impl Tagger {
    pub(crate) fn match_group(
        &mut self,
        pid: u32,
        targets: &std::collections::HashSet<(GroupKind, &str)>,
    ) -> bool {
        let tag = self.lookup(pid, THREAD_PARENT_HOPS);
        self.keys
            .get(usize::from(tag.key))
            .is_some_and(|key| targets.contains(&(key.kind, key.text.as_str())))
    }

    #[must_use]
    pub const fn enabled(&self) -> bool {
        self.enabled
    }

    /// Turn grouping on or off. Off forgets everything, so a client that
    /// stops asking leaves nothing behind.
    pub fn set_enabled(&mut self, on: bool) {
        if on == self.enabled {
            return;
        }
        *self = Self::default();
        self.enabled = on;
        self.home = std::env::var("HOME").ok().filter(|h| !h.is_empty());
    }

    /// Start a tick's totals from zero.
    pub fn begin(&mut self) {
        if self.keys.len() > MAX_GROUP_KEYS {
            let home = self.home.take();
            *self = Self {
                enabled: true,
                home,
                ..Self::default()
            };
        }
        for key in &mut self.keys {
            key.cpu = 0.0;
            key.mem = 0;
            key.procs = 0;
            key.slot = NO_GROUP;
        }
    }

    /// Count one scanned process toward its group, if it has one.
    pub fn add(&mut self, pid: u32, starttime: u64, cpu: f64, mem: u64) {
        let tag = match self.pids.get(&pid) {
            Some(&(started, tag)) if started == starttime => tag,
            _ => {
                let tag = self.lookup(pid, THREAD_PARENT_HOPS);
                self.pids.insert(pid, (starttime, tag));
                tag
            }
        };
        if let Some(key) = self.keys.get_mut(usize::from(tag.key)) {
            key.cpu += cpu;
            key.mem = key.mem.saturating_add(mem);
            key.procs = key.procs.saturating_add(1);
        }
    }

    /// Forget every process `alive` does not hold, then rank this tick's
    /// groups: the busiest [`MAX_PROC_GROUPS`], by what the table sorts by.
    pub fn rank(&mut self, alive: &std::collections::HashSet<u32>, sort_by: crate::SortBy) {
        self.pids.retain(|pid, _| alive.contains(pid));
        let keys = &self.keys;
        self.order.clear();
        self.order.extend(
            (0..u16::try_from(keys.len()).unwrap_or(NO_KEY))
                .filter(|&i| keys[usize::from(i)].procs > 0),
        );
        self.order.sort_unstable_by(|&a, &b| {
            let (a, b) = (&keys[usize::from(a)], &keys[usize::from(b)]);
            let by_cpu = b
                .cpu
                .partial_cmp(&a.cpu)
                .unwrap_or(std::cmp::Ordering::Equal);
            let by_mem = b.mem.cmp(&a.mem);
            match sort_by {
                crate::SortBy::Cpu => by_cpu.then(by_mem),
                crate::SortBy::Mem => by_mem.then(by_cpu),
            }
            .then_with(|| a.text.cmp(&b.text))
        });
        self.order.truncate(MAX_PROC_GROUPS);
        for (slot, &i) in self.order.iter().enumerate() {
            self.keys[usize::from(i)].slot = u8::try_from(slot).unwrap_or(NO_GROUP);
        }
    }

    /// This tick's groups, and each of `rows`' group, into `out` -- the
    /// caller's buffer, whose strings are reused rather than rebuilt.
    pub fn fill(&self, rows: &[Proc], out: &mut ProcGroups) {
        if !self.enabled || self.order.is_empty() {
            out.clear();
            return;
        }
        out.list.resize_with(self.order.len(), ProcGroup::default);
        for (group, &i) in out.list.iter_mut().zip(&self.order) {
            let key = &self.keys[usize::from(i)];
            group.kind = key.kind;
            group.key.clear();
            group.key.push_str(&key.text);
            group.cpu = key.cpu;
            group.mem = key.mem;
            group.procs = key.procs;
        }
        out.rows.clear();
        out.rows.extend(rows.iter().map(|row| self.slot(row.pid)));
    }

    /// The process's slot in the ranked group list, or `NO_GROUP`.
    pub(crate) fn slot(&self, pid: u32) -> u8 {
        self.pids
            .get(&pid)
            .and_then(|&(_, tag)| self.keys.get(usize::from(tag.key)))
            .map_or(NO_GROUP, |key| key.slot)
    }

    /// Who started `pid`, and what that parent was found to be, asking at
    /// most `hops` parents up.
    fn parent(&mut self, pid: u32, hops: usize) -> Option<(u32, Tag)> {
        let parent = parent_pid(pid).filter(|_| hops > 0)?;
        if parent == INIT_PID {
            return Some((parent, UNTAGGED));
        }
        let tag = if let Some(&(_, tag)) = self.pids.get(&parent) {
            tag
        } else {
            let tag = self.lookup(parent, hops - 1);
            // Start time zero, which is what the macOS scan gives every
            // process, so the scan finds this entry and keeps it.
            self.pids.insert(parent, (0, tag));
            tag
        };
        Some((parent, tag))
    }

    /// Read which group `pid` belongs to. Everything unreadable is no group.
    fn lookup(&mut self, pid: u32, hops: usize) -> Tag {
        let mut scan = EnvScan::default();
        let mut path = [0u8; PROC_PATH_BUF];
        if !scan_environ_file(proc_path(pid, "environ", &mut path), &mut scan) {
            scan.feed(crate::sys::proc_args_macos(pid, &mut self.args));
        }
        let parent = self.parent(pid, hops);
        // A process that carries a thread's id and has been handed to init
        // outlived whatever the thread ran: it is a daemon now, and so is
        // everything under it. Docker Desktop, started once by some thread,
        // was still charged to that thread two days later (2026-12-02).
        let adopted = match parent {
            Some((INIT_PID, _)) => scan.value().is_some(),
            Some((_, tag)) => tag.adopted,
            None => false,
        };
        if !adopted {
            if let Some(id) = scan.value() {
                let key = intern(&mut self.keys, &mut self.threads, GroupKind::Thread, id);
                return Tag { key, adopted };
            }
            // macOS hides this process's environment: it is its parent's.
            let inherited = parent.map(|(_, tag)| tag.key).filter(|&key| {
                self.keys
                    .get(usize::from(key))
                    .is_some_and(|key| key.kind == GroupKind::Thread)
            });
            if let Some(key) = inherited {
                return Tag { key, adopted };
            }
        }
        let key = self.checkout(pid);
        Tag { key, adopted }
    }

    /// The key of the checkout `pid` is working in, or [`NO_KEY`].
    fn checkout(&mut self, pid: u32) -> u16 {
        let mut path = [0u8; PROC_PATH_BUF];
        let cwd = std::fs::read_link(proc_path(pid, "cwd", &mut path))
            .ok()
            .and_then(|p| p.into_os_string().into_string().ok())
            .or_else(|| crate::sys::proc_cwd_macos(pid));
        let Some(cwd) = cwd else {
            return NO_KEY;
        };
        if let Some(&key) = self.cwds.get(&cwd) {
            return key;
        }
        let key = checkout_root(&cwd, self.home.as_deref()).map_or(NO_KEY, |root| {
            intern(&mut self.keys, &mut self.dirs, GroupKind::Dir, root)
        });
        self.cwds.insert(cwd, key);
        key
    }
}

fn intern(
    keys: &mut Vec<Key>,
    index: &mut HashMap<String, u16>,
    kind: GroupKind,
    text: &str,
) -> u16 {
    if let Some(&key) = index.get(text) {
        return key;
    }
    let Ok(key) = u16::try_from(keys.len()) else {
        return NO_KEY;
    };
    keys.push(Key {
        kind,
        text: text.to_string(),
        cpu: 0.0,
        mem: 0,
        procs: 0,
        slot: NO_GROUP,
    });
    index.insert(text.to_string(), key);
    key
}

#[cfg(test)]
#[path = "proc_tag_tests.rs"]
mod tests;
