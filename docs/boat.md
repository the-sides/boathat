# boathat — Boat fleet dashboard

This fork adds automatic Boat discovery to the existing multitop SSH grid.

## Run

Install the Boat CLI and sign in with `boat login`. Build multitop using the
upstream build script so the executable includes its Linux collectors:

```sh
./build.sh --backend zigbuild
./boathat
```

The build needs Rust, Zig and cargo-zigbuild. The upstream build script also
supports Docker. No GitHub App, separate API key, or metrics service is needed.

`BOAT_CLI` can name a different Boat executable. Otherwise the integration uses
the standard Boat installation or `boat` on PATH. `BOAT_ORG` selects the Boat
organization scope, as for the regular CLI.

## SSH hosts

To monitor another machine alongside the local tile and Boat sandboxes, add a
`[[servers]]` entry in `~/.config/multitop/boat.toml` or pass `boathat --config <path>`.
Boathat reads this file at startup. The file is optional.

```toml
[[servers]]
host = "homebox"
user = "monitor"
name = "Home box"
```

The connection uses ordinary SSH and your existing SSH keys and settings.
`port` defaults to 22. Boathat uses the connection fields and display name for
monitoring. Press `Shift+d` for Docker stats if the SSH user can read
the Docker socket. Configured hosts stay in the grid and show up as SSH rows
in the list. Lease, size and cost apply to Boat sandboxes.

Press `Shift+F` for system info. The Fetch view stays open as boats join or
leave. Press `f` to toggle fire behind the dashboard. Boathat remembers
the setting separately for regular mode and Timmy mode. Fire starts off
in regular mode and on in Timmy mode. Turning it off in Timmy mode keeps
it off until you turn it on again.

The flames appear above four running boats and grow with the fleet. Fire animates
at 16 frames per second using ordinary terminal colors. Letters and numbers
use the average flame color in each cell, with the text color adjusted for
readability. No terminal graphics protocol is required. With `NO_COLOR` set
to a nonempty value or `TERM=dumb`, the dashboard leaves fire off.

## Fleet and lifecycle

- Discovery reads `boat list --all --json` every 15 seconds after the preceding
  request completes. Discovery has a 12-second timeout and never overlaps itself.
- Boats already stopped at launch are collapsed in the graph and stats grids
  and shown at the bottom of the fleet list.
- New and resumed boats inherit the current fleet stats or graph view, including
  the graph zoom. Existing graph history stays intact when the fleet changes.
- Running boats automatically appear. A visible boat that stops keeps its tile
  with a centered ASCII `DEAD` banner that scales to fit without distortion until you click it. If it resumes, its tile
  reconnects automatically.
- Click a stopped tile to dismiss it for the session. Press `c` to dismiss all
  stopped boxes from the list and grid. Press `C` to enable or disable automatic
  dismissal. In the regular view it starts off each session. Enabling it clears
  current stopped boxes. A later resume makes a dismissed boat visible again. Deleted boats
  disappear on the next discovery.
- Sandbox IDs identify boats across name and address changes. Connections use
  `boat ssh <id>` so Boat handles SSH key authorization and current destinations.
- **HIGH SCORE** pops up when discovery finds more boats running at once than
  ever observed on this machine. It counts running, ready and idle boats in
  the full fleet. The record survives restarts in `boat-high-score` beside your
  Boat config. Click **Dismiss** or press `Esc` or `Enter` to close the popup.
- The dashboard never creates, resumes, stops or deletes boats automatically.
- Failed discovery keeps the previous fleet and displays a stale-inventory note.
  An incomplete paginated response is refused instead of silently losing boats.

## Metrics

The existing collector streams CPU, RAM, root disk usage, network throughput and
top processes over persistent SSH sessions. Discovery polling is separate from
metric sampling. Multitop copies its collector executable to each running boat
on first connection; it does not install a background service.

A permanent **This Mac** tile shows this machine's CPU, memory, disk, network,
processes and swap, using the native collector directly without SSH. It stays
visible when no boats are running. The fleet CPU footer counts boats only.

The full stats tile uses btop's Matcha Dark Sea palette, with a full-width CPU
graph and core readings above side-by-side memory and process panels. The
memory panel charts RAM and swap. The network and disk panels report traffic
and root disk usage. The grid adds columns as space allows. Short panes use
compact metric rows and give the remaining space to processes. Metric views never
scroll: CPU and memory graphs resize to each tile, including after a resize or
fleet change. Only process lists scroll; wheel/down moves further down the list,
and Home/End select its beginning/end. Titles show the reported **SIZE** (`default`, `large`, `xlarge`, etc.) and
**SWAP used/total**. Missing size metadata is marked `unknown`. On Linux, total is configured swap
capacity. On macOS, it is the currently allocated swap space, which can grow;
it is not a hard maximum. Unavailable readings are marked explicitly.

### Processes by T3 Code thread

When any monitored host runs T3 Code, the process panel groups processes under
the T3 Code thread that started them. Each thread is one row: its title, the number
of processes in it (`+ ×14`), and their combined memory and CPU. Threads and
ungrouped processes are ordered together by the same measure as the flat
table, so the thread using the most CPU is at the top. A thread's sub-agents
count toward the thread.

Click the count in the **Pid** column to show the thread's processes under it
(`- ×14`), and again to hide them. Groups start collapsed, and what is expanded
lasts for the session. Each group includes up to 16 of its own busiest
processes plus any of its processes already in the host's top rows. The count
and totals cover every process in the group.

