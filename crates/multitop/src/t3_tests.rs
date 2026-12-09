use super::*;

const ENV: &str = "59491c26-3b40-4457-a516-1b7c7826abe0";
const HOST: &str = "localhost";
const REMOTE: &str = "ssh:remote:22";
const WORKTREE: &str = "/Users/u/.t3/worktrees/app/work-e60f1fcb-a2d154cd567a2f3c";

fn row(id: &str, root: &str, worktree: &str, title: &str) -> String {
    format!("{id}{FIELD}{root}{FIELD}{worktree}{FIELD}{title}\n")
}

fn with_catalog(catalog: Catalog) -> Arc<Catalogs> {
    let mut catalogs = Arc::default();
    Catalogs::update(&mut catalogs, HOST, Some(catalog));
    catalogs
}

fn catalog() -> Arc<Catalogs> {
    let rows = [
        row("root-1", "root-1", WORKTREE, "Payroll failure alerts"),
        row("thread:sub%3A1", "root-1", WORKTREE, "Review slice 1"),
        row(
            "mcp:launch:4ca7",
            "mcp:launch:4ca7",
            "",
            "Unify move details",
        ),
        row("untitled", "untitled", "", "  "),
        "not a row\n".to_string(),
        row("", "x", "", "no id"),
    ]
    .concat();
    with_catalog(Catalog::parse(&format!("{ENV}\n"), &rows))
}

fn group(kind: GroupKind, key: &str) -> ProcGroup {
    ProcGroup {
        kind,
        key: key.into(),
        ..ProcGroup::default()
    }
}

#[test]
fn a_thread_is_named_by_its_title_and_linked_by_its_id() {
    let named = catalog().name(HOST, &group(GroupKind::Thread, "mcp:launch:4ca7"));
    assert_eq!(named.title, "Unify move details");
    // The id is one path segment: its colons are escaped.
    assert_eq!(
        named.link.as_deref(),
        Some("t3code://threads/59491c26-3b40-4457-a516-1b7c7826abe0/mcp%3Alaunch%3A4ca7")
    );
}

#[test]
fn a_sub_agent_is_the_thread_it_descends_from() {
    let catalog = catalog();
    let root = catalog.name(HOST, &group(GroupKind::Thread, "root-1"));
    let sub = catalog.name(HOST, &group(GroupKind::Thread, "thread:sub%3A1"));
    assert_eq!(sub, root);
    assert_eq!(root.title, "Payroll failure alerts");
    assert!(root.link.as_deref().is_some_and(|l| l.ends_with("/root-1")));
}

#[test]
fn a_thread_this_machine_does_not_know_has_a_short_name_and_no_link() {
    let catalog = catalog();
    let unknown = catalog.name(HOST, &group(GroupKind::Thread, "0123456789abcdef"));
    assert_eq!(unknown.title, "T3 thread 01234567");
    assert_eq!(unknown.link, None);
    // Known but untitled: still openable, under the same kind of name.
    let untitled = catalog.name(HOST, &group(GroupKind::Thread, "untitled"));
    assert_eq!(untitled.title, "T3 thread untitled");
    assert!(untitled.link.is_some());
    // With no environment id there is nothing to build a link from.
    let rows = row("a", "a", "", "A thread");
    let named = with_catalog(Catalog::parse("", &rows)).name(HOST, &group(GroupKind::Thread, "a"));
    assert_eq!((named.title.as_str(), named.link), ("A thread", None));
}

#[test]
fn a_checkout_is_the_thread_whose_worktree_it_is() {
    let catalog = catalog();
    let thread = catalog.name(HOST, &group(GroupKind::Thread, "root-1"));
    // The worktree itself, with or without a trailing slash.
    assert_eq!(catalog.name(HOST, &group(GroupKind::Dir, WORKTREE)), thread);
    let slashed = format!("{WORKTREE}/");
    assert_eq!(catalog.name(HOST, &group(GroupKind::Dir, &slashed)), thread);
    // A copy synced to another machine under the worktree's short name.
    let synced = "/home/u/repos/app-worktrees/work-e60f1fcb";
    assert_eq!(catalog.name(HOST, &group(GroupKind::Dir, synced)), thread);
}

#[test]
fn a_checkout_no_thread_works_in_is_called_by_its_directory() {
    let catalog = catalog();
    for dir in [
        "/Users/u/repos/app",
        // A prefix of a worktree's name is not that worktree.
        "/home/u/repos/work",
        "/home/u/repos/work-e60f1fcb-a2d154cd",
    ] {
        let named = catalog.name(HOST, &group(GroupKind::Dir, dir));
        assert_eq!(named.title, dir.rsplit('/').next().unwrap());
        assert_eq!(named.link, None, "{dir}");
        assert_eq!(named.identity, format!("dir:{dir}"));
    }
}

