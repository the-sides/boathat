//! The process table, with each T3 Code thread's processes under its name.
//!
//! Only when there is something to group by: a snapshot with no groups, or a
//! machine with no T3 Code catalog, lays out exactly the flat table there was
//! before, row for row.

use crate::t3::{Catalog, Named};
use multitop_agent::{
    proc::Proc,
    proc_tag::{ProcGroup, ProcGroups},
};

/// One row of the table.
pub(super) enum Entry<'a> {
    /// A thread or checkout, with the totals of every process in it.
    Group {
        named: Named,
        cpu: f64,
        mem: u64,
        procs: u32,
        sources: Vec<&'a ProcGroup>,
        /// Whether its processes follow it. They do not until asked for: the
        /// question the table answers first is which thread, not which pid.
        expanded: bool,
    },
    Proc {
        proc: &'a Proc,
        /// Drawn under the group above it.
        member: bool,
    },
}

struct Group<'a> {
    named: Named,
    cpu: f64,
    mem: u64,
    procs: u32,
    members: Vec<&'a Proc>,
    sources: Vec<&'a ProcGroup>,
}

/// Whether the agent sorted this table by memory: its rows fall in memory
/// and do not fall in CPU.
fn by_memory(procs: &[Proc]) -> bool {
    let falls = |key: fn(&Proc) -> f64| procs.windows(2).all(|w| key(&w[0]) >= key(&w[1]));
    !falls(|p| p.cpu) && falls(|p| multitop_agent::conv::unsigned(p.mem))
}

/// The table's rows, top to bottom: each group, busiest first, followed by
/// its processes when `expanded` says so for its identity, with ungrouped
/// processes placed among the groups by the same measure.
pub(super) fn entries<'a>(
    procs: &'a [Proc],
    proc_groups: &'a ProcGroups,
    catalog: Option<&Catalog>,
    expanded: impl Fn(&str) -> bool,
) -> Vec<Entry<'a>> {
    let flat = || {
        procs
            .iter()
            .map(|proc| Entry::Proc {
                proc,
                member: false,
            })
            .collect()
    };
    let Some(catalog) = catalog.filter(|_| !proc_groups.list.is_empty()) else {
        return flat();
    };
    // Several of the agent's groups can be one thread: its sub-agents, and
    // its processes found by checkout rather than by name.
    let mut groups: Vec<Group> = Vec::new();
    let mut slot_of = Vec::with_capacity(proc_groups.list.len());
    for group in &proc_groups.list {
        let named = catalog.name(group);
        let slot = groups
            .iter()
            .position(|g| g.named.identity == named.identity)
            .unwrap_or_else(|| {
                groups.push(Group {
                    named,
                    cpu: 0.0,
                    mem: 0,
                    procs: 0,
                    members: Vec::new(),
                    sources: Vec::new(),
                });
                groups.len() - 1
            });
        groups[slot].cpu += group.cpu;
        groups[slot].mem = groups[slot].mem.saturating_add(group.mem);
        groups[slot].procs = groups[slot].procs.saturating_add(group.procs);
        groups[slot].sources.push(group);
        slot_of.push(slot);
    }
    let mut loose = Vec::new();
    for (row, proc) in procs.iter().enumerate() {
        match proc_groups.of_row(row) {
            Some(group) => groups[slot_of[group]].members.push(proc),
            None => loose.push(proc),
        }
    }
    let by_mem = by_memory(procs);
    let weight = |cpu: f64, mem: u64| {
        if by_mem {
            multitop_agent::conv::unsigned(mem)
        } else {
            cpu
        }
    };
    groups.sort_by(|a, b| {
        weight(b.cpu, b.mem)
            .partial_cmp(&weight(a.cpu, a.mem))
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    let mut out = Vec::with_capacity(procs.len() + groups.len());
    let mut loose = loose.into_iter().peekable();
    for group in groups {
        while let Some(proc) =
            loose.next_if(|p| weight(p.cpu, p.mem) > weight(group.cpu, group.mem))
        {
            out.push(Entry::Proc {
                proc,
                member: false,
            });
        }
        let open = expanded(&group.named.identity);
        out.push(Entry::Group {
            named: group.named,
            cpu: group.cpu,
            mem: group.mem,
            procs: group.procs,
            sources: group.sources,
            expanded: open,
        });
        if open {
            out.extend(
                group
                    .members
                    .into_iter()
                    .map(|proc| Entry::Proc { proc, member: true }),
            );
        }
    }
    out.extend(loose.map(|proc| Entry::Proc {
        proc,
        member: false,
    }));
    out
}

#[cfg(test)]
#[path = "fleet_groups_tests.rs"]
mod tests;