Hover over a process table to refresh its rows every six seconds. Move the
pointer outside the table to return to the usual refresh rate. The rest of
the dashboard continues to update while you hover.

Click a thread's underlined title to open it in its owning T3 Code environment.
For remote threads, the T3 Code app needs access to that environment.
Right-click a group row to ask to kill all its processes on that host.
Click **Kill** or **Cancel** in the centered dialog. You can also press `K`
or `Esc`. The host checks current membership
when you confirm, including processes outside the visible rows.

How a process is matched to a thread:

- T3 Code sets `T3CODE_THREAD_ID` on everything a thread starts, and children
  inherit it. This is exact. macOS hides the environment of Apple's own
  programs (`sh`, `zsh`, `git`), so those take the thread of their parent.
- A process without it, such as one started over SSH or by launchd, is grouped
  by the git checkout it works in. If that checkout is a thread's worktree, or a
  copy of one synced to another machine under the worktree's short name, it is
  shown as that thread. Otherwise the row is named after the directory and is
  not a link.

Boathat reads each monitored host's thread titles and environment ID every 20
seconds with that host's `sqlite3`, in read-only mode. For remote hosts it uses
the existing SSH connection and account. The database is under that account's
`~/.t3/userdata/statev2.sqlite`, or under `T3CODE_HOME` when set in the SSH session.
If no monitored host has a readable catalog, the process panel shows the flat
list. Tagged processes can use a catalog from another host when it is the only
match for their thread ID.

A process a thread started that has since been adopted by launchd or init, such
as Docker Desktop, is a daemon and no longer counts toward that thread. It and
its children are grouped by checkout like any other untagged process.

**Cpu%** in the process panel is a share of the whole machine, on the same
scale as the CPU panel: on a ten-core host, a process using one full core
shows 10.0. A thread's row is the sum of its processes on that scale.

Per-process CPU on macOS was about 42 times too low on Apple silicon before
this change, because the kernel's CPU-time units were read as nanoseconds.

Press `m` to show or hide host memory and swap across stats, graphs, the fleet
list, and Fetch. `Shift+t` cycles themes. In the stats grid, use `:text #RRGGBB` to set
the text color and `:text default` to restore Matcha Dark Sea's text color.
In regular Stats, `1` toggles CPU, `2` toggles memory and swap, `3` toggles network,
and `4` toggles processes. Boathat remembers panel visibility between launches.

Press `t` to toggle Timmy mode. Every host tile shows CPU, memory and swap bars
and a short status line. Busy hosts show the reason, such as I/O wait or
sustained high CPU. Low disk space gets its own alert. If a tile has room, it
shows another reason and a short trend for the main signal. The grid fits host
tiles first so trends use only the space already available. Timmy mode defaults
to automatically dismissing stopped boats. Press `C` to change that preference.
Boathat remembers Timmy mode and its `C` setting between launches.

Disk metrics start hidden. Press `d` to show or hide them in List, Graphs,
and Stats. Boathat remembers this choice too. Linux I/O
pressure is the 10-second average share of time with tasks stalled on I/O.
List shows the latest reading, and Graphs and Stats plot its history. Hosts
without I/O pressure, such as macOS, show root filesystem utilization as
**Disk space**. That percentage includes reserved space.

On first launch, Boathat opens in graph view. Later launches restore the
last List, Graphs or Stats view. Graph dots
change color with height, from the theme's healthy color through its primary
color to a pale crest. Missing history stays blank. Zoom groups samples by
peak so short CPU spikes remain visible.

The footer shows overall fleet CPU, weighted by the reporting machines'
core counts. For example, two cores at 100% and six idle cores report 25%.
Samples older than 15 seconds are excluded. The reporting count makes missing
coverage explicit; unavailable boats are not counted as zero CPU.

Use `l` to toggle the fleet list. **This Mac · Local** stays above the heavy
divider with its own CPU, memory and swap readings. Scroll the boats below it
with the mouse wheel, arrow keys, or Page Up and Page Down.

Each boat shows its state, time left on its lease, size, name, CPU and memory.
Sizes are abbreviated as S, D, L and XL. Memory uses compact binary units
such as `6.0G/16.0G`.
For running boats, **Run time** and **Compute $** show cumulative machine time
and compute cost from `boat usage`, including any previous runs of the same
sandbox. Usage refreshes once per minute while the list is open. Stopped boats
and unavailable readings show a dash. Long names wrap.

Use `G` for graphs, `s` for stats, `z` or Enter to focus a tile, `Esc` to go
back, `/` to filter by name, host or Boat ID, and `q` to quit.
In Stats, Boat tiles default to full stats. Press `b` to switch between full
stats and compact CPU and memory graphs. Boathat restores your last choice
on launch. Compact tiles wrap beneath the hardware panels, which
fill the space above. When the terminal reports pixel dimensions, tiles are
up to 140 pixels tall and at least 600 pixels wide where space permits.
Otherwise the layout uses seven rows and a 60-column minimum.

## Scope

Boat mode is the interactive dashboard. It has its own SSH host file and is
separate from the standalone host dashboard, headless server and Ops poller.
Selection, themes and graph history stay in the current session.
Boat billing and snapshot metrics are not collected by the SSH system monitor.
