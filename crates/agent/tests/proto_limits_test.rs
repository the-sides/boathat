//! Wire-format LIMITS: what happens at the edges of the frame budget.
//!
//! Split from `proto_test.rs` (2026-09-07) because adding this case pushed that
//! file past the 500-line cap. Splitting rather than exempting is the house
//! rule, and the seam is real: everything here is about a frame that does not
//! fit, which is a different question from whether a frame round-trips.

// A test crate, said where clippy reads it: the restriction lints
// (`unwrap_used`, `expect_used`, `panic`) are policy for production code and
// exempt for test code (clippy.toml), and an integration test is test code
// through and through -- helpers included.
#![cfg(test)]

// Integration-test crate: helper fns outside #[test] are not covered by
// clippy.toml's test exemption, so the restriction lints are expected here.
use multitop_agent::proc::{Proc, Usage};
use multitop_agent::proto::{decode_packet, encode_packet, Payload};
use multitop_agent::render::{Snapshot, TempUnit};

/// The smallest snapshot that encodes, so the test below varies exactly one
/// thing: how many processes it carries.
fn snapshot_with(procs: Vec<Proc>) -> Snapshot {
    Snapshot {
        swap: None,
        groups: multitop_agent::proc_tag::ProcGroups::default(),
        io_pressure: Some(multitop_agent::proc_disk::IoPressure {
            some_avg10: 39.25,
            full_avg10: 19.5,
        }),
        cpu_mhz: Some(3600.0),
        proc_names: Vec::new(),
        host: "host".into(),
        agent_version: "9.9.9".into(),
        cpu_pct: 1.0,
        cores: vec![(0, 1.0, None)],
        temp_unit: TempUnit::C,
        mem: Usage::new(16 << 30, 4 << 30),
        disk: Usage::new(512 << 30, 100 << 30),
        rx_rate: 0.0,
        tx_rate: 0.0,
        procs,
    }
}

/// A snapshot far too large for one frame is DROPPED, not half-emitted.
///
/// Two caps guard `encode_snapshot` and only one is reachable: `MAX_PAYLOAD` is
/// `65_535` BYTES (~11 bytes per process, so a frame fills after roughly `5_000`),
/// while `num_procs` is a `u16` COUNT clamping at `65_535`. The byte cap always
/// bites first, which makes the count clamp unreachable — worth recording,
/// because `encode_snapshot` clamped `num_procs` and then iterated every
/// process anyway. The `.take()` it now carries is defence in depth, not a fix
/// for a live defect; a test written to demonstrate the desync failed at
/// `decode_packet`, which is how that was established.
///
/// Pinned here is what IS reachable, and had no test: the frame is truncated,
/// does not decode, and the stream stays framed for the next packet.
#[test]
fn a_snapshot_too_large_for_one_frame_is_dropped_and_leaves_the_stream_framed() {
    let many = (0..70_000u32)
        .map(|pid| Proc {
            pid,
            name: "p".into(),
            cpu: 0.0,
            mem: 1,
        })
        .collect();
    let oversized = encode_packet(&Payload::Monitor(snapshot_with(many)));
    assert!(
        decode_packet(&oversized).is_none(),
        "a truncated payload must not decode as if it were whole"
    );

    // The stream is still framed: an ordinary packet after it reads correctly.
    let ok = encode_packet(&Payload::Monitor(snapshot_with(Vec::new())));
    let Payload::Monitor(got) = decode_packet(&ok).expect("the next packet must decode") else {
        panic!("expected a Monitor payload");
    };
    multitop_testassert::assert_empty!(got.procs, "the following frame is intact");
}

#[test]
fn a_v6_monitor_packet_keeps_swap_and_has_no_io_pressure() {
    let mut snap = snapshot_with(Vec::new());
    snap.swap = Some(Usage::new(16 << 30, 4 << 30));
    let mut packet = encode_packet(&Payload::Monitor(snap.clone()));
    // Protocol 6 ended after swap, before the pressure tag and two f32s.
    packet.truncate(packet.len() - (1 + 2 * size_of::<f32>()));
    packet[4] = 6;
    let body_len = u16::try_from(packet.len() - multitop_agent::proto::HEADER_LEN).unwrap();
    packet[6..8].copy_from_slice(&body_len.to_le_bytes());

    let Payload::Monitor(got) = decode_packet(&packet).unwrap() else {
        panic!("wrong payload kind");
    };
    assert_eq!(got.swap, snap.swap);
    assert_eq!(got.disk, snap.disk);
    assert_eq!(got.io_pressure, None);
}

