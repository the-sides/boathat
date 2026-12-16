use multitop::{
    app::{App, Msg},
    boat, boat_fleet,
    panel::Mode,
};
use multitop_agent::{
    proc::{Proc, Usage},
    proc_name::ProcName,
    proto::Payload,
    render::Snapshot,
};
use ratatui::{backend::TestBackend, buffer::Buffer, Terminal};

fn fixture() -> App {
    let mut app = App::new(vec![boat::local_server()]);
    app.boat = Some(boat_fleet::State::default());
    for cpu in [20.0, 55.0, 95.0].into_iter().cycle().take(200) {
        app.apply(Msg::Packet {
            panel: 0,
            gen: 0,
            epoch: 0,
            dims: (158, 48),
            payload: Payload::Monitor(Snapshot {
                host: "demo-local".into(),
                cpu_pct: cpu,
                cores: (0..8).map(|id| (id, cpu, None)).collect(),
                mem: Usage::new(16 << 30, 6 << 30),
                disk: Usage::new(128 << 30, 40 << 30),
                swap: Some(Usage::new(8 << 30, 1 << 30)),
                procs: (0..100)
                    .map(|id| Proc {
                        pid: id + 100,
                        name: ProcName::new("demo-worker"),
                        cpu: 5.0,
                        mem: 20 << 20,
                    })
                    .collect(),
                ..Snapshot::default()
            }),
        });
    }
    app
}

fn draw(app: &mut App, width: u16, height: u16) -> Buffer {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal
        .draw(|frame| multitop::ui::draw(frame, app))
        .unwrap();
    terminal.backend().buffer().clone()
}

fn text(buffer: &Buffer) -> String {
    buffer
        .content
        .iter()
        .map(ratatui::buffer::Cell::symbol)
        .collect()
}

#[test]
fn tim_mode_keeps_all_host_statuses_visible_and_uses_spare_rows_for_trends() {
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use multitop::{config::Server, panel::Panel, run};
    use multitop_agent::proc_disk::IoPressure;
    use std::sync::Arc;

    let _guard = multitop::password_store::lock_for_test();
    multitop::password_store::enable_mock_store();
    let mut app = fixture();
    let (tx, _rx) = tokio::sync::mpsc::channel(4);
    let (_dims_tx, dims) = tokio::sync::watch::channel((100, 29));
    let dims = Arc::new(dims);
    let mut tasks = run::Tasks::new(3);
    let mut press = |app: &mut App, key, modifiers| {
        run::handle_key(
            KeyEvent::new(KeyCode::Char(key), modifiers),
            app,
            (100, 29),
            &dims,
            &tx,
            &mut tasks,
        );
    };
    press(&mut app, 'b', KeyModifiers::NONE);
    press(&mut app, 't', KeyModifiers::NONE);
    let theme = app.theme_idx;
    press(&mut app, 'T', KeyModifiers::SHIFT);
    assert_ne!(app.theme_idx, theme);

    app.panels.push(Panel::new(Server {
        host: "demo-ssh".into(),
        name: Some("Build server".into()),
        ..Server::default()
    }));
    let sandbox = boat::parse_inventory(
        br#"{"sandboxes":[{"id":"bx_demo","name":"Test Boat","state":"idle"}]}"#,
    )
    .unwrap()
    .remove(0);
    app.panels.push(Panel::new(sandbox.server()));
    app.boat.as_mut().unwrap().inventory.push(sandbox);
    for i in 0..3 {
        for (panel, cpu, mem, disk, io_pressure) in [
            (0, if i == 2 { 99.0 } else { 12.0 }, 56, 86, None),
            (
                1,
                34.0,
                95,
                31,
                Some(IoPressure {
                    some_avg10: 58.0,
                    full_avg10: 10.0,
                }),
            ),
            (2, 26.0, 74, 96, None),
        ] {
            app.apply(Msg::Packet {
                panel,
                epoch: app.panels_epoch,
                gen: app.panels[panel].gen,
                dims: (100, 29),
                payload: Payload::Monitor(Snapshot {
                    cpu_pct: cpu,
                    mem: Usage::new(100, mem),
                    disk: Usage::new(100, disk),
                    swap: Some(Usage::new(100, 46)),
                    io_pressure,
                    ..Snapshot::default()
                }),
            });
        }
    }

    let roomy = text(&draw(&mut app, 100, 29));
    let tight = text(&draw(&mut app, 68, 13));
    for output in [&roomy, &tight] {
        for expected in [
            "This Mac [local]",
            "Build server",
            "Test Boat",
            "Normal",
            "Busy · I/O wait 58%",
            "Needs attention · Disk 4% free",
            "t Timmy on",
            "C auto on",
        ] {
            assert!(output.contains(expected), "missing {expected}: {output}");
        }
        assert_eq!(output.matches("SWAP  46%").count(), 3);
        assert!(!output.contains("proc┌"));
    }
    for label in [
        "CPU trend",
        "I/O trend",
        "Disk trend",
        "Also · Memory 95% used",
    ] {
        assert!(roomy.contains(label), "missing {label}");
        assert!(!tight.contains(label), "crowded tile shows {label}");
    }
    press(&mut app, 't', KeyModifiers::NONE);
    let regular = text(&draw(&mut app, 200, 58));
    assert!(regular.contains("t Timmy off"));
    assert!(regular.contains("proc┌"));
    assert!(!regular.contains("Busy · I/O wait"));
}

