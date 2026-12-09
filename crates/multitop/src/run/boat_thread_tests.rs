//! The grouped process table, drawn and clicked.

use super::{feed::apply_threads, *};
use crossterm::event::{KeyModifiers, MouseButton};
use multitop_agent::proc::Proc;
use multitop_agent::proc_tag::{GroupKind, ProcGroup, ProcGroups, NO_GROUP};
use multitop_agent::proto::Payload;
use multitop_agent::render::Snapshot;
use std::sync::Mutex;
use tokio::sync::mpsc;

const SIZE: (u16, u16) = (120, 40);
const LINK: &str = "t3code://threads/env-1/thread-1";

fn snapshot() -> Snapshot {
    let proc = |pid, name: &str, cpu| Proc {
        pid,
        name: name.into(),
        cpu,
        mem: 1 << 20,
    };
    Snapshot {
        cpu_pct: 100.0,
        // Eight cores, so one busy core is an eighth of the machine.
        cores: (0..8).map(|core| (core, 100.0, None)).collect(),
        procs: vec![proc(4242, "tsc", 117.0), proc(87, "launchd", 3.0)],
        groups: ProcGroups {
            list: vec![ProcGroup {
                kind: GroupKind::Thread,
                key: "thread-1".into(),
                cpu: 412.5,
                mem: 9 << 30,
                procs: 14,
            }],
            rows: vec![0, NO_GROUP],
        },
        ..Snapshot::default()
    }
}

/// A fleet of this Mac alone, in Stats, holding `snapshot()`.
fn app() -> App {
    let mut app = super::super::boot::boot_boat_app(Vec::new(), View::Stats);
    apply_sample(&mut app, snapshot(), SIZE);
    app
}

fn apply_sample(app: &mut App, snap: Snapshot, dims: (u16, u16)) {
    assert!(app.apply(crate::app::Msg::Packet {
        panel: 0,
        epoch: app.panels_epoch,
        gen: app.panels[0].gen,
        dims,
        payload: Payload::Monitor(snap),
    }));
}

/// Draw one frame and return its rows of text.
fn draw(app: &mut App) -> Vec<String> {
    draw_at(app, SIZE)
}

fn draw_at(app: &mut App, size: (u16, u16)) -> Vec<String> {
    let mut terminal =
        ratatui::Terminal::new(ratatui::backend::TestBackend::new(size.0, size.1)).unwrap();
    let frame = terminal.draw(|f| crate::ui::draw(f, app)).unwrap();
    frame
        .buffer
        .content()
        .chunks(usize::from(size.0))
        .map(|row| row.iter().map(ratatui::buffer::Cell::symbol).collect())
        .collect()
}

fn click(app: &mut App, column: u16, row: u16) -> bool {
    mouse(
        app,
        MouseEventKind::Down(MouseButton::Left),
        (column, row),
        SIZE,
    )
}

fn mouse(app: &mut App, kind: MouseEventKind, (column, row): (u16, u16), size: (u16, u16)) -> bool {
    let event = MouseEvent {
        kind,
        column,
        row,
        modifiers: KeyModifiers::NONE,
    };
    handle_mouse(app, event, Some(size))
}

static OPENED: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn record(link: &str) {
    OPENED.lock().unwrap().push(link.to_string());
}

fn with_threads(app: &mut App) {
    let field = '\u{1f}';
    let rows = format!("thread-1{field}thread-1{field}{field}Payroll failure alerts\n");
    assert!(apply_threads(
        app,
        "localhost",
        Some(crate::t3::Catalog::parse("env-1", &rows))
    ));
    app.boat.as_mut().unwrap().open_link = crate::boat_fleet::Opener(record);
}

/// Where `needle` is on screen, as (column, row).
fn at(rows: &[String], needle: &str) -> (u16, u16) {
    let (x, y) = rows
        .iter()
        .enumerate()
        .find_map(|(y, row)| Some((row.find(needle)?, y)))
        .unwrap_or_else(|| panic!("{needle:?} is not on screen:\n{}", rows.join("\n")));
    (
        u16::try_from(rows[y][..x].chars().count()).unwrap(),
        u16::try_from(y).unwrap(),
    )
}

