//! Process groups, against real processes: a child started the way a T3 Code
//! thread starts one is found under that thread, and one that is not is found
//! under the checkout it works in.

// A test crate, said where clippy reads it (see exec_run_test.rs).
#![cfg(test)]

use multitop_agent::proc::{Proc, ProcSampler};
use multitop_agent::proc_tag::{GroupKind, ProcGroups};
use multitop_agent::SortBy;
use std::io::Write;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const HELPER: &str = "BOATHAT_TAG_TEST_HELPER";

/// Kills the process when the test ends, however it ends.
struct Reaped(u32, Option<Child>);

impl Drop for Reaped {
    fn drop(&mut self) {
        if let Some(child) = &mut self.1 {
            let _ = child.kill();
            let _ = child.wait();
        } else {
            // Already gone is fine: the helper exits when its sleep is killed.
            let _ = Command::new("kill")
                .arg(self.0.to_string())
                .stderr(Stdio::null())
                .status();
        }
    }
}

/// Not a test of its own: the process the thread test starts. It is this
/// test binary, because macOS shows the environment of any program but
/// Apple's own, and holds a `sleep` -- which is one of Apple's -- as a child.
#[test]
fn helper_holds_a_sleeping_child() {
    if std::env::var_os(HELPER).is_none() {
        return;
    }
    let _ = Command::new("sleep").arg("30").status();
}

fn children_of(pid: u32) -> Vec<u32> {
    let out = Command::new("pgrep")
        .args(["-P", &pid.to_string()])
        .output()
        .expect("pgrep runs");
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| l.trim().parse().ok())
        .collect()
}

/// One sample of every process on the machine.
fn sample(grouped: bool, sort: SortBy, budget: usize) -> (Vec<Proc>, ProcGroups) {
    let mut sampler = ProcSampler::new();
    sampler.tags.set_enabled(grouped);
    sampler.prime();
    let mut rows = Vec::new();
    sampler.top_into(1.0, budget, sort, &mut rows);
    let mut groups = ProcGroups::default();
    sampler.tags.fill(&rows, &mut groups);
    (rows, groups)
}

fn group_of(pid: u32, rows: &[Proc], groups: &ProcGroups) -> Option<(GroupKind, String)> {
    let row = rows.iter().position(|p| p.pid == pid)?;
    let group = &groups.list[groups.of_row(row)?];
    Some((group.kind, group.key.clone()))
}

fn start_group(id: &str) -> (Reaped, Reaped) {
    let helper = Command::new(std::env::current_exe().expect("this binary"))
        .args(["--exact", "helper_holds_a_sleeping_child", "--nocapture"])
        .env("T3CODE_THREAD_ID", id)
        .env(HELPER, "1")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("the helper spawns");
    let helper = Reaped(helper.id(), Some(helper));
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut held = Vec::new();
    while held.is_empty() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
        held = children_of(helper.0);
    }
    let sleeper = Reaped(*held.first().expect("the helper started its sleep"), None);
    // Past the sleep's `exec`, so what is read is its own.
    std::thread::sleep(Duration::from_millis(200));
    (helper, sleeper)
}

#[test]
fn a_thread_owns_what_it_started_and_what_that_started() {
    let id = format!("boathat-test:{}", std::process::id());
    let (helper, sleeper) = start_group(&id);
    // A short panel can exhaust the flat table's row budget before it has
    // any members to show. The thread must still be expandable.
    let (rows, groups) = sample(true, SortBy::Cpu, 0);
    let thread = Some((GroupKind::Thread, id.clone()));
    assert_eq!(group_of(helper.0, &rows, &groups), thread);
    assert_eq!(group_of(sleeper.0, &rows, &groups), thread);
    let group = groups
        .list
        .iter()
        .find(|g| g.key == id)
        .expect("the thread is listed");
    assert_eq!(group.procs, 2);
    assert!(group.mem > 0, "the group's memory is its processes'");
    assert_eq!(groups.rows.len(), rows.len(), "one entry per row");
}

#[test]
fn termination_finds_idle_group_members_and_leaves_other_groups_alive() {
    let id = format!("boathat-test:kill:{}", std::process::id());
    let (mut helper, _sleeper) = start_group(&id);
    let (mut other, _other_sleeper) = start_group(&format!("{id}:other"));
    let mut agent = Command::new(env!("CARGO_BIN_EXE_multitop-agent"))
        .arg(multitop_agent::proc_terminate::COMMAND)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let request = serde_json::to_vec(&[(GroupKind::Thread as u8, id)]).unwrap();
    agent.stdin.take().unwrap().write_all(&request).unwrap();
    let out = agent.wait_with_output().unwrap();
    assert!(out.status.success());
    assert_eq!(
        String::from_utf8(out.stdout).unwrap().trim(),
        "Kill group: 2 signalled, 0 exited or changed, 0 failed"
    );
    let status = helper.1.as_mut().unwrap().wait().unwrap();
    assert!(!status.success(), "target exited after receiving SIGKILL");
    assert!(other.1.as_mut().unwrap().try_wait().unwrap().is_none());
}