#[test]
fn framed_stats_keep_processes_on_right_and_scroll_them() {
    let _guard = multitop::password_store::lock_for_test();
    multitop::password_store::enable_mock_store();
    let mut app = fixture();
    let screen = draw(&mut app, 160, 50);
    let output = text(&screen);
    for label in [
        "This Mac [local]",
        "SWAP 1.0G/8.0G",
        "┐¹cpu┌",
        "┐²mem┌",
        "Swap:",
        "┐³net┌",
        "┐⁴proc┌",
        "demo-worker",
    ] {
        assert!(output.contains(label), "missing {label}");
    }
    // btop's arrangement: memory and network stack on the left, processes on the right.
    let column = |label: &str| {
        screen
            .content
            .windows(label.len())
            .position(|window| {
                window
                    .iter()
                    .map(ratatui::buffer::Cell::symbol)
                    .collect::<String>()
                    == label
            })
            .unwrap()
            % 160
    };
    assert!(column("net") < 80 && column("proc") > 70);
    // Scrolling moves only the process list.
    app.panels[0].scroll_offset = 10;
    let scrolled = text(&draw(&mut app, 160, 50));
    assert!(scrolled.contains("110 demo-worker") && !scrolled.contains("100 demo-worker"));
}

#[test]
fn graphs_have_height_colors_and_no_network_at_all_sizes() {
    let _guard = multitop::password_store::lock_for_test();
    multitop::password_store::enable_mock_store();
    let mut app = fixture();
    let mut inventory = boat::parse_inventory(
        br#"{"sandboxes":[{"id":"bx_demo","name":"Demo machine with a distinctive branch name","state":"idle","type":"xlarge"}]}"#,
    )
    .unwrap();
    let sandbox = inventory.pop().unwrap();
    let state = app.boat.as_mut().unwrap();
    let received_at = state.samples.remove("localhost").unwrap();
    state.samples.insert(sandbox.id.clone(), received_at);
    app.panels[0].server = sandbox.server();
    state.inventory.push(sandbox);
    app.panels[0].mode = Mode::Graphs;
    app.rerender_all((158, 48));
    let screen = draw(&mut app, 160, 50);
    let output = text(&screen);
    assert!(output.contains("CPU") && output.contains("MEM"));
    assert!(!output.contains("NET"));
    let rows: Vec<_> = screen
        .content
        .chunks(160)
        .map(|row| {
            row.iter()
                .map(ratatui::buffer::Cell::symbol)
                .collect::<String>()
        })
        .collect();
    assert!(rows[0].contains("Demo machine with a distinctive branch name [idle]"));
    assert!(!output.contains("SIZE"));
    let cpu = rows.iter().find(|row| row.contains("CPU 55%")).unwrap();
    assert!(cpu.ends_with(" XL ╮│"), "{cpu}");
    let mem = rows.iter().find(|row| row.contains("MEM 38%")).unwrap();
    assert!(mem.ends_with(" SWAP 1.0GiB/8.0GiB ╮│"), "{mem}");
    let colors: std::collections::HashSet<_> = screen
        .content
        .iter()
        .filter(|cell| {
            cell.symbol()
                .chars()
                .any(|c| ('\u{2801}'..='\u{28ff}').contains(&c))
        })
        .map(|cell| cell.fg)
        .collect();
    assert!(colors.len() >= 3, "gradient had {} colors", colors.len());
    for (width, height) in [(1, 1), (24, 8), (40, 12), (80, 24), (200, 60)] {
        assert!(!text(&draw(&mut app, width, height)).contains("NET"));
    }
}