#[test]
fn a_thread_is_one_row_its_count_expands_it_and_its_title_opens_it() {
    let mut app = app();
    with_threads(&mut app);
    // Collapsed to begin with: the thread is one row, its totals, and the
    // next row is the process that belongs to no thread.
    let rows = draw(&mut app);
    let (x, y) = at(&rows, "Payroll failure alerts");
    let row = |rows: &[String], offset: u16| rows[usize::from(y + offset)].clone();
    // CPU is a share of the whole machine: 412.5% of one core, of eight.
    assert!(row(&rows, 0).contains("+ \u{d7}14") && row(&rows, 0).contains(" 51.6"));
    assert!(row(&rows, 0).contains("9.0G"));
    assert!(row(&rows, 1).contains(" launchd") && !rows.join("\n").contains("tsc"));

    // A click on the count shows its processes, indented under it.
    let (count_x, _) = at(&rows, "\u{d7}14");
    assert!(click(&mut app, count_x, y));
    let opened = OPENED.lock().unwrap().len();
    assert_eq!(opened, 0, "the count is not the link");
    let rows = draw(&mut app);
    assert!(row(&rows, 0).contains("- \u{d7}14"));
    assert!(row(&rows, 1).contains("  tsc") && row(&rows, 1).contains("4242"));
    assert!(row(&rows, 1).contains("<0.01G"));
    assert!(
        row(&rows, 1).contains(" 14.6"),
        "117% of one core, of eight"
    );
    assert!(row(&rows, 2).contains(" launchd") && !row(&rows, 2).contains("  launchd"));

    // A click on the title opens the thread and leaves the rows as they are.
    assert!(click(&mut app, x, y));
    assert_eq!(*OPENED.lock().unwrap(), [LINK]);
    assert!(row(&draw(&mut app), 1).contains("  tsc"));
    // A process row is neither: the click falls through to the grid.
    assert!(!click(&mut app, x, y + 1));
    assert!(!click(&mut app, count_x, y + 1));
    assert_eq!(OPENED.lock().unwrap().len(), 1);

    // The count again hides them.
    assert!(click(&mut app, count_x, y));
    let rows = draw(&mut app);
    assert!(row(&rows, 0).contains("+ \u{d7}14") && !rows.join("\n").contains("tsc"));

    // The list has no thread rows, so the same spot opens nothing there...
    app.boat.as_mut().unwrap().list_open = true;
    draw(&mut app);
    app.boat.as_mut().unwrap().list_open = false;
    assert!(!click(&mut app, x, y));
    // ...and an unchanged thread list is not a reason to redraw.
    let field = '\u{1f}';
    let same = format!("thread-1{field}thread-1{field}{field}Payroll failure alerts\n");
    assert!(!apply_threads(
        &mut app,
        "localhost",
        Some(crate::t3::Catalog::parse("env-1", &same))
    ));
}

#[test]
fn expanding_the_last_visible_group_reveals_its_first_process() {
    let size = (115, 13);
    let mut app = app();
    with_threads(&mut app);
    let mut snap = snapshot();
    for pid in [8888, 9999] {
        snap.procs.insert(
            0,
            Proc {
                pid,
                name: "busy".into(),
                cpu: 500.0,
                mem: 1 << 20,
            },
        );
        snap.groups.rows.insert(0, NO_GROUP);
    }
    apply_sample(&mut app, snap, size);
    let rows = draw_at(&mut app, size);
    let position = at(&rows, "\u{d7}14");
    assert!(rows[usize::from(position.1 + 1)].contains("╰"));
    assert!(mouse(
        &mut app,
        MouseEventKind::Down(MouseButton::Left),
        position,
        size
    ));
    let rows = draw_at(&mut app, size);
    assert_eq!(at(&rows, "- \u{d7}14").1 + 1, at(&rows, "4242").1);
}

#[test]
fn a_remote_catalog_alone_makes_the_thread_row_open_its_own_environment() {
    let server = Server {
        host: "remote".into(),
        port: crate::config::DEFAULT_PORT,
        ..Server::default()
    };
    let remote = panel_key(&server).into_owned();
    let mut app = super::super::boot::boot_boat_app(vec![server], View::Stats);
    app.focused_panel = Some(1);
    assert!(app.apply(crate::app::Msg::Packet {
        panel: 1,
        epoch: app.panels_epoch,
        gen: app.panels[1].gen,
        dims: SIZE,
        payload: Payload::Monitor(snapshot()),
    }));
    let field = '\u{1f}';
    let rows = format!("thread-1{field}thread-1{field}{field}Remote infrastructure work\n");
    assert!(apply_threads(
        &mut app,
        &remote,
        Some(crate::t3::Catalog::parse("remote-env", &rows))
    ));

    let drawn = draw(&mut app);
    let (x, y) = at(&drawn, "Remote infrastructure work");
    assert_eq!(
        app.boat.as_ref().unwrap().row_click_at(x, y, false),
        Some(crate::boat_fleet::RowClick::Open(
            "t3code://threads/remote-env/thread-1".into()
        ))
    );
    assert!(apply_threads(&mut app, &remote, None));
    assert!(!draw(&mut app)
        .join("\n")
        .contains("Remote infrastructure work"));
}

