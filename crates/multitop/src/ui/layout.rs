use ratatui::layout::{Constraint, Layout, Rect, Size};

//  Layout and drawing.

/// Rows reserved at the bottom for the key hints.
pub const KEYBAR_H: u16 = 1;
/// One blank column either side of a panel's contents.
pub const SIDE_MARGIN: u16 = 1;

/// Minimum panel width the agent is asked to render into. Below this the
/// layout stops being readable anyway, and a too-small width makes the
/// agent's own column arithmetic degenerate.
pub const MIN_AGENT_COLS: u16 = 40;
pub const MIN_AGENT_ROWS: u16 = 4;

/// Interior needed by the full dashboard, shared with its renderer. A grid
/// candidate must also leave room for the outer tile's two border cells.
pub(super) const FULL_METRIC_WIDTH: u16 = 62;
pub(super) const FULL_METRIC_HEIGHT: u16 = 20;
const TILE_BORDER: u16 = 2;
const PREFERRED_TILE_WIDTH: u32 = 96;
const PREFERRED_TILE_HEIGHT: u32 = 26;
const TIM_TILE_WIDTH: u16 = 32;
// Borders, three meters, and the status. Secondary details and the trend use
// extra rows within the tile, so they never influence how many tiles fit.
const TIM_TILE_HEIGHT: u16 = 6;
const TIM_PREFERRED_WIDTH: u32 = 60;

fn grid_columns(body: Rect, panels: usize, tim: bool) -> usize {
    let (min_width, full_width, full_height, preferred_width, preferred_height) = if tim {
        (
            TIM_TILE_WIDTH,
            TIM_TILE_WIDTH,
            TIM_TILE_HEIGHT,
            TIM_PREFERRED_WIDTH,
            u32::from(TIM_TILE_HEIGHT),
        )
    } else {
        (
            MIN_AGENT_COLS,
            FULL_METRIC_WIDTH + TILE_BORDER,
            FULL_METRIC_HEIGHT + TILE_BORDER,
            PREFERRED_TILE_WIDTH,
            PREFERRED_TILE_HEIGHT,
        )
    };
    let limit = panels.min(usize::from(body.width / min_width).max(1));
    (1..=limit)
        .max_by_key(|&cols| {
            let rows = panels.div_ceil(cols);
            let width = body.width / u16::try_from(cols).unwrap_or(u16::MAX);
            let height = body.height / u16::try_from(rows).unwrap_or(u16::MAX);
            let full = width >= full_width && height >= full_height;
            // Maximise the smaller dimension relative to a readable dashboard.
            // Prefer full tiles whenever possible, then a balanced shape rather
            // than either very wide strips or narrow towers.
            let scale =
                (u32::from(width) * preferred_height).min(u32::from(height) * preferred_width);
            (
                full,
                scale,
                std::cmp::Reverse(rows * cols - panels),
                std::cmp::Reverse(cols),
            )
        })
        .unwrap_or(1)
}

/// Split the screen into one region per panel plus the key bar.
#[must_use]
pub fn regions(area: Rect, panels: usize) -> (Vec<Rect>, Rect) {
    let [body, keybar] = body_and_keybar(area);
    (host_grid(body, panels, false), keybar)
}

fn body_and_keybar(area: Rect) -> [Rect; 2] {
    Layout::vertical([Constraint::Min(0), Constraint::Length(KEYBAR_H)]).areas(area)
}

fn host_grid(body: Rect, panels: usize, tim: bool) -> Vec<Rect> {
    if panels == 0 {
        return Vec::new();
    }
    tile_grid(body, panels, grid_columns(body, panels, tim), true)
}