#[test]
fn a_process_no_thread_started_is_grouped_under_its_checkout() {
    let tmp = tempfile::tempdir().expect("a temp dir");
    let repo = tmp.path().canonicalize().expect("canonical").join("repo");
    let deep = repo.join("apps/web");
    std::fs::create_dir_all(&deep).expect("dirs");
    std::fs::create_dir(repo.join(".git")).expect(".git");
    // Left behind by a shell that exits, so its parent is init: nothing a
    // thread started, even when this test itself runs inside one.
    let out = Command::new("sh")
        .args(["-c", "sleep 30 >/dev/null 2>&1 & echo $!"])
        .env_remove("T3CODE_THREAD_ID")
        .current_dir(&deep)
        .output()
        .expect("sh runs");
    let pid: u32 = String::from_utf8_lossy(&out.stdout)
        .trim()
        .parse()
        .expect("the sleep's pid");
    let sleeper = Reaped(pid, None);
    std::thread::sleep(Duration::from_millis(300));

    let (rows, groups) = sample(true, SortBy::Mem, usize::MAX);
    assert_eq!(
        group_of(sleeper.0, &rows, &groups),
        Some((GroupKind::Dir, repo.to_str().expect("utf-8").to_string()))
    );
}

#[test]
fn nothing_is_grouped_until_it_is_asked_for() {
    let (rows, groups) = sample(false, SortBy::Cpu, usize::MAX);
    multitop_testassert::assert_not_empty!(rows);
    multitop_testassert::assert_empty!(groups.list);
    multitop_testassert::assert_empty!(groups.rows);

    // Asked for and then not: what was learned is forgotten.
    let mut sampler = ProcSampler::new();
    sampler.tags.set_enabled(true);
    sampler.prime();
    let mut rows = Vec::new();
    sampler.top_into(1.0, usize::MAX, SortBy::Mem, &mut rows);
    let mut groups = ProcGroups::default();
    sampler.tags.fill(&rows, &mut groups);
    // This test's own process works in this repository's checkout.
    multitop_testassert::assert_not_empty!(groups.list);
    sampler.tags.set_enabled(false);
    sampler.top_into(1.0, usize::MAX, SortBy::Mem, &mut rows);
    sampler.tags.fill(&rows, &mut groups);
    multitop_testassert::assert_empty!(groups.list);
}

/// Docker Desktop, started once by some thread, was still charged to that
/// thread two days later. A process init has adopted is a daemon, and neither
/// it nor what it runs is the thread's work, whatever their environment says.
/// They fall back to the checkout they work in, which here is this one.
#[cfg(target_os = "macos")]
#[test]
fn a_daemon_a_thread_left_behind_is_not_the_threads_work() {
    let id = format!("boathat-test-orphan:{}", std::process::id());
    let launch =
        "\"$0\" --exact helper_holds_a_sleeping_child --nocapture >/dev/null 2>&1 & echo $!";
    let out = Command::new("sh")
        .args(["-c", launch])
        .arg(std::env::current_exe().expect("this binary"))
        .env("T3CODE_THREAD_ID", &id)
        .env(HELPER, "1")
        .output()
        .expect("sh runs");
    let pid: u32 = String::from_utf8_lossy(&out.stdout)
        .trim()
        .parse()
        .expect("the helper's pid");
    let helper = Reaped(pid, None);
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut held = Vec::new();
    while held.is_empty() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
        held = children_of(helper.0);
    }
    let sleeper = Reaped(*held.first().expect("the helper started its sleep"), None);
    std::thread::sleep(Duration::from_millis(200));

    let (rows, groups) = sample(true, SortBy::Cpu, usize::MAX);
    for pid in [helper.0, sleeper.0] {
        let group = group_of(pid, &rows, &groups).expect("grouped by checkout");
        assert_eq!(group.0, GroupKind::Dir, "pid {pid} is under {group:?}");
    }
    assert!(
        groups.list.iter().all(|g| g.key != id),
        "the thread it once belonged to has no group"
    );
}
