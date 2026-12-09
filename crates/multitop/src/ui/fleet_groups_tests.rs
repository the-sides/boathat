use super::*;
use multitop_agent::proc_tag::{GroupKind, ProcGroup, ProcGroups, NO_GROUP};
use multitop_agent::render::Snapshot;

const HOST: &str = "localhost";
const FIELD: char = '\u{1f}';

fn proc(pid: u32, cpu: f64, mem: u64) -> Proc {
    Proc {
        pid,
        name: "p".into(),
        cpu,
        mem,
    }
}

fn group(kind: GroupKind, key: &str, cpu: f64, mem: u64, procs: u32) -> ProcGroup {
    ProcGroup {
        kind,
        key: key.into(),
        cpu,
        mem,
        procs,
    }
}

fn catalog() -> std::sync::Arc<Catalogs> {
    let row =
        |id: &str, root: &str, title: &str| format!("{id}{FIELD}{root}{FIELD}{FIELD}{title}\n");
    let catalog = crate::t3::Catalog::parse(
        "env",
        &[
            row("busy", "busy", "Busy thread"),
            row("busy-sub", "busy", "Its sub-agent"),
            row("idle", "idle", "Idle thread"),
        ]
        .concat(),
    );
    let mut catalogs = std::sync::Arc::default();
    Catalogs::update(&mut catalogs, HOST, Some(catalog));
    catalogs
}

/// The table as text, with every group expanded: `Title cpu mem xN` for a
/// group, `pid` for a process, with a member indented.
fn shape(snap: &Snapshot, catalog: Option<&Catalogs>) -> Vec<String> {
    shape_with(snap, catalog, |_| true)
}

fn shape_with(
    snap: &Snapshot,
    catalog: Option<&Catalogs>,
    expanded: impl Fn(&str) -> bool,
) -> Vec<String> {
    let empty = Catalogs::default();
    entries(
        &snap.procs,
        &snap.groups,
        catalog.unwrap_or(&empty),
        HOST,
        expanded,
    )
    .iter()
    .map(|entry| match entry {
        Entry::Group {
            named,
            cpu,
            mem,
            procs,
            ..
        } => format!("{} {cpu} {mem} x{procs}", named.title),
        Entry::Proc { proc, member } => {
            format!("{}{}", if *member { "  " } else { "" }, proc.pid)
        }
    })
    .collect()
}

fn snapshot() -> Snapshot {
    Snapshot {
        procs: vec![
            proc(1, 90.0, 10),
            proc(2, 70.0, 500),
            proc(3, 40.0, 20),
            proc(4, 5.0, 30),
            proc(5, 1.0, 40),
        ],
        groups: ProcGroups {
            list: vec![
                group(GroupKind::Thread, "busy", 100.0, 100, 4),
                group(GroupKind::Thread, "busy-sub", 40.0, 20, 1),
                group(GroupKind::Thread, "idle", 5.0, 30, 1),
                group(GroupKind::Dir, "/repos/app", 1.0, 40, 1),
            ],
            // pid 2 belongs to nothing; pid 3 to the busy thread's sub-agent.
            rows: vec![0, NO_GROUP, 1, 2, 3],
        },
        ..Snapshot::default()
    }
}

#[test]
fn without_t3_code_the_table_is_the_flat_one_it_always_was() {
    let flat = ["1", "2", "3", "4", "5"];
    // No catalog: this machine has no T3 Code, whatever the agent sent.
    assert_eq!(shape(&snapshot(), None), flat);
    // A catalog but no groups: an agent that was not asked, or is too old.
    let mut ungrouped = snapshot();
    ungrouped.groups = ProcGroups::default();
    assert_eq!(shape(&ungrouped, Some(&catalog())), flat);
}

#[test]
fn each_thread_heads_its_processes_with_its_totals() {
    assert_eq!(
        shape(&snapshot(), Some(&catalog())),
        [
            // The thread and its sub-agent are one row: 100 + 40.
            "Busy thread 140 120 x5",
            "  1",
            "  3",
            // An ungrouped process sits among the groups by its own CPU.
            "2",
            "Idle thread 5 30 x1",
            "  4",
            // A checkout no thread works in, by its directory.
            "app 1 40 x1",
            "  5",
        ]
    );
}

#[test]
fn a_table_sorted_by_memory_orders_its_groups_by_memory() {
    let mut snap = snapshot();
    snap.procs = vec![
        proc(2, 70.0, 500),
        proc(5, 1.0, 40),
        proc(4, 5.0, 30),
        proc(3, 40.0, 20),
        proc(1, 90.0, 10),
    ];
    snap.groups.rows = vec![NO_GROUP, 3, 2, 1, 0];
    assert_eq!(
        shape(&snap, Some(&catalog())),
        [
            "2",
            "Busy thread 140 120 x5",
            "  3",
            "  1",
            "app 1 40 x1",
            "  5",
            "Idle thread 5 30 x1",
            "  4",
        ]
    );
}

#[test]
fn a_group_is_one_row_until_its_processes_are_asked_for() {
    let (snap, catalog) = (snapshot(), catalog());
    // Nothing expanded: every group is its totals, and only the ungrouped
    // process is a process row.
    assert_eq!(
        shape_with(&snap, Some(&catalog), |_| false),
        [
            "Busy thread 140 120 x5",
            "2",
            "Idle thread 5 30 x1",
            "app 1 40 x1",
        ]
    );
    // One expanded, by the identity its sub-agent shares with it.
    let shown = shape_with(&snap, Some(&catalog), |group| group == "thread:env/busy");
    assert_eq!(
        shown,
        [
            "Busy thread 140 120 x5",
            "  1",
            "  3",
            "2",
            "Idle thread 5 30 x1",
            "app 1 40 x1",
        ]
    );
    let flags: Vec<bool> = entries(&snap.procs, &snap.groups, &catalog, HOST, |group| {
        group == "dir:/repos/app"
    })
    .iter()
    .filter_map(|entry| match entry {
        Entry::Group { expanded, .. } => Some(*expanded),
        Entry::Proc { .. } => None,
    })
    .collect();
    assert_eq!(flags, [false, false, true]);
}