fn tile_grid(body: Rect, panels: usize, columns: usize, stretch_last_row: bool) -> Vec<Rect> {
    let rows = panels.div_ceil(columns);
    let grid_rows: u32 = u32::try_from(rows).unwrap_or(u32::MAX);
    let v_chunks = Layout::vertical(vec![Constraint::Ratio(1, grid_rows); rows]).split(body);
    let mut rects = Vec::with_capacity(panels);
    for (r_idx, row_rect) in v_chunks.iter().enumerate() {
        let row_count = (panels - r_idx * columns).min(columns);
        let slots = if stretch_last_row { row_count } else { columns };
        let grid_cols = u32::try_from(slots).unwrap_or(u32::MAX);
        let h_chunks =
            Layout::horizontal(vec![Constraint::Ratio(1, grid_cols); slots]).split(*row_rect);
        rects.extend(h_chunks.iter().take(row_count).copied());
    }
    rects
}

pub fn panel_regions(app: &crate::app::App, area: Rect, shown: &[usize]) -> (Vec<Rect>, Rect) {
    if app
        .boat
        .as_ref()
        .is_some_and(|state| state.showing_tim_stats(app))
    {
        let [body, keybar] = body_and_keybar(area);
        return (host_grid(body, shown.len(), true), keybar);
    }
    let Some(state) = app
        .boat
        .as_ref()
        .filter(|state| state.display.compact_boats)
    else {
        return regions(area, shown.len());
    };
    let (boats, hosts): (Vec<_>, Vec<_>) =
        (0..shown.len()).partition(|&slot| state.is_compact_boat(app, &app.panels[shown[slot]]));
    if boats.is_empty() {
        return regions(area, shown.len());
    }

    let [body, keybar] = body_and_keybar(area);
    let columns = usize::from((body.width / state.compact_tile.min_columns).max(1));
    let rows = boats.len().div_ceil(columns);
    let boat_height = rows.saturating_mul(usize::from(state.compact_tile.max_rows));
    // Crowded fleets can shrink their rows while leaving room for hardware stats.
    let host_min = if hosts.is_empty() {
        0
    } else {
        (FULL_METRIC_HEIGHT + TILE_BORDER).min(body.height / 2)
    };
    let boat_height = body
        .height
        .saturating_sub(host_min)
        .min(u16::try_from(boat_height).unwrap_or(u16::MAX));
    let host_height = if hosts.is_empty() {
        0
    } else {
        body.height - boat_height
    };
    let (host_area, remaining) = super::meters::split_y(body, host_height);
    let (boat_area, _) = super::meters::split_y(remaining, boat_height);
    let mut rects = vec![Rect::ZERO; shown.len()];
    for (slot, rect) in
        hosts
            .into_iter()
            .zip(host_grid(host_area, shown.len() - boats.len(), false))
    {
        rects[slot] = rect;
    }
    let boat_grid = tile_grid(boat_area, boats.len(), columns, false);
    for (slot, rect) in boats.into_iter().zip(boat_grid) {
        rects[slot] = rect;
    }
    (rects, keybar)
}

/// The panel size to tell the agent about, so its frames arrive pre-fitted.
///
/// Measured from `regions` rather than re-derived. This used to be a second
/// copy of the grid arithmetic -- its own `1 => (1, 1), 2 => (1, 2), n => (2,
/// n/2)` table beside the one above -- and two copies of a layout are two
/// layouts that agree until one of them is edited.
///
/// The *smallest* pane, not the first: an uneven split gives one pane a row or
/// a column more than another, and a frame rendered for the larger one is
/// clipped in the smaller. Rendering to the smallest is the size every pane can
/// hold.
#[must_use]
pub fn agent_dims(size: Size, panels: usize) -> (u16, u16) {
    let (grid, _) = regions(Rect::new(0, 0, size.width, size.height), panels);
    let cols = grid
        .iter()
        .map(|p| p.width.saturating_sub(SIDE_MARGIN * 2))
        .min()
        .unwrap_or(0)
        .max(MIN_AGENT_COLS);
    let rows = grid
        .iter()
        .map(|p| p.height)
        .min()
        .unwrap_or(0)
        .max(MIN_AGENT_ROWS);
    (cols, rows)
}