#[test]
fn right_click_opens_a_centered_modal_and_cancel_dismisses_it() {
    let mut app = app();
    with_threads(&mut app);
    let rows = draw(&mut app);
    let name = at(&rows, "Payroll failure alerts");
    let right = MouseEventKind::Down(MouseButton::Right);
    assert!(!mouse(&mut app, right, (name.0, name.1 + 1), SIZE));
    assert!(mouse(&mut app, right, name, SIZE));
    let target = app
        .boat
        .as_ref()
        .unwrap()
        .group_kill_confirm
        .as_ref()
        .unwrap();
    assert_eq!(
        target.groups,
        [(GroupKind::Thread as u8, "thread-1".into())]
    );
    let rows = draw(&mut app);
    let title = at(&rows, "Kill process group?");
    assert_eq!(title.1, (SIZE.1 - 12) / 2 + 2);
    assert_eq!(title.0, (SIZE.0 - 60) / 2 + 3);
    assert!(rows.join("\n").contains("14 processes listed"));
    assert!(!rows.last().unwrap().contains("processes listed"));
    let (cancel_x, cancel_y) = at(&rows, "Cancel  Esc");
    let (_, kill_y) = at(&rows, "Kill  K");
    assert_eq!(cancel_y, kill_y);

    let (tx, mut rx) = mpsc::channel(1);
    let mut tasks = super::super::tasks::Tasks::new(1);
    let send_key = |key, app: &mut App, tasks: &mut super::super::tasks::Tasks| {
        super::super::confirm_keys::confirmation_keys(
            KeyEvent::new(key, KeyModifiers::NONE),
            app,
            SIZE,
            &tx,
            tasks,
        )
    };
    assert!(send_key(KeyCode::Enter, &mut app, &mut tasks));
    assert!(app.active_confirm().is_some());
    let left = |column, row| MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column,
        row,
        modifiers: KeyModifiers::NONE,
    };
    let click_modal = super::super::confirm_keys::group_confirm_mouse;
    assert!(click_modal(left(0, 0), &mut app, &tx));
    assert!(app.active_confirm().is_some());
    assert!(click_modal(left(cancel_x, cancel_y), &mut app, &tx));
    assert!(app.active_confirm().is_none());
    assert!(rx.try_recv().is_err());
}

#[tokio::test(start_paused = true)]
async fn hovering_holds_processes_for_six_seconds_while_metrics_update() {
    use std::time::Duration;

    let mut app = app();
    with_threads(&mut app);
    let rows = draw(&mut app);
    let count = at(&rows, "\u{d7}14");
    mouse(&mut app, MouseEventKind::Moved, count, SIZE);
    draw(&mut app);

    let mut next = snapshot();
    next.procs[0].name = "next-worker".into();
    next.mem = multitop_agent::proc::Usage::new(4 << 30, 2 << 30);
    apply_sample(&mut app, next.clone(), SIZE);
    tokio::time::advance(Duration::from_secs(5)).await;
    assert!(click(&mut app, count.0, count.1));
    let text = draw(&mut app).join("\n");
    assert!(text.contains("tsc") && text.contains("2.0G"));
    assert!(!text.contains("next-worker"));

    tokio::time::advance(Duration::from_secs(1)).await;
    assert!(draw(&mut app).join("\n").contains("next-worker"));

    next.procs[0].name = "latest-worker".into();
    apply_sample(&mut app, next, SIZE);
    assert!(!draw(&mut app).join("\n").contains("latest-worker"));
    mouse(&mut app, MouseEventKind::Moved, (0, 0), SIZE);
    assert!(draw(&mut app).join("\n").contains("latest-worker"));
}

#[test]
fn without_t3_code_the_same_snapshot_draws_the_plain_table() {
    let mut app = app();
    let rows = draw(&mut app);
    let text = rows.join("\n");
    assert!(text.contains("tsc") && text.contains("launchd"));
    assert!(!text.contains('\u{d7}') && !text.contains(" 51.6"));
    assert!(
        text.contains(" 14.6"),
        "a process's CPU is still of the machine"
    );
    let links = app.boat.as_ref().unwrap().row_clicks.lock().unwrap().len();
    assert_eq!(links, 0, "nothing on screen acts on a click");
    // Outside Boat mode there is no fleet state to hold a thread list.
    let mut plain = App::new(vec![crate::boat::local_server()]);
    assert!(!apply_threads(
        &mut plain,
        "localhost",
        Some(crate::t3::Catalog::default())
    ));
}
