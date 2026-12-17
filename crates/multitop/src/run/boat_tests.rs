use super::*;
use tokio::sync::{mpsc, watch};

fn fleet(states: &[(&str, &str)]) -> Vec<Sandbox> {
    let sandboxes: Vec<_> = states
        .iter()
        .map(|(id, state)| serde_json::json!({"id":id,"name":id,"state":state}))
        .collect();
    crate::boat::parse_inventory(
        &serde_json::to_vec(&serde_json::json!({"sandboxes":sandboxes})).unwrap(),
    )
    .unwrap()
}

#[test]
fn boat_high_score_survives_restarts_and_ignores_ties_and_stopped_boats() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("preferences/boat-high-score");
    let mut score = high_score::HighScore::new(path.clone());
    let two = fleet(&[("bx_a", "running"), ("bx_b", "idle"), ("bx_c", "stopped")]);
    let three = fleet(&[("bx_a", "running"), ("bx_b", "idle"), ("bx_c", "ready")]);

    assert_eq!(score.observe(&[]).unwrap(), None);
    assert_eq!(score.observe(&two).unwrap(), Some(2));
    let mut restarted = high_score::HighScore::new(path.clone());
    assert_eq!(restarted.observe(&two).unwrap(), None);
    assert_eq!(restarted.observe(&three).unwrap(), Some(3));
    assert_eq!(score.observe(&three).unwrap(), None);
    assert_eq!(score.observe(&two).unwrap(), None);
    assert_eq!(std::fs::read_to_string(path).unwrap(), "3\n");
}

#[test]
fn boat_high_score_retries_a_contended_write_even_after_boats_stop() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("boat-high-score");
    let lock = std::fs::File::create(path.with_extension("lock")).unwrap();
    lock.lock().unwrap();
    let mut score = high_score::HighScore::new(path);
    assert_eq!(score.observe(&fleet(&[("bx_a", "ready")])).unwrap(), None);
    drop(lock);
    assert_eq!(score.observe(&[]).unwrap(), Some(1));
}

#[test]
fn boat_view_round_trips_to_the_next_session() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("preferences/boat-view");
    assert_eq!(View::load(&path), View::Graphs);
    for view in [View::List, View::Stats, View::Graphs] {
        view.save(&path).unwrap();
        let app = super::super::boot::boot_boat_app(Vec::new(), View::load(&path));
        assert_eq!(View::current(&app), Some(view));
    }
}

#[test]
fn boat_display_round_trips_to_the_next_session() {
    use crate::boat_fleet::Display;

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("preferences/boat-display.toml");
    let defaults = Display::load(&path);
    assert!(!defaults.compact_boats);
    assert!(!defaults.hide_memory);
    assert!(!defaults.hidden(StatsPanel::Network));
    assert!(defaults.hidden(StatsPanel::Disks));

    let mut app = super::super::boot::boot_boat_app(Vec::new(), View::Stats);
    for key in ['b', '1', '2', '3', '4', 'd'] {
        assert!(keys(
            KeyEvent::new(KeyCode::Char(key), KeyModifiers::NONE),
            &mut app,
            (100, 30)
        ));
    }
    app.boat.as_ref().unwrap().display.save(&path).unwrap();

    let restored = Display::load(&path);
    assert!(restored.compact_boats);
    assert!(restored.hide_memory);
    assert!(restored.hidden(StatsPanel::Cpu));
    assert!(restored.hidden(StatsPanel::Network));
    assert!(restored.hidden(StatsPanel::Processes));
    assert!(!restored.hidden(StatsPanel::Disks));

    defaults.save(&path).unwrap();
    assert_eq!(Display::load(&path), defaults);
}

