use super::*;

fn scan(pieces: &[&[u8]]) -> Option<String> {
    let mut s = EnvScan::default();
    for p in pieces {
        s.feed(p);
    }
    s.value().map(str::to_string)
}

#[test]
fn the_thread_id_is_read_out_of_an_environment() {
    let env = b"PATH=/bin\0T3CODE_THREAD_ID=thread:sub%3A4ca7\0HOME=/h\0";
    assert_eq!(scan(&[env]).as_deref(), Some("thread:sub%3A4ca7"));
    // Split anywhere, including inside the name and inside the value.
    for cut in 1..env.len() {
        assert_eq!(
            scan(&[&env[..cut], &env[cut..]]).as_deref(),
            Some("thread:sub%3A4ca7"),
            "cut at {cut}"
        );
    }
    // The last entry need not end in a NUL.
    assert_eq!(
        scan(&[b"A=1\0T3CODE_THREAD_ID=abc"]).as_deref(),
        Some("abc")
    );
}

#[test]
fn only_a_whole_plain_id_under_the_exact_name_counts() {
    for env in [
        &b"XT3CODE_THREAD_ID=abc\0"[..],
        b"T3CODE_THREAD_ID_OLD=abc\0",
        b"NOTE=T3CODE_THREAD_ID=abc\0",
        b"T3CODE_THREAD_ID=\0",
        b"T3CODE_THREAD_ID=has space\0",
        b"T3CODE_THREAD_ID=tab\there\0",
        b"",
    ] {
        assert_eq!(scan(&[env]), None, "{:?}", String::from_utf8_lossy(env));
    }
    let long = format!("T3CODE_THREAD_ID={}\0", "x".repeat(THREAD_ID_CAP + 1));
    assert_eq!(scan(&[long.as_bytes()]), None);
    let fits = format!("T3CODE_THREAD_ID={}\0", "x".repeat(THREAD_ID_CAP));
    assert_eq!(
        scan(&[fits.as_bytes()]).map(|v| v.len()),
        Some(THREAD_ID_CAP)
    );
    // A bad value does not hide a good one later.
    assert_eq!(
        scan(&[b"T3CODE_THREAD_ID=a b\0T3CODE_THREAD_ID=ok\0"]).as_deref(),
        Some("ok")
    );
}

#[test]
fn a_checkout_is_the_nearest_directory_up_holding_git() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let repo = root.join("repo");
    let deep = repo.join("apps/web");
    std::fs::create_dir_all(&deep).unwrap();
    std::fs::write(repo.join(".git"), "gitdir: elsewhere").unwrap();
    let repo_s = repo.to_str().unwrap();
    assert_eq!(checkout_root(deep.to_str().unwrap(), None), Some(repo_s));
    assert_eq!(checkout_root(repo_s, None), Some(repo_s));
    // Outside any checkout, and a checkout that is the home directory.
    assert_eq!(checkout_root(root.to_str().unwrap(), None), None);
    assert_eq!(checkout_root(repo_s, Some(repo_s)), None);
    assert_eq!(checkout_root("/", None), None);
}

#[test]
fn an_environment_file_that_is_not_there_says_so() {
    let mut s = EnvScan::default();
    assert!(!scan_environ_file("/nonexistent/environ", &mut s));
    let tmp = tempfile::NamedTempFile::new().unwrap();
    let filler = format!("FILL={}\0", "y".repeat(3 * PROC_CHUNK_BUF));
    std::fs::write(tmp.path(), format!("{filler}T3CODE_THREAD_ID=t-1\0")).unwrap();
    assert!(scan_environ_file(tmp.path().to_str().unwrap(), &mut s));
    assert_eq!(s.value(), Some("t-1"));
}

#[test]
fn rows_point_at_their_group_or_at_none() {
    let groups = ProcGroups {
        list: vec![ProcGroup::default()],
        rows: vec![0, NO_GROUP, 7],
    };
    assert_eq!(groups.of_row(0), Some(0));
    assert_eq!(groups.of_row(1), None);
    assert_eq!(groups.of_row(2), None, "an index past the list is no group");
    assert_eq!(groups.of_row(3), None);
    assert_eq!(GroupKind::try_from(1), Ok(GroupKind::Dir));
    assert_eq!(GroupKind::try_from(2), Err(2));
}

#[test]
fn the_parent_is_read_past_a_name_that_holds_spaces_and_parentheses() {
    assert_eq!(stat_ppid("4242 (node) S 4100 4242 4100 0 -1"), Some(4100));
    assert_eq!(stat_ppid("7 (next-server (v1) R 1 7 7"), Some(1));
    assert_eq!(stat_ppid("7 (a) b) S 12 7"), Some(12));
    for junk in ["", "7 node S 1", "7 (node)", "7 (node) S", "7 (node) S x"] {
        assert_eq!(stat_ppid(junk), None, "{junk:?}");
    }
}