#[test]
fn connection_error_replaces_live_stats_and_stale_swap_title() {
    let _guard = multitop::password_store::lock_for_test();
    multitop::password_store::enable_mock_store();
    for mode in [Mode::Monitor, Mode::Graphs] {
        let mut app = fixture();
        app.panels[0].mode = mode;
        app.apply(Msg::Frame {
            panel: 0,
            epoch: 0,
            lines: vec!["Connection lost; retrying".into()],
        });
        let output = text(&draw(&mut app, 160, 50));
        assert!(output.contains("Connection lost; retrying"));
        assert!(output.contains("no live sample"));
        assert!(!output.contains("SWAP 1.0G"));
        assert!(!output.contains("demo-worker"));
    }
}

#[test]
fn notices_remain_visible_after_visual_redesign() {
    let _guard = multitop::password_store::lock_for_test();
    multitop::password_store::enable_mock_store();
    let mut app = fixture();
    app.panels[0].note("Discovery unavailable; keeping previous fleet".into());
    assert!(text(&draw(&mut app, 160, 50)).contains("Discovery unavailable"));
}

#[test]
fn long_names_keep_swap_visible_and_process_controls_are_removed() {
    let _guard = multitop::password_store::lock_for_test();
    multitop::password_store::enable_mock_store();
    let mut app = fixture();
    app.panels[0].server.name = Some("demo-machine-with-a-long-branch-name-".repeat(4));
    if let Some(Payload::Monitor(snapshot)) = &mut app.panels[0].last_monitor {
        snapshot.procs[0].name = ProcName::new("\u{1b}[31mworker\r");
    }
    let output = text(&draw(&mut app, 80, 40));
    assert!(output.contains("SWAP 1.0G/8.0G"));
    assert!(output.contains("worker"));
    assert!(!output.contains('\u{1b}') && !output.contains('\r'));
}

#[test]
fn short_bottom_graph_tile_always_fits_cpu_and_memory_without_scroll() {
    let _guard = multitop::password_store::lock_for_test();
    multitop::password_store::enable_mock_store();
    let mut app = fixture();
    let mut second = app.panels[0].clone();
    second.server.name = Some("Demo boat [idle]".into());
    app.panels.push(second);
    for panel in &mut app.panels {
        panel.mode = Mode::Graphs;
    }
    // Simulate a cached frame prepared before a terminal resize, then wheel
    // events over the shorter bottom tile. Neither may move metric headings.
    app.rerender_all((158, 32));
    for height in [36, 40, 42, 44, 50] {
        app.panels[1].scroll_offset = 15;
        let screen = draw(&mut app, 100, height);
        let (areas, _) = multitop::ui::regions(screen.area, 2);
        for area in areas {
            let output: String = (area.y..area.bottom())
                .flat_map(|y| (area.x..area.right()).map(move |x| (x, y)))
                .map(|point| screen[point].symbol())
                .collect();
            assert!(
                output.contains("CPU") && output.contains("MEM"),
                "height {height}: {output}"
            );
        }
        assert_eq!(app.panels[1].scroll_offset, 0);
        app.scroll_panel_up(1, 3);
        app.scroll_panel_down(1, 3);
        app.selected_panel = 1;
        app.scroll_to_top();
        assert_eq!(app.panels[1].scroll_offset, 0);
    }
}

#[test]
fn short_stats_tiles_only_scroll_processes_while_metrics_stay_fixed() {
    let _guard = multitop::password_store::lock_for_test();
    multitop::password_store::enable_mock_store();
    let mut app = fixture();
    for height in [12, 16, 20, 22] {
        app.panels[0].scroll_offset = 0;
        let before = draw(&mut app, 100, height);
        app.scroll_panel_down(0, 5);
        let after = draw(&mut app, 100, height);
        let top_rows = |screen: &Buffer| -> String {
            (1..5)
                .flat_map(|y| (0..100).map(move |x| (x, y)))
                .map(|point| screen[point].symbol())
                .collect()
        };
        assert_eq!(top_rows(&before), top_rows(&after));
        assert!(text(&after).contains("CPU"));
        // Short tiles draw memory as a MEM row, taller ones as the framed mem box.
        assert!(text(&after).contains("MEM") || text(&after).contains("┐²mem┌"));
        assert!(app.panels[0].scroll_offset > 0);
        app.scroll_to_top();
        assert_eq!(app.panels[0].scroll_offset, 0);
    }
}

