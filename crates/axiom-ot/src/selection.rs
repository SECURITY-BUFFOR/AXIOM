use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{MapPos, OtError};

/// One selection range (CodeMirror's `SelectionRange`, JSON `{anchor, head}`). The anchor is
/// the fixed end, the head the end that moves; they are equal for a cursor.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SelectionRange {
    /// Fixed end of the range.
    pub anchor: usize,
    /// Moving end of the range.
    pub head: usize,
}

/// A selection of one or more ranges with a main range (CodeMirror's `EditorSelection`, JSON
/// `{ranges, main}`). Construct it with [`Selection::new`] to get the same normalisation as
/// `EditorSelection.create`.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Selection {
    /// The ranges, sorted by start, not overlapping.
    pub ranges: Vec<SelectionRange>,
    /// Index of the main range in `ranges`.
    pub main: usize,
}

impl Selection {
    /// True when no range ends behind a document of this length.
    pub fn fits(&self, len: usize) -> bool {
        self.ranges.iter().all(|r| r.to() <= len)
    }
}

impl SelectionRange {
    /// A range from `anchor` to `head`.
    pub fn new(anchor: usize, head: usize) -> Self {
        SelectionRange { anchor, head }
    }

    /// A cursor (empty range) at `pos`.
    pub fn cursor(pos: usize) -> Self {
        SelectionRange {
            anchor: pos,
            head: pos,
        }
    }

    /// The lower end.
    pub fn from(&self) -> usize {
        self.anchor.min(self.head)
    }

    /// The upper end.
    pub fn to(&self) -> usize {
        self.anchor.max(self.head)
    }

    /// True for a cursor.
    pub fn is_empty(&self) -> bool {
        self.anchor == self.head
    }

    /// Maps the range through a change. A cursor maps with `assoc`; a non-empty range keeps
    /// insertions at its edges outside (its start maps forward, its end backward), and keeps its
    /// direction.
    ///
    /// When both ends fall inside one replaced range, the mapped start can end up after the
    /// mapped end; the anchor/head pair then shows the swapped ends, as in the library.
    pub fn map(&self, changes: &impl MapPos, assoc: i32) -> Result<SelectionRange, OtError> {
        Ok(Span::map(self, changes, assoc)?.range)
    }
}

/// A range plus its `from`/`to` as the library tracks them after mapping (`from` may exceed
/// `to`); used for normalisation.
#[derive(Clone, Copy)]
struct Span {
    range: SelectionRange,
    from: usize,
    to: usize,
}

impl Span {
    fn of(range: SelectionRange) -> Span {
        Span {
            range,
            from: range.from(),
            to: range.to(),
        }
    }

    fn map(r: &SelectionRange, changes: &impl MapPos, assoc: i32) -> Result<Span, OtError> {
        if r.is_empty() {
            let pos = changes.map_pos(r.anchor, assoc)?;
            return Ok(Span::of(SelectionRange::cursor(pos)));
        }
        let from = changes.map_pos(r.from(), 1)?;
        let to = changes.map_pos(r.to(), -1)?;
        let range = if r.anchor <= r.head {
            SelectionRange::new(from, to)
        } else {
            SelectionRange::new(to, from)
        };
        Ok(Span { range, from, to })
    }

    fn is_empty(&self) -> bool {
        self.from == self.to
    }
}

/// `EditorSelection.create` normalisation: when some range starts before the end of the
/// previous one (a cursor: at or before it), ranges are sorted by start and overlapping ones
/// merged; otherwise they are kept as they are.
fn normalise(spans: Vec<Span>, main: usize) -> Selection {
    let needs = spans.windows(2).any(|w| {
        let (prev, cur) = (&w[0], &w[1]);
        if cur.is_empty() {
            cur.from <= prev.to
        } else {
            cur.from < prev.to
        }
    });
    if !needs {
        return Selection {
            ranges: spans.iter().map(|s| s.range).collect(),
            main,
        };
    }
    let mut order: Vec<usize> = (0..spans.len()).collect();
    order.sort_by_key(|&i| spans[i].from);
    let mut out: Vec<Span> = Vec::with_capacity(spans.len());
    let mut new_main = 0;
    for i in order {
        let cur = spans[i];
        let merge = out.last().is_some_and(|prev| {
            if cur.is_empty() {
                cur.from <= prev.to
            } else {
                cur.from < prev.to
            }
        });
        if merge {
            let prev = out.last_mut().expect("checked");
            let from = prev.from.min(cur.from);
            let to = prev.to.max(cur.to);
            let range = if cur.range.head < cur.range.anchor {
                SelectionRange::new(to, from)
            } else {
                SelectionRange::new(from, to)
            };
            *prev = Span { range, from, to };
        } else {
            out.push(cur);
        }
        if i == main {
            new_main = out.len() - 1;
        }
    }
    Selection {
        ranges: out.iter().map(|s| s.range).collect(),
        main: new_main,
    }
}

impl Selection {
    /// Builds a normalised selection like `EditorSelection.create`: if ranges overlap or are
    /// out of order they are sorted by start and overlapping ones merged (a cursor also merges
    /// into a range that ends at it), with `main` adjusted. `main` must index `ranges`, which
    /// must not be empty.
    pub fn new(ranges: Vec<SelectionRange>, main: usize) -> Result<Selection, OtError> {
        if ranges.is_empty() || main >= ranges.len() {
            return Err(OtError::InvalidSelection);
        }
        Ok(normalise(ranges.into_iter().map(Span::of).collect(), main))
    }

    /// A selection with a single cursor.
    pub fn cursor(pos: usize) -> Selection {
        Selection {
            ranges: vec![SelectionRange::cursor(pos)],
            main: 0,
        }
    }

    /// Parses `EditorSelection.toJSON()` output. Like `EditorSelection.fromJSON` it keeps the
    /// ranges as given (use [`Selection::new`] to normalise), but checks that there is at least
    /// one range and that `main` is valid.
    pub fn from_json(json: &Value) -> Result<Selection, OtError> {
        let raw: Selection = serde_json::from_value(json.clone())
            .map_err(|e| OtError::InvalidJson(format!("selection: {e}")))?;
        if raw.ranges.is_empty() || raw.main >= raw.ranges.len() {
            return Err(OtError::InvalidSelection);
        }
        Ok(raw)
    }

    /// The JSON form of `EditorSelection.toJSON()`.
    pub fn to_json(&self) -> Value {
        serde_json::to_value(self).expect("selection serialises")
    }

    /// The main range.
    pub fn main_range(&self) -> SelectionRange {
        self.ranges[self.main]
    }

    /// Maps every range through a change (see [`SelectionRange::map`]) and normalises the
    /// result like `EditorSelection.map`.
    pub fn map(&self, changes: &impl MapPos, assoc: i32) -> Result<Selection, OtError> {
        let spans = self
            .ranges
            .iter()
            .map(|r| Span::map(r, changes, assoc))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(normalise(spans, self.main))
    }
}
