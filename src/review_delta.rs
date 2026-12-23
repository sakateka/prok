//! Compare only edited rows. Source coordinates identify current display rows,
//! never equality across revisions: moving a hunk must not recolor it.
use crate::{
    comments::{self, RowKind},
    git::Item,
    preview::MAX_ROWS,
    state,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use similar::{Algorithm, DiffTag, capture_diff_slices};
use std::{cell::OnceCell, collections::HashSet};

type Location = (Option<usize>, Option<usize>);
pub type Changes = HashSet<Location>;

#[derive(Debug, Serialize, Deserialize)]
pub struct Baseline {
    // The state map is already keyed by the destination path digest.
    old_path: String,
    sides: [Vec<u64>; 2],
    #[serde(skip)]
    changes: OnceCell<Changes>,
}

/// Separate sides so merging two replacement blocks doesn't reorder edits.
fn edits(item: &Item, mut visit: impl FnMut(usize, u64, Location)) {
    let Ok(patch) = std::str::from_utf8(&item.patch) else {
        return;
    };
    if patch.split_terminator('\n').nth(MAX_ROWS).is_some() {
        return;
    }
    for row in comments::rows(patch) {
        if let RowKind::Source { old, new, .. } = row.kind
            && (old.is_none() || new.is_none())
        {
            let hash = Sha256::digest(row.text.as_bytes());
            let fingerprint = u64::from_le_bytes(hash[..8].try_into().unwrap());
            visit(usize::from(new.is_some()), fingerprint, (old, new));
        }
    }
}

impl Baseline {
    pub fn capture(item: &Item) -> Option<Self> {
        let mut sides = [Vec::new(), Vec::new()];
        edits(item, |side, hash, _| sides[side].push(hash));
        sides.iter().any(|side| !side.is_empty()).then(|| Self {
            old_path: state::digest([&item.old_path]),
            sides,
            changes: OnceCell::new(),
        })
    }

    pub fn matches(&self, item: &Item) -> bool {
        self.old_path == state::digest([&item.old_path])
    }

    /// The capture is immutable. Compute once on first display, shared across
    /// file cycling, cached views, after-changes projections and theme switches.
    pub fn changes(&self, item: &Item) -> &Changes {
        self.changes.get_or_init(|| {
            let mut rows = [Vec::new(), Vec::new()];
            let mut locations = [Vec::new(), Vec::new()];
            edits(item, |side, hash, location| {
                rows[side].push(hash);
                locations[side].push(location);
            });
            let mut changes = Changes::new();
            for side in 0..2 {
                if rows[side].is_empty() || rows[side] == self.sides[side] {
                    continue;
                }
                // Anchor on uncommon lines. The row limit bounds input size;
                // a busy machine must not silently lose an entire comparison.
                for op in capture_diff_slices(Algorithm::Histogram, &self.sides[side], &rows[side])
                {
                    if matches!(op.tag(), DiffTag::Insert | DiffTag::Replace) {
                        changes.extend(&locations[side][op.new_range()]);
                    }
                }
            }
            changes
        })
    }
}