#[test]
fn tim_mode_defaults_to_auto_clear_and_remembers_a_manual_override() {
    use crate::boat_fleet::Display;

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("boat-display.toml");
    std::fs::write(&path, "compact_boats = true\n").unwrap();
    let mut app = super::super::boot::boot_boat_app(Vec::new(), View::List);
    app.boat.as_mut().unwrap().display = Display::load(&path);
    let initial = [("bx_a", "idle"), ("bx_b", "stopped")];
    reconcile(&mut app, Ok(fleet(&initial)));
    let press = |app: &mut App, key| {
        assert!(keys(
            KeyEvent::new(KeyCode::Char(key), KeyModifiers::NONE),
            app,
            (80, 24)
        ));
    };

    press(&mut app, 't');
    assert_eq!(View::current(&app), Some(View::Stats));
    let state = app.boat.as_ref().unwrap();
    assert!(state.auto_clear_enabled());
    assert_eq!(state.list_rows().count(), 1);
    assert!(state.display.compact_boats);
    assert!(!state.is_compact_boat(&app, &app.panels[1]));

    press(&mut app, 'C');
    press(&mut app, 't');
    press(&mut app, 't');
    let state = app.boat.as_ref().unwrap();
    assert!(!state.auto_clear_enabled());
    state.display.save(&path).unwrap();
    let mut restarted = super::super::boot::boot_boat_app(Vec::new(), View::Stats);
    restarted.boat.as_mut().unwrap().display = Display::load(&path);
    reconcile(&mut restarted, Ok(fleet(&initial)));
    let restored = restarted.boat.as_ref().unwrap();
    assert!(restored.display.tim_mode);
    assert!(!restored.auto_clear_enabled());
    assert_eq!(restored.list_rows().count(), 2);
}

#[test]
fn discovery_keeps_selection_and_scrollback_when_another_boat_is_deleted() {
    let mut app = super::super::boot::boot_boat_app(Vec::new(), View::Graphs);
    assert!(reconcile(
        &mut app,
        Ok(fleet(&[("bx_a", "idle"), ("bx_b", "idle")]))
    ));
    app.selected_panel = 2;
    app.focused_panel = Some(2);
    app.panels[2].note("keep this history".into());
    let old_epoch = app.panels_epoch;
    assert!(reconcile(&mut app, Ok(fleet(&[("bx_b", "idle")]))));
    assert!(app.panels_epoch > old_epoch);
    assert_eq!(app.selected_panel, 1);
    assert_eq!(app.focused_panel, Some(1));
    assert!(app.panels[1].notes.contains(&"keep this history".into()));
    assert_eq!(app.panels[1].mode, Mode::Graphs);
    assert!(!app.apply(crate::app::Msg::Frame {
        panel: 0,
        epoch: old_epoch,
        lines: vec!["old boat".into()],
    }));
}

#[test]
fn discovery_keeps_fetch_cards_and_puts_arrivals_in_fetch() {
    let mut app = super::super::boot::boot_boat_app(Vec::new(), View::Graphs);
    reconcile(
        &mut app,
        Ok(fleet(&[("bx_a", "running"), ("bx_b", "idle")])),
    );
    app.toggle_fetch((100, 30));
    let survivor = app
        .panels
        .iter()
        .position(|p| p.server.host == "boat:bx_b")
        .unwrap();
    app.selected_panel = survivor;
    app.panels[survivor].last_fetch = Some(multitop_agent::fetch::FetchSnapshot {
        os: "Ubuntu".into(),
        ..Default::default()
    });
    app.panels[survivor].show_body(["cached details".into()]);
    assert!(reconcile(
        &mut app,
        Ok(fleet(&[
            ("bx_a", "stopped"),
            ("bx_b", "idle"),
            ("bx_c", "ready")
        ]))
    ));

    let survivor = &app.panels[app.selected_panel];
    assert_eq!(survivor.mode, Mode::Fetch);
    assert_eq!(survivor.last_fetch.as_ref().unwrap().os, "Ubuntu");
    assert_eq!(survivor.view[1], "cached details");
    let arrival = app
        .panels
        .iter()
        .find(|p| p.server.host == "boat:bx_c")
        .unwrap();
    assert_eq!(arrival.mode, Mode::Fetch);
    assert!(arrival.view[1].contains("Fetching"));
    let stopped = app
        .panels
        .iter()
        .find(|p| p.server.host == "boat-offline:bx_a")
        .unwrap();
    assert_eq!(stopped.mode, Mode::Monitor);
    reconcile(&mut app, Ok(fleet(&[("bx_b", "idle")])));
    assert_eq!(app.panels[app.selected_panel].mode, Mode::Fetch);
}