#[test]
fn catalogs_prefer_the_process_host_and_scope_links_to_the_thread_owner() {
    let mut catalogs = catalog();
    let remote_path = "/home/u/worktrees/remote-0123456789abcdef";
    let remote = [
        row("root-1", "root-1", remote_path, "Remote thread"),
        row("remote-child", "root-1", "", "Remote child"),
        row("remote-hidden", "root-1", "", "Below the visible groups"),
        row("other", "other", WORKTREE, "Same path on another host"),
        row("foreign", "foreign", "/repos/app", "Remote ordinary path"),
    ]
    .concat();
    assert!(Catalogs::update(
        &mut catalogs,
        REMOTE,
        Some(Catalog::parse("remote-env", &remote))
    ));

    let shared_id = group(GroupKind::Thread, "root-1");
    let local = catalogs.name(HOST, &shared_id);
    let linked = catalogs.name(REMOTE, &shared_id);
    assert_eq!(local.title, "Payroll failure alerts");
    assert_eq!(linked.title, "Remote thread");
    assert_eq!(
        linked.link.as_deref(),
        Some("t3code://threads/remote-env/root-1")
    );
    assert_ne!(local.identity, linked.identity);
    assert_eq!(catalogs.name(HOST, &group(GroupKind::Dir, WORKTREE)), local);
    assert_eq!(
        catalogs
            .name(REMOTE, &group(GroupKind::Dir, WORKTREE))
            .title,
        "Same path on another host"
    );
    assert_eq!(
        catalogs
            .name(HOST, &group(GroupKind::Dir, "/repos/app"))
            .link,
        None
    );
    assert_eq!(
        catalogs.name(HOST, &group(GroupKind::Thread, "remote-child")),
        linked
    );
    assert_eq!(
        catalogs.name(HOST, &group(GroupKind::Dir, "/srv/synced/remote")),
        linked
    );
    assert_eq!(catalogs.name("another-host", &shared_id).link, None);

    let mut sources = vec![(GroupKind::Thread as u8, "remote-child".to_owned())];
    catalogs.include_group_sources(HOST, &linked.identity, &mut sources);
    // The same root ID and foreign absolute checkout cannot be added to a kill
    // on this host. A distinct tagged child still belongs to the clicked row.
    assert_eq!(
        sources,
        [(0, "remote-child".into()), (0, "remote-hidden".into())]
    );

    Catalogs::retain(&mut catalogs, |host| host == HOST);
    assert_eq!(
        catalogs
            .name(HOST, &group(GroupKind::Thread, "remote-child"))
            .link,
        None
    );
}

#[test]
fn no_t3_code_on_the_machine_is_no_state_directory() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().to_path_buf();
    assert_eq!(state_dir(None, None), None);
    assert_eq!(state_dir(None, Some(home.clone())), None);
    // A `.t3` without a thread database is not T3 Code's state either.
    let userdata = home.join(".t3/userdata");
    std::fs::create_dir_all(&userdata).unwrap();
    assert_eq!(state_dir(None, Some(home.clone())), None);
    std::fs::write(userdata.join(DATABASE), "").unwrap();
    assert_eq!(state_dir(None, Some(home.clone())), Some(userdata.clone()));
    // `T3CODE_HOME` wins when it is set to something, and is ignored empty.
    assert_eq!(
        state_dir(Some(home.join("elsewhere")), Some(home.clone())),
        None
    );
    assert_eq!(state_dir(Some(PathBuf::new()), Some(home)), Some(userdata));
}

#[tokio::test]
async fn a_database_that_cannot_be_read_is_no_catalog_and_no_error() {
    let tmp = tempfile::tempdir().unwrap();
    // No file at all, then a file that is not a database.
    assert_eq!(read(tmp.path()).await, None);
    std::fs::write(tmp.path().join(DATABASE), "this is not sqlite").unwrap();
    assert_eq!(read(tmp.path()).await, None);
}

#[tokio::test]
async fn the_catalog_is_read_from_t3_codes_own_database() {
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path().join("T3 home with spaces");
    let userdata = base.join("userdata");
    std::fs::create_dir_all(&userdata).unwrap();
    let payload = |root: &str, worktree: &str| {
        format!(r#"{{"lineage":{{"rootThreadId":"{root}"}},"worktreePath":{worktree}}}"#)
    };
    let sql = format!(
        "create table orchestration_v2_projection_threads (thread_id text, title text, \
         updated_at text, deleted_at text, payload_json text); \
         insert into orchestration_v2_projection_threads values \
         ('root-1', 'Payroll' || char(10) || 'alerts', '2026-12-01', null, '{root}'), \
         ('sub-1', 'Review', '2026-12-02', null, '{sub}'), \
         ('gone', 'Deleted', '2026-12-03', '2026-12-03', '{root}'), \
         ('broken', 'Not JSON', '2026-12-03', null, '{{');",
        root = payload("root-1", &format!("\"{WORKTREE}\"")),
        sub = payload("root-1", "null"),
    );
    let made = std::process::Command::new("sqlite3")
        .arg(userdata.join(DATABASE))
        .arg(sql)
        .status()
        .expect("sqlite3 runs");
    assert!(made.success());
    std::fs::write(userdata.join(ENVIRONMENT_ID), format!("{ENV}\n")).unwrap();

    let local = read(&userdata).await.expect("a local catalog");
    // SSH delivers one command string to the remote login shell.
    let mut remote = Command::new("sh");
    remote.arg("-c").env("T3CODE_HOME", &base);
    assert_eq!(read_remote(remote).await, Some(local));

    let catalog = with_catalog(read(&userdata).await.expect("a catalog"));
    let thread = catalog.name(HOST, &group(GroupKind::Thread, "sub-1"));
    assert_eq!(thread.title, "Payroll alerts", "a title is one line");
    assert_eq!(
        thread.link.as_deref(),
        Some("t3code://threads/59491c26-3b40-4457-a516-1b7c7826abe0/root-1")
    );
    assert_eq!(catalog.name(HOST, &group(GroupKind::Dir, WORKTREE)), thread);
    for absent in ["gone", "broken"] {
        assert_eq!(
            catalog.name(HOST, &group(GroupKind::Thread, absent)).link,
            None
        );
    }
}