fn with_groups() -> Snapshot {
    use multitop_agent::proc_tag::{GroupKind, ProcGroup, ProcGroups, NO_GROUP};
    let mut snap = snapshot_with(vec![
        Proc {
            pid: 7,
            name: "tsc".into(),
            cpu: 117.0,
            mem: 1,
        },
        Proc {
            pid: 8,
            name: "launchd".into(),
            cpu: 0.0,
            mem: 1,
        },
    ]);
    snap.groups = ProcGroups {
        list: vec![ProcGroup {
            kind: GroupKind::Thread,
            key: "thread-1".into(),
            cpu: 117.0,
            mem: 1,
            procs: 1,
        }],
        rows: vec![0, NO_GROUP],
    };
    snap
}

fn monitor(packet: &[u8]) -> Snapshot {
    let Payload::Monitor(got) = decode_packet(packet).expect("the packet decodes") else {
        panic!("wrong payload kind");
    };
    got
}

/// Bytes of the groups trailer `with_groups` encodes: a count, one group
/// (kind, key, CPU, memory, processes), a row count and two rows.
const GROUPS_TRAILER: usize = 1 + (1 + 2 + 8 + 4 + 8 + 4) + 2 + 2;

#[test]
fn a_v7_monitor_packet_has_no_groups_and_a_v8_one_carries_them() {
    let snap = with_groups();
    let mut packet = encode_packet(&Payload::Monitor(snap.clone()));
    assert_eq!(monitor(&packet).groups, snap.groups);

    packet.truncate(packet.len() - GROUPS_TRAILER);
    packet[4] = 7;
    let body_len = u16::try_from(packet.len() - multitop_agent::proto::HEADER_LEN).unwrap();
    packet[6..8].copy_from_slice(&body_len.to_le_bytes());
    let got = monitor(&packet);
    multitop_testassert::assert_empty!(got.groups.list);
    assert_eq!(got.io_pressure, snap.io_pressure);
    assert_eq!(got.procs, snap.procs);
}

#[test]
fn groups_that_do_not_describe_the_rows_are_dropped_not_drawn() {
    // One row entry for two rows: some other table's, so no groups at all.
    let mut snap = with_groups();
    snap.groups.rows.pop();
    let got = monitor(&encode_packet(&Payload::Monitor(snap)));
    multitop_testassert::assert_empty!(got.groups.list);
    multitop_testassert::assert_empty!(got.groups.rows);
    assert_eq!(got.procs.len(), 2, "the snapshot itself is intact");

    // No groups: the rows are not sent either.
    let mut snap = with_groups();
    snap.groups.list.clear();
    let got = monitor(&encode_packet(&Payload::Monitor(snap)));
    multitop_testassert::assert_empty!(got.groups.rows);

    // A kind this build does not know is a packet it cannot read.
    let mut packet = encode_packet(&Payload::Monitor(with_groups()));
    let kind_at = packet.len() - GROUPS_TRAILER + 1;
    packet[kind_at] = 9;
    assert!(decode_packet(&packet).is_none());
}

#[test]
fn the_name_list_leaves_room_for_the_groups_after_it() {
    use multitop_agent::proc_tag::{GroupKind, ProcGroup};
    let mut snap = with_groups();
    // More names than a frame holds, and the most groups, each with a key
    // longer than the wire keeps.
    snap.proc_names = (0..8000)
        .map(|i| format!("process-name-{i:05}").as_str().into())
        .collect();
    snap.groups.list = (0..40)
        .map(|i| ProcGroup {
            kind: GroupKind::Dir,
            key: format!("/{i:02}/{}", "d".repeat(600)),
            cpu: 1.0,
            mem: 1,
            procs: 1,
        })
        .collect();
    let got = monitor(&encode_packet(&Payload::Monitor(snap.clone())));
    assert!(got.proc_names.len() < snap.proc_names.len());
    assert_eq!(got.groups.list.len(), 24, "the busiest groups, capped");
    assert_eq!(
        got.groups.list[23].key.len(),
        512,
        "a key is cut, not dropped"
    );
    assert!(got.groups.list[23].key.starts_with("/23/"));
    assert_eq!(got.groups.rows, snap.groups.rows);
}