#[test]
fn fire_requires_the_toggle_and_more_than_four_running_boats() {
    let mut app = super::super::boot::boot_boat_app(Vec::new(), View::Graphs);
    let four = [
        ("bx_a", "running"),
        ("bx_b", "ready"),
        ("bx_c", "idle"),
        ("bx_d", "running"),
    ];
    let mut states = four.to_vec();
    states.push(("bx_e", "stopped"));
    reconcile(&mut app, Ok(fleet(&states)));
    let fire = KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE);
    assert!(keys(fire, &mut app, (100, 30)));
    assert!(app.boat.as_ref().unwrap().fire().is_none());
    states[4].1 = "running";
    reconcile(&mut app, Ok(fleet(&states)));
    assert_eq!(app.boat.as_ref().unwrap().fire().unwrap().0, 5);
    assert!(keys(fire, &mut app, (100, 30)));
    assert!(app.boat.as_ref().unwrap().fire().is_none());
    assert!(!app.in_fetch());

    app.boat.as_mut().unwrap().fire = crate::boat_fleet::Fire::Unavailable;
    let preferences = app.boat.as_ref().unwrap().display;
    assert!(keys(fire, &mut app, (100, 30)));
    assert!(app.boat.as_ref().unwrap().fire().is_none());
    assert_eq!(app.boat.as_ref().unwrap().display, preferences);
    assert!(crate::boat_fleet::summary(&app).contains("fire unavailable"));
}

#[test]
fn regular_and_timmy_fire_preferences_survive_mode_changes_and_restarts() {
    use crate::boat_fleet::Display;

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("boat-display.toml");
    // Existing preferences have no fire settings.
    std::fs::write(&path, "compact_boats = true\n").unwrap();
    let launch = || {
        let mut app = super::super::boot::boot_boat_app(Vec::new(), View::Stats);
        app.boat.as_mut().unwrap().display = Display::load(&path);
        let boats = fleet(&[
            ("bx_a", "idle"),
            ("bx_b", "idle"),
            ("bx_c", "idle"),
            ("bx_d", "idle"),
            ("bx_e", "idle"),
        ]);
        reconcile(&mut app, Ok(boats));
        app
    };
    let press = |app: &mut App, key| {
        let event = KeyEvent::new(KeyCode::Char(key), KeyModifiers::NONE);
        assert!(keys(event, app, (100, 30)));
    };
    let active = |app: &App| app.boat.as_ref().unwrap().fire().is_some();

    let mut app = launch();
    assert!(!active(&app));
    press(&mut app, 't');
    assert!(active(&app));
    press(&mut app, 'f');
    assert!(!active(&app));
    press(&mut app, 't');
    assert!(!active(&app));
    press(&mut app, 'f');
    assert!(active(&app));
    app.boat.as_ref().unwrap().display.save(&path).unwrap();

    let mut restarted = launch();
    assert!(restarted.boat.as_ref().unwrap().display.compact_boats);
    assert!(active(&restarted));
    press(&mut restarted, 't');
    assert!(!active(&restarted));
    restarted
        .boat
        .as_ref()
        .unwrap()
        .display
        .save(&path)
        .unwrap();
    let mut timmy = launch();
    assert!(!active(&timmy));
    press(&mut timmy, 't');
    assert!(active(&timmy));
}

#[test]
fn configured_ssh_host_keeps_live_metrics_and_selection_across_inventory_changes() {
    let server = Server {
        host: "homebox".into(),
        user: "monitor".into(),
        name: Some("Home box".into()),
        port: 22,
        ..Server::default()
    };
    let mut app = super::super::boot::boot_boat_app(vec![server.clone()], View::Graphs);
    assert_eq!(app.panels[1].server, server);
    app.selected_panel = 1;
    app.focused_panel = Some(1);
    app.apply(crate::app::Msg::Packet {
        panel: 1,
        epoch: app.panels_epoch,
        gen: app.panels[1].gen,
        dims: (100, 30),
        payload: multitop_agent::proto::Payload::Monitor(multitop_agent::render::Snapshot {
            cpu_pct: 25.0,
            ..multitop_agent::render::Snapshot::default()
        }),
    });
    assert!(reconcile(&mut app, Ok(fleet(&[("bx_a", "idle")]))));
    assert_eq!(app.selected_panel, 1);
    assert_eq!(app.focused_panel, Some(1));
    assert_eq!(app.panels[1].server, server);
    let state = app.boat.as_mut().unwrap();
    assert!(state.fresh_sample(&app.panels[1]).is_some());
    state.list_open = true;
    app.filter_query = "homebox".into();
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 30)).unwrap();
    let frame = terminal.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
    let buffer = frame.buffer.content();
    let text: String = buffer.iter().map(ratatui::buffer::Cell::symbol).collect();
    assert!(text.contains("Home box") && text.contains("25%"));
    assert!(!text.contains("bx_a"));
}

