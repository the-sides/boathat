//! A one-shot group action, using the same process attribution as the monitor.

use std::collections::HashSet;
use std::io::{self, Read, Write};

use crate::proc::{self, ProcSampler};
use crate::proc_tag::{self, GroupKind, Tagger};

pub const COMMAND: &str = "terminate-groups";

/// Exact raw group keys sent by the client for one displayed group.
pub type Groups = Vec<(u8, String)>;

pub(crate) fn run(input: impl Read, mut output: impl Write) -> io::Result<()> {
    let limit = u64::from(u16::MAX);
    let mut bytes = Vec::new();
    input.take(limit + 1).read_to_end(&mut bytes)?;
    let groups = serde_json::from_slice::<Groups>(&bytes)?;
    if groups.is_empty() || bytes.len() > usize::from(u16::MAX) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid process group request",
        ));
    }
    let targets = groups
        .iter()
        .map(|(kind, key)| {
            GroupKind::try_from(*kind)
                .map(|kind| (kind, key.as_str()))
                .map_err(|_| {
                    io::Error::new(io::ErrorKind::InvalidInput, "unknown process group kind")
                })
        })
        .collect::<io::Result<HashSet<_>>>()?;
    let mut sampler = ProcSampler::new();
    sampler.scan();
    let mut tags = Tagger::default();
    tags.set_enabled(true);

    // Build the whole list before signalling. Killing a parent can change
    // how its surviving children would be attributed.
    let protected = proc_tag::ancestors(std::process::id());
    let mut matching = Vec::new();
    for process in &sampler.scanned {
        let pid = process.pid;
        if pid <= 1 || protected.contains(&pid) {
            continue;
        }
        if let Some(started) = proc::start_time(pid) {
            if tags.match_group(pid, &targets) {
                matching.push((pid, started));
            }
        }
    }
    let (mut terminated, mut skipped, mut failed) = (0, 0, 0);
    for (pid, started) in matching {
        match proc::kill_if_same_process(pid, started) {
            Ok(true) => terminated += 1,
            Ok(false) => skipped += 1,
            Err(_) => failed += 1,
        }
    }
    writeln!(
        output,
        "Kill group: {terminated} signalled, {skipped} exited or changed, {failed} failed"
    )
}
