//! Deterministic placement of pastures and sheep tiles on the canvas.
//!
//! Pastures follow the real workspace order from the snapshot; the foreman
//! pasture always comes first. Sheep fill each pasture row by row. Pastures
//! are packed onto shelves from left to right, wrapping when a row is full.
//! The same roster and width always give the same rectangles, so nothing
//! jumps between frames. Coordinates are in canvas space (before scrolling).

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use ratatui::layout::Rect;

use crate::sanitize;
use crate::tui::state::{DEFAULT_FOREMAN_NAME, Snapshot};

/// Columns of one tile: a two-column margin, the 8-column face and the fx
/// glyph column, then room for the status badge and the activity text.
pub const TILE_W: u16 = 18;
/// Rows of one tile: accessory and hop line, three art rows (the face takes
/// five rows in total), then the name, the status badge and the activity.
pub const TILE_H: u16 = 8;
/// Blank cells between pastures, both across a shelf and between shelves.
const GAP: u16 = 1;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pasture {
    pub label: String,
    pub rect: Rect,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tile {
    /// Index into `snapshot.bots`; `None` is the foreman (bento).
    pub bot: Option<usize>,
    /// Lowercase display name, cached so drawing never allocates.
    pub label: String,
    pub rect: Rect,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layout {
    pub width: u16,
    pub roster: u64,
    pub pastures: Vec<Pasture>,
    pub tiles: Vec<Tile>,
    pub content_height: u16,
}

/// Hash of everything that changes the placement: bot order and names,
/// workspace names and their members. Status and activity are not part of it,
/// so a status change never moves a sheep.
pub fn roster_hash(snapshot: &Snapshot) -> u64 {
    let mut hasher = DefaultHasher::new();
    snapshot.bots.len().hash(&mut hasher);
    for bot in &snapshot.bots {
        bot.id.hash(&mut hasher);
        bot.name.hash(&mut hasher);
    }
    for workspace in &snapshot.workspaces {
        workspace.name.hash(&mut hasher);
        workspace.bot_ids.hash(&mut hasher);
        for thread in &workspace.threads {
            thread.name.hash(&mut hasher);
            thread.bot_ids.hash(&mut hasher);
        }
    }
    hasher.finish()
}

impl Layout {
    /// Builds the placement for `width` columns of canvas.
    pub fn build(snapshot: &Snapshot, width: u16) -> Self {
        let width = width.max(1);
        let roster = roster_hash(snapshot);
        let plan = plan_pastures(snapshot);
        let avail_cols = (width.saturating_sub(2) / TILE_W).max(1);

        let mut pastures = Vec::with_capacity(plan.len());
        let mut tiles = Vec::with_capacity(snapshot.bots.len() + 1);
        let mut cursor_x: u16 = 0;
        let mut shelf_y: u16 = 0;
        let mut shelf_h: u16 = 0;
        let mut content_height: u16 = 0;

        for (label, members) in plan {
            let count = u16::try_from(members.len()).unwrap_or(u16::MAX);
            let cols = count.clamp(1, avail_cols);
            let rows = count.div_ceil(cols);
            let pasture_w = cols.saturating_mul(TILE_W).saturating_add(2);
            let pasture_h = rows.saturating_mul(TILE_H).saturating_add(2);

            if cursor_x > 0 && cursor_x.saturating_add(pasture_w) > width {
                shelf_y = shelf_y.saturating_add(shelf_h).saturating_add(GAP);
                cursor_x = 0;
                shelf_h = 0;
            }

            pastures.push(Pasture {
                label,
                rect: Rect::new(cursor_x, shelf_y, pasture_w, pasture_h),
            });
            for (index, member) in members.into_iter().enumerate() {
                let col = u16::try_from(index % usize::from(cols)).unwrap_or(0);
                let row = u16::try_from(index / usize::from(cols)).unwrap_or(u16::MAX);
                let x = cursor_x
                    .saturating_add(1)
                    .saturating_add(col.saturating_mul(TILE_W));
                let y = shelf_y
                    .saturating_add(1)
                    .saturating_add(row.saturating_mul(TILE_H));
                let label = match member {
                    Some(bot) => sanitize::text(&snapshot.bots[bot].name.to_lowercase()),
                    None => DEFAULT_FOREMAN_NAME.to_owned(),
                };
                tiles.push(Tile {
                    bot: member,
                    label,
                    rect: Rect::new(x, y, TILE_W, TILE_H),
                });
            }

            cursor_x = cursor_x.saturating_add(pasture_w).saturating_add(GAP);
            shelf_h = shelf_h.max(pasture_h);
            content_height = content_height.max(shelf_y.saturating_add(shelf_h));
        }

        Self {
            width,
            roster,
            pastures,
            tiles,
            content_height,
        }
    }

    /// `true` when this placement is still valid for the snapshot and width.
    pub fn matches(&self, snapshot: &Snapshot, width: u16) -> bool {
        self.width == width.max(1) && self.roster == roster_hash(snapshot)
    }
}

/// Pastures in presentation order: the foreman first, then each workspace
/// with at least one sheep, then sheep that belong to no workspace.
fn plan_pastures(snapshot: &Snapshot) -> Vec<(String, Vec<Option<usize>>)> {
    let mut plan: Vec<(String, Vec<Option<usize>>)> = vec![("foreman".to_owned(), vec![None])];
    let mut placed = vec![false; snapshot.bots.len()];
    for workspace in &snapshot.workspaces {
        let ws_name = sanitize::text(&workspace.name.to_lowercase());
        let use_thread_pastures = workspace.threads.len() > 1
            || workspace
                .threads
                .iter()
                .any(|thread| thread.name.to_lowercase() != "main");
        if use_thread_pastures {
            for thread in &workspace.threads {
                let mut members = Vec::new();
                for id in &thread.bot_ids {
                    let Some(index) = snapshot.bots.iter().position(|bot| bot.id == *id) else {
                        continue;
                    };
                    if placed[index] {
                        continue;
                    }
                    placed[index] = true;
                    members.push(Some(index));
                }
                if !members.is_empty() {
                    let thread_name = sanitize::text(&thread.name.to_lowercase());
                    let label = if thread_name.is_empty() {
                        ws_name.clone()
                    } else {
                        format!("{ws_name}#{thread_name}")
                    };
                    plan.push((label, members));
                }
            }
        }
        let mut members = Vec::new();
        for id in &workspace.bot_ids {
            let Some(index) = snapshot.bots.iter().position(|bot| bot.id == *id) else {
                continue;
            };
            if placed[index] {
                continue;
            }
            placed[index] = true;
            members.push(Some(index));
        }
        if !members.is_empty() {
            plan.push((ws_name, members));
        }
    }
    let loose: Vec<Option<usize>> = placed
        .iter()
        .enumerate()
        .filter(|(_, done)| !**done)
        .map(|(index, _)| Some(index))
        .collect();
    if !loose.is_empty() {
        plan.push(("unpastured".to_owned(), loose));
    }
    plan
}