#[test]
fn new_boats_inherit_graphs_or_stats_without_losing_existing_history() {
    for mode in [Mode::Monitor, Mode::Graphs] {
        let mut app = App::new(vec![crate::boat::local_server()]);
        app.boat = Some(crate::boat_fleet::State::default());
        assert!(reconcile(&mut app, Ok(fleet(&[("bx_a", "idle")]))));
        if mode == Mode::Graphs {
            app.toggle_graphs((120, 40));
        }
        app.graph_zoom = 3;
        app.panels[1].history.cpu.push(55.0);
        let history = app.panels[1].history.clone();
        assert!(reconcile(
            &mut app,
            Ok(fleet(&[("bx_a", "idle"), ("bx_b", "idle")]))
        ));
        assert!(app.panels.iter().all(|p| p.mode == mode));
        assert_eq!(app.graph_zoom, 3);
        assert_eq!(app.panels[1].history, history);
        let index = app
            .panels
            .iter()
            .position(|p| p.server.host == "boat:bx_b")
            .unwrap();
        assert!(app.apply(crate::app::Msg::Packet {
            panel: index,
            epoch: app.panels_epoch,
            gen: app.panels[index].gen,
            dims: (100, 30),
            payload: multitop_agent::proto::Payload::Monitor(multitop_agent::render::Snapshot {
                cpu_pct: 25.0,
                ..multitop_agent::render::Snapshot::default()
            }),
        }));
        assert_eq!(app.panels[index].mode, mode);
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(300, 80)).unwrap();
        terminal.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
        let (tiles, _) = crate::ui::regions(ratatui::layout::Rect::new(0, 0, 300, 80), 3);
        let tile = tiles[index];
        let buffer = terminal.backend().buffer();
        let text: String = (tile.y..tile.bottom())
            .flat_map(|y| (tile.x..tile.right()).map(move |x| (x, y)))
            .map(|point| buffer[point].symbol())
            .collect();
        if mode == Mode::Monitor {
            assert!(text.contains("¹cpu") && text.contains("²mem") && text.contains("⁴proc"));
        } else {
            assert!(text.contains("CPU") && text.contains("MEM") && !text.contains("⁴proc"));
        }
    }
}

#[test]
fn b_in_stats_draws_boat_history_in_a_short_tile_and_toggles_back() {
    use ratatui::{
        backend::{TestBackend, WindowSize},
        layout::{Rect, Size},
        Terminal,
    };

    let mut app = super::super::boot::boot_boat_app(Vec::new(), View::Stats);
    assert!(reconcile(&mut app, Ok(fleet(&[("bx_a", "idle")]))));
    assert!(app.apply(crate::app::Msg::Packet {
        panel: 1,
        epoch: app.panels_epoch,
        gen: app.panels[1].gen,
        dims: (100, 30),
        payload: multitop_agent::proto::Payload::Monitor(multitop_agent::render::Snapshot {
            cpu_pct: 75.0,
            swap: Some(multitop_agent::proc::Usage::new(8 << 30, 512 << 20)),
            ..multitop_agent::render::Snapshot::default()
        }),
    }));
    let b = KeyEvent::new(KeyCode::Char('b'), KeyModifiers::NONE);
    let area = Rect::new(0, 0, 220, 60);
    let (full, _) = crate::ui::regions(area, 2);
    assert!(keys(b, &mut app, (100, 30)));
    assert_eq!(View::current(&app), Some(View::Stats));
    let mut terminal = Terminal::new(TestBackend::new(area.width, area.height)).unwrap();
    for (pixels, rows) in [(0, 7), (1200, 7), (1260, 6)] {
        app.boat.as_mut().unwrap().compact_tile = WindowSize {
            columns_rows: Size::new(area.width, area.height),
            pixels: Size::new(2200, pixels),
        }
        .into();
        let (compact, keybar) = crate::ui::panel_regions(&app, area, &[0, 1]);
        assert_eq!(compact[0].width, area.width);
        assert_eq!(compact[0].height, keybar.y - rows);
        assert_eq!(compact[1].height, rows);
        let tile = compact[1];
        assert_eq!(tile.y, compact[0].bottom());
        assert_eq!(tile.bottom(), keybar.y);
        let target = |app, y| super::super::event_loop::visible_panel_at_pos(app, tile.x, y, area);
        assert_eq!(target(&app, tile.bottom() - 1), Some(1));
        assert_eq!(target(&app, tile.bottom()), None);

        terminal.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
        let buffer = terminal.backend().buffer();
        let text: String = (tile.y..tile.bottom())
            .flat_map(|y| (tile.x..tile.right()).map(move |x| (x, y)))
            .map(|point| buffer[point].symbol())
            .collect();
        assert!(text.contains("CPU 75%") && text.contains("MEM"));
        assert!(text.contains("SWAP 0.50G/8.0G"));
        assert!(!text.contains("I/O") && !text.contains("Disk space"));
        assert!(text
            .chars()
            .any(|ch| ('\u{2801}'..='\u{28ff}').contains(&ch)));
    }

    app.toggle_graphs((100, 30));
    assert!(!keys(b, &mut app, (100, 30)));
    assert_eq!(crate::ui::panel_regions(&app, area, &[0, 1]).0, full);
    app.switch_stats();
    assert!(keys(b, &mut app, (100, 30)));
    assert_eq!(crate::ui::panel_regions(&app, area, &[0, 1]).0, full);
}