#[cfg(test)]
mod agent_dims_tests {
    use super::*;
    use ratatui::layout::Size;

    fn size(w: u16, h: u16) -> Size {
        Size {
            width: w,
            height: h,
        }
    }

    /// The property a run depends on, and the reason it is a test rather than a
    /// comment: the size a remote child is told its pty has must be the size of
    /// the pane its output is drawn into, for **every** panel count.
    ///
    /// This is the multi-panel answer, pinned. It was a live question -- with
    /// four hosts in a 2x2 grid on a 200-column terminal, is the upgrade told
    /// 198 columns (the screen) or 98 (its own pane)? -- and the answer is the
    /// pane, because `agent_dims` and `ui::draw` both measure `regions()` and
    /// there is no second copy of the grid arithmetic to disagree with.
    #[test]
    fn the_published_size_is_the_pane_a_run_is_drawn_into() {
        for panels in 1..=9usize {
            let term = size(200, 40);
            let (cols, rows) = agent_dims(term, panels);
            let (grid, _) = regions(Rect::new(0, 0, term.width, term.height), panels);
            for pane in &grid {
                let drawable = pane.width.saturating_sub(SIDE_MARGIN * 2);
                assert!(
                    cols <= drawable,
                    "{panels} panels: told {cols} columns for a pane {drawable} wide"
                );
                assert!(
                    rows <= pane.height,
                    "{panels} panels: told {rows} rows for a pane {} tall",
                    pane.height
                );
            }
        }
    }

    /// And for a single panel -- the case almost every upgrade runs in -- it is
    /// exactly the pane, not a rounded-down or padded approximation of it.
    #[test]
    fn a_single_panel_is_told_its_own_width() {
        assert_eq!(agent_dims(size(200, 40), 1), (198, 39));
        assert_eq!(agent_dims(size(80, 24), 1), (78, 23));
    }

    /// The floor is the render floor, and it is why a very narrow terminal
    /// cannot shrink the geometry further: below it the agent's own column
    /// arithmetic degenerates, so the pane clips rather than the child being
    /// asked for a window nothing can honour.
    #[test]
    fn a_terminal_too_narrow_to_honour_still_gets_the_render_floor() {
        // 20 columns wide: 18 drawable, floored to 40. The height is the pane's
        // own, because a 9-row pane is above the floor.
        assert_eq!(agent_dims(size(20, 10), 1), (MIN_AGENT_COLS, 9));
    }

    /// Columns are always equal across a row; heights can differ by one when the
    /// split lands oddly. `agent_dims` takes the minimum on purpose -- a frame
    /// rendered for the taller pane is clipped in the shorter one.
    #[test]
    fn the_smaller_pane_governs() {
        for h in 12..40u16 {
            let (grid, _) = regions(Rect::new(0, 0, 200, h), 2);
            let shortest = grid.iter().map(|p| p.height).min().unwrap_or(0);
            assert!(
                agent_dims(size(200, h), 2).1 <= shortest,
                "height {h}: published more rows than the shortest pane has"
            );
        }
    }

    /// The floor is a floor, and past it the published size stops describing
    /// the pane. Stated because the test above would otherwise read as a
    /// universal claim, and it is not one.
    ///
    /// A four-row terminal has three body rows. Even a single horizontal row
    /// of tiles is shorter than the four rows the agent needs to render. The
    /// published size is then the floor rather than the available space.
    #[test]
    fn the_floor_can_exceed_a_pane_that_is_tiny() {
        let (grid, _) = regions(Rect::new(0, 0, 80, 4), 2);
        let shortest = grid.iter().map(|p| p.height).min().unwrap_or(0);
        assert_eq!(
            shortest, 3,
            "the premise: three body rows cannot fit the four-row floor"
        );
        assert_eq!(
            agent_dims(size(80, 4), 2).1,
            MIN_AGENT_ROWS,
            "and the published height is the floor, not the pane"
        );
    }
}