#[test]
fn graph_headings_survive_fleet_growth_notices_and_uneven_resizes() {
    let _guard = multitop::password_store::lock_for_test();
    multitop::password_store::enable_mock_store();
    let mut app = fixture();
    let prototype = app.panels[0].clone();
    for count in [2, 3, 4, 6] {
        app.panels = vec![prototype.clone(); count];
        for panel in &mut app.panels {
            panel.mode = Mode::Graphs;
            panel
                .notes
                .push("Discovery delayed; keeping previous fleet".into());
            panel.scroll_offset = usize::MAX;
        }
        app.rerender_all((158, 48));
        for height in [18, 36, 40, 42, 60] {
            let screen = draw(&mut app, 160, height);
            let (areas, _) = multitop::ui::regions(screen.area, count);
            for area in areas {
                let output: String = (area.y..area.bottom())
                    .flat_map(|y| (area.x..area.right()).map(move |x| (x, y)))
                    .map(|point| screen[point].symbol())
                    .collect();
                assert!(
                    output.contains("CPU") && output.contains("MEM"),
                    "{count} tiles at height {height}"
                );
            }
            assert!(app.panels.iter().all(|panel| panel.scroll_offset == 0));
        }
    }
}

#[test]
fn a_wide_ten_machine_grid_shows_full_dashboard_sections_without_font_zoom() {
    let _guard = multitop::password_store::lock_for_test();
    multitop::password_store::enable_mock_store();
    let mut app = fixture();
    let prototype = app.panels[0].clone();
    app.panels = vec![prototype; 10];
    for (i, panel) in app.panels.iter_mut().enumerate() {
        panel.server.name = Some(format!("Demo machine {i}"));
    }
    for width in [300, 400, 600] {
        let output = text(&draw(&mut app, width, 80));
        assert_eq!(output.matches("┐²mem┌").count(), 10, "width {width}");
        assert_eq!(output.matches("Used:").count(), 10, "width {width}");
        assert_eq!(output.matches("┐⁴proc┌").count(), 10, "width {width}");
    }
}

#[test]
fn inactive_boat_shows_dead_lettering_instead_of_cached_graphs() {
    let _guard = multitop::password_store::lock_for_test();
    multitop::password_store::enable_mock_store();
    let mut app = fixture();
    app.panels[0].server = boat::parse_inventory(br#"{"sandboxes":[{"id":"bx_demo","name":"Demo stopped","state":"stopping","type":"large"}]}"#).unwrap().remove(0).server();
    app.panels[0].mode = Mode::Graphs;
    for (width, height) in [(160, 50), (80, 18), (40, 12)] {
        let output = text(&draw(&mut app, width, height));
        assert!(output.matches('#').count() > 20);
        assert!(!output.contains("MEM") && !output.contains("processes"));
        assert!(!output.contains("Not running"));
        assert_eq!(app.panels[0].scroll_offset, 0);
    }
    assert!(text(&draw(&mut app, 24, 8)).contains("DEAD"));
}

#[test]
fn local_tile_is_not_marked_dead_before_discovery() {
    let _guard = multitop::password_store::lock_for_test();
    multitop::password_store::enable_mock_store();
    let mut app = App::new(vec![boat::local_server()]);
    app.boat = Some(boat_fleet::State::default());
    let output = text(&draw(&mut app, 80, 24));
    assert!(!output.contains("DEAD") && !output.contains('#'));
}

#[test]
fn dead_lettering_is_contained_and_centered_in_a_tall_narrow_tile() {
    let _guard = multitop::password_store::lock_for_test();
    multitop::password_store::enable_mock_store();
    let mut app = fixture();
    app.panels[0].server.host = "boat-offline:bx_demo".into();
    let screen = draw(&mut app, 48, 34);
    let painted: Vec<_> = (1..32)
        .filter(|&y| (1..47).any(|x| screen[(x, y)].symbol() == "#"))
        .collect();
    assert_eq!(
        painted.len(),
        9,
        "the approved contained word is nine rows tall"
    );
    let above = painted[0] - 1;
    let below = 31 - painted.last().unwrap();
    assert!(above.abs_diff(below) <= 1);
}