#[test]
fn compact_boats_wrap_under_the_hardware_grid() {
    use ratatui::layout::Rect;

    let ssh = Server {
        host: "homebox".into(),
        ..Default::default()
    };
    let mut app = super::super::boot::boot_boat_app(vec![ssh], View::Stats);
    assert!(reconcile(
        &mut app,
        Ok(fleet(&[
            ("bx_a", "idle"),
            ("bx_b", "idle"),
            ("bx_c", "idle"),
            ("bx_d", "idle"),
        ]))
    ));
    let b = KeyEvent::new(KeyCode::Char('b'), KeyModifiers::NONE);
    assert!(keys(b, &mut app, (100, 30)));
    let shown = app.filtered_indices();
    let (tiles, keybar) = crate::ui::panel_regions(&app, Rect::new(0, 0, 200, 60), &shown);
    assert_eq!(tiles[0].bottom(), keybar.y - 14);
    assert_eq!(tiles[0].bottom(), tiles[1].bottom());
    assert!(tiles[2..5]
        .iter()
        .all(|tile| tile.y == tiles[0].bottom() && tile.width >= 60));
    assert_eq!(tiles[5].y, tiles[2].bottom());
    assert_eq!(tiles[5].x, tiles[2].x);
    assert_eq!(tiles[5].width, tiles[2].width);
    assert_eq!(tiles[5].bottom(), keybar.y);

    let (narrow, _) = crate::ui::panel_regions(&app, Rect::new(0, 0, 50, 60), &shown);
    assert!(narrow[2..].iter().all(|tile| tile.width == 50));
    assert!(narrow[2..]
        .windows(2)
        .all(|pair| pair[0].bottom() == pair[1].y));
}

#[test]
fn resumed_boat_inherits_graph_view_even_if_offline_tile_is_selected() {
    let mut app = App::new(vec![crate::boat::local_server()]);
    app.boat = Some(crate::boat_fleet::State::default());
    assert!(reconcile(&mut app, Ok(fleet(&[("bx_a", "idle")]))));
    app.toggle_graphs((120, 40));
    app.selected_panel = 1;
    assert!(reconcile(&mut app, Ok(fleet(&[("bx_a", "stopped")]))));
    assert_eq!(app.panels[1].mode, Mode::Monitor);
    assert!(reconcile(
        &mut app,
        Ok(fleet(&[("bx_a", "idle"), ("bx_b", "idle")]))
    ));
    assert!(app.panels.iter().all(|p| p.mode == Mode::Graphs));
}

#[test]
fn unchanged_inventory_does_not_restart_monitors_and_failures_keep_the_fleet() {
    let initial = fleet(&[("bx_a", "idle")]);
    let mut app = super::super::boot::boot_boat_app(Vec::new(), View::Graphs);
    assert!(reconcile(&mut app, Ok(initial)));
    assert!(!reconcile(&mut app, Ok(fleet(&[("bx_a", "idle")]))));
    assert!(!reconcile(&mut app, Err("offline".into())));
    assert_eq!(app.panels.len(), 2);
    assert!(app.panels[0].notes.iter().any(|n| n.starts_with(STALE)));
    assert!(!reconcile(&mut app, Ok(fleet(&[("bx_a", "idle")]))));
    assert_eq!(app.panels[0].notes, [] as [String; 0]);
}

#[test]
fn stopping_and_resuming_invalidates_old_samples_without_losing_identity() {
    let mut app = super::super::boot::boot_boat_app(Vec::new(), View::Graphs);
    assert!(reconcile(&mut app, Ok(fleet(&[("bx_a", "idle")]))));
    app.panels[1].last_frame = Some(vec!["stale CPU".into()]);
    assert!(reconcile(&mut app, Ok(fleet(&[("bx_a", "stopped")]))));
    assert!(app.panels[1].last_frame.is_none());
    assert!(crate::boat::offline(&app.panels[1].server.host));
    assert!(reconcile(&mut app, Ok(fleet(&[("bx_a", "idle")]))));
    assert!(!crate::boat::offline(&app.panels[1].server.host));
    assert!(app.panels[1].view.iter().any(|s| s.contains("Connecting")));
}
#[test]
fn clicking_a_stopped_tile_dismisses_it_but_a_running_tile_is_only_selected() {
    use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
    let mut app = App::new(vec![crate::boat::local_server()]);
    app.boat = Some(crate::boat_fleet::State::default());
    assert!(reconcile(
        &mut app,
        Ok(fleet(&[("bx_a", "idle"), ("bx_b", "stopped")]))
    ));
    let (tiles, _) = crate::ui::regions(
        ratatui::layout::Rect::new(0, 0, 160, 40),
        app.visible_panes(),
    );
    let click = MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: tiles[1].x + 2,
        row: tiles[1].y + 2,
        modifiers: KeyModifiers::NONE,
    };
    assert!(!handle_mouse(&mut app, click, Some((160, 40))));
    assert!(reconcile(
        &mut app,
        Ok(fleet(&[("bx_a", "stopped"), ("bx_b", "stopped")]))
    ));
    assert_eq!(app.panels.len(), 2);
    assert!(handle_mouse(&mut app, click, Some((160, 40))));
    assert_eq!(app.panels.len(), 1);
    assert!(crate::ssh::is_local(&app.panels[0].server));
    assert_eq!(app.boat.as_ref().unwrap().visible.len(), 0);
}

#[tokio::test]
async fn disk_shortcut_toggles_metrics_in_each_view_and_shift_opens_docker() {
    use multitop_agent::{proc::Usage, proc_disk::IoPressure, proto::Payload, render::Snapshot};

    let mut app = super::super::boot::boot_boat_app(Vec::new(), View::List);
    reconcile(&mut app, Ok(fleet(&[("bx_disk", "idle")])));
    let (tx, _rx) = mpsc::channel(1);
    let dims = (100, 24);
    let (_, dims_rx) = watch::channel(dims);
    let dims_rx = std::sync::Arc::new(dims_rx);
    let mut tasks = super::super::Tasks::new(app.panels.len());
    let mut press = |app: &mut App, key, modifiers| {
        super::super::handle_key(
            KeyEvent::new(KeyCode::Char(key), modifiers),
            app,
            dims,
            &dims_rx,
            &tx,
            &mut tasks,
        );
    };
    for panel in 0..app.panels.len() {
        assert!(app.apply(crate::app::Msg::Packet {
            panel,
            epoch: app.panels_epoch,
            gen: app.panels[panel].gen,
            dims,
            payload: Payload::Monitor(Snapshot {
                cpu_pct: 25.0,
                disk: Usage::new(100 << 30, 40 << 30),
                io_pressure: (panel > 0).then_some(IoPressure {
                    some_avg10: 75.5,
                    full_avg10: 12.0,
                }),
                ..Snapshot::default()
            }),
        }));
    }
    let mut terminal =
        ratatui::Terminal::new(ratatui::backend::TestBackend::new(dims.0, dims.1)).unwrap();
    let mut render = |app: &mut App| {
        let frame = terminal.draw(|f| crate::ui::draw(f, app)).unwrap();
        frame
            .buffer
            .content()
            .iter()
            .map(ratatui::buffer::Cell::symbol)
            .collect::<String>()
    };
    for (view, disk, existing) in [
        (View::List, "I/O 76%", "Disk space 40%"),
        (View::Stats, "I/O 76% (10s)", "Disk space 40%"),
        (View::Graphs, "I/O 76% (10s)", "Disk space 40%"),
    ] {
        assert_eq!(View::current(&app), Some(view));
        let text = render(&mut app);
        assert!(!text.contains(disk) && !text.contains(existing), "{view:?}");
        press(&mut app, 'd', KeyModifiers::NONE);
        let text = render(&mut app);
        assert!(text.contains(disk) && text.contains(existing), "{view:?}");
        assert_eq!(text.matches("Disk space 40%").count(), 1, "{view:?}");
        if view == View::Stats {
            assert!(text.contains(|c: char| ('⠁'..='⣿').contains(&c)));
        }
        press(&mut app, 'd', KeyModifiers::NONE);
        assert_eq!(View::current(&app), Some(view));
        assert!(!render(&mut app).contains(disk), "{view:?}");
        press(
            &mut app,
            if view == View::List { 's' } else { 'g' },
            KeyModifiers::NONE,
        );
    }
    press(&mut app, 'l', KeyModifiers::NONE);
    press(&mut app, 'D', KeyModifiers::SHIFT);
    assert!(app.in_docker());
    assert!(!app.boat.as_ref().unwrap().list_open);
}

#[test]
fn clear_keys_handle_current_and_future_stops_and_allow_resumes() {
    let mut app = super::super::boot::boot_boat_app(Vec::new(), View::Graphs);
    let (tx, _) = mpsc::channel(1);
    let (_, dims) = tokio::sync::watch::channel((120, 40));
    let dims = std::sync::Arc::new(dims);
    let mut tasks = super::super::Tasks::new(1);
    let mut press = |app: &mut App, key| {
        super::super::handle_key(
            KeyEvent::new(KeyCode::Char(key), KeyModifiers::NONE),
            app,
            (120, 40),
            &dims,
            &tx,
            &mut tasks,
        );
    };
    let rows = |app: &App| {
        app.boat
            .as_ref()
            .unwrap()
            .list_rows()
            .map(|b| b.id.clone())
            .collect::<Vec<_>>()
    };
    let initial = [("bx_a", "stopped"), ("bx_b", "idle"), ("bx_c", "pending")];
    reconcile(&mut app, Ok(fleet(&initial)));
    press(&mut app, 'l');
    assert!(app.boat.as_ref().unwrap().list_open);
    assert_eq!(rows(&app), ["bx_b", "bx_c", "bx_a"]);

    press(&mut app, 'c');
    assert!(!app.boat.as_ref().unwrap().auto_clear);
    reconcile(&mut app, Ok(fleet(&initial)));
    assert_eq!(rows(&app), ["bx_b", "bx_c"]);

    let newer = [
        ("bx_a", "stopped"),
        ("bx_b", "stopped"),
        ("bx_c", "pending"),
    ];
    reconcile(&mut app, Ok(fleet(&newer)));
    assert_eq!(rows(&app), ["bx_c", "bx_b"]);
    press(&mut app, 'C');
    assert!(app.boat.as_ref().unwrap().auto_clear);
    assert_eq!(rows(&app), ["bx_c"]);
    assert_eq!(app.panels.len(), 1);
    reconcile(
        &mut app,
        Ok(fleet(&[("bx_a", "idle"), ("bx_d", "stopped")])),
    );
    assert_eq!(rows(&app), ["bx_a"]);
    press(&mut app, 'C');
    reconcile(
        &mut app,
        Ok(fleet(&[("bx_a", "stopped"), ("bx_d", "stopped")])),
    );
    assert_eq!(rows(&app), ["bx_a"]);
    press(&mut app, 'G');
    assert!(!app.boat.as_ref().unwrap().list_open);
    assert_eq!(app.panels[0].mode, Mode::Graphs);
}
