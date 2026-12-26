//! Algorithms shared by [`ChangeSet`](crate::ChangeSet) (which carries inserted text) and
//! [`ChangeDesc`](crate::ChangeDesc) (which only carries inserted lengths).
//!
//! A change is a list of sections laid over the original document from left to right. Each
//! section covers `len` UTF-16 code units of the original document and is either unchanged
//! (`ins == None`) or replaced by `ins` (`Some`, possibly empty: a pure deletion; `len == 0`: a
//! pure insertion).

use crate::{MapMode, OtError};

/// Payload stored for inserted text: the text itself (UTF-16) or only its length.
pub(crate) trait Insert: Clone + Default {
    /// Length in UTF-16 code units.
    fn units(&self) -> usize;
    /// The code units `from..to`.
    fn slice(&self, from: usize, to: usize) -> Self;
    /// Appends `other`.
    fn append(&mut self, other: &Self);
}

impl Insert for usize {
    fn units(&self) -> usize {
        *self
    }
    fn slice(&self, from: usize, to: usize) -> Self {
        to - from
    }
    fn append(&mut self, other: &Self) {
        *self += *other;
    }
}

impl Insert for Vec<u16> {
    fn units(&self) -> usize {
        self.len()
    }
    fn slice(&self, from: usize, to: usize) -> Self {
        self[from..to].to_vec()
    }
    fn append(&mut self, other: &Self) {
        self.extend_from_slice(other);
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Section<T> {
    pub len: usize,
    pub ins: Option<T>,
}

impl<T: Insert> Section<T> {
    /// Length of this section in the changed document.
    pub fn new_len(&self) -> usize {
        match &self.ins {
            None => self.len,
            Some(t) => t.units(),
        }
    }

    fn is_pure_insertion(&self) -> bool {
        self.len == 0 && self.ins.is_some()
    }
}

pub(crate) fn old_len<T: Insert>(sections: &[Section<T>]) -> usize {
    sections.iter().map(|s| s.len).sum()
}

pub(crate) fn new_len<T: Insert>(sections: &[Section<T>]) -> usize {
    sections.iter().map(Section::new_len).sum()
}

/// CodeMirror's `empty`: at most one section, and that one unchanged. (An unnormalised set
/// such as `[2, 0, 2]` changes nothing but is not considered empty, as in the library.)
pub(crate) fn is_trivial<T>(sections: &[Section<T>]) -> bool {
    match sections {
        [] => true,
        [only] => only.ins.is_none(),
        _ => false,
    }
}

/// Collects output sections in canonical form.
///
/// Rules (observed from `@codemirror/state`): empty sections are dropped, adjacent unchanged
/// sections are merged, adjacent pure insertions are merged, adjacent pure deletions are merged.
/// Other adjacent changes stay separate (this matters for position mapping), except pieces that
/// the caller marks with the same non-zero `tag`, which belong to one logical change: they are
/// joined into the section the first of them created. If that first piece was merged into an
/// existing section by the rules above, the tag does not own it, and later pieces start a new
/// section (this reproduces the library's output exactly).
pub(crate) struct Builder<T> {
    out: Vec<Section<T>>,
    last_tag: usize,
}

impl<T: Insert> Builder<T> {
    pub fn new() -> Self {
        Builder {
            out: Vec::new(),
            last_tag: 0,
        }
    }

    pub fn keep(&mut self, len: usize) {
        if len == 0 {
            return;
        }
        self.last_tag = 0;
        match self.out.last_mut() {
            Some(last) if last.ins.is_none() => last.len += len,
            _ => self.out.push(Section { len, ins: None }),
        }
    }

    pub fn change(&mut self, len: usize, ins: T, tag: usize) {
        if len == 0 && ins.units() == 0 {
            return;
        }
        if let Some(last) = self.out.last_mut()
            && let Some(last_ins) = &mut last.ins
        {
            let same_change = tag != 0 && tag == self.last_tag;
            let both_insertions = last.len == 0 && len == 0;
            let both_deletions = last_ins.units() == 0 && ins.units() == 0;
            if same_change || both_insertions || both_deletions {
                // Merging by the insertion/deletion rules does not hand the section to `tag`:
                // only a section a tag created can be extended by force.
                last.len += len;
                last_ins.append(&ins);
                return;
            }
        }
        self.out.push(Section {
            len,
            ins: Some(ins),
        });
        self.last_tag = tag;
    }

    /// True when the last section was created by pieces tagged `tag`.
    pub fn owned_by(&self, tag: usize) -> bool {
        tag != 0 && self.last_tag == tag
    }

    pub fn finish(self) -> Vec<Section<T>> {
        self.out
    }
}

/// Combined effect of `a` followed by `b` (`b` starts in the document produced by `a`).
/// Lengths must already have been checked.
///
/// Both inputs are walked over the intermediate document. Changes of `a` and `b` that overlap
/// there (share at least one inner point) form one output change, emitted piece by piece under
/// one tag; changes that only touch stay separate. At one point, `a`'s zero-width changes
/// (deletions) come before `b`'s zero-width changes (insertions).
pub(crate) fn compose<T: Insert>(a: &[Section<T>], b: &[Section<T>]) -> Vec<Section<T>> {
    let mut out = Builder::new();
    let (mut ai, mut a_off, mut a_counted) = (0usize, 0usize, false);
    let (mut bi, mut b_off, mut b_counted) = (0usize, 0usize, false);
    // Tag of the output change in progress (0: none) and the next tag to hand out.
    let mut group = 0usize;
    let mut next_tag = 1usize;

    loop {
        // Leave sections that are completely walked (zero-width changes are handled below).
        if let Some(s) = a.get(ai) {
            let width = s.new_len();
            if a_off == width && !(s.ins.is_some() && width == 0) {
                ai += 1;
                a_off = 0;
                a_counted = false;
                continue;
            }
        }
        if let Some(s) = b.get(bi)
            && b_off == s.len
            && !s.is_pure_insertion()
        {
            bi += 1;
            b_off = 0;
            b_counted = false;
            continue;
        }

        // A change is "active" when the walk is strictly inside it.
        let a_active = a.get(ai).is_some_and(|s| s.ins.is_some() && a_off > 0);
        let b_active = b.get(bi).is_some_and(|s| s.ins.is_some() && b_off > 0);
        if !a_active && !b_active {
            group = 0;
        }

        // A change of `a` that produced no text has zero width in the intermediate document.
        if let Some(s) = a.get(ai)
            && let Some(ins) = &s.ins
            && ins.units() == 0
        {
            // It joins the output change in progress only if that change already owns the last
            // output section; otherwise it is a separate deletion.
            let tag = if b_active && out.owned_by(group) {
                group
            } else {
                0
            };
            out.change(s.len, T::default(), tag);
            ai += 1;
            a_off = 0;
            a_counted = false;
            continue;
        }
        // A pure insertion of `b` has zero width in the intermediate document.
        if let Some(s) = b.get(bi)
            && s.len == 0
            && let Some(ins) = &s.ins
        {
            // Inside an active change of `a` it extends the output change in progress, but only
            // if that change owns the last output section.
            let tag = if a_active && out.owned_by(group) {
                group
            } else {
                0
            };
            out.change(0, ins.clone(), tag);
            bi += 1;
            b_off = 0;
            b_counted = false;
            continue;
        }

        let (Some(sa), Some(sb)) = (a.get(ai), b.get(bi)) else {
            break;
        };
        let d = (sa.new_len() - a_off).min(sb.len - b_off);
        match (&sa.ins, &sb.ins) {
            (None, None) => out.keep(d),
            (a_ins, b_ins) => {
                if group == 0 {
                    group = next_tag;
                    next_tag += 1;
                }
                // One piece per step: the original length consumed and the text produced.
                let mut len = 0;
                let mut text = T::default();
                if let Some(b_text) = b_ins
                    && !b_counted
                {
                    text.append(b_text);
                    b_counted = true;
                }
                if a_ins.is_some() && !a_counted {
                    len += sa.len;
                    a_counted = true;
                }
                match (a_ins, b_ins) {
                    (Some(a_text), None) => text.append(&a_text.slice(a_off, a_off + d)),
                    (None, Some(_)) => len += d,
                    _ => {}
                }
                out.change(len, text, group);
            }
        }
        a_off += d;
        b_off += d;
    }
    out.finish()
}

/// Rebases `a` over `b` (both start in the same document); the result applies to the document
/// produced by `b`. Lengths must already have been checked.
///
/// When `before` is false, `b` is treated as having happened first: where both insert at the
/// same point (or replace exactly the same range), `b`'s text ends up first.
pub(crate) fn map<T: Insert, U: Insert>(
    a: &[Section<T>],
    b: &[Section<U>],
    before: bool,
) -> Vec<Section<T>> {
    let mut out = Builder::new();
    let mut ai = 0usize;
    let mut a_off = 0usize;
    let mut a_pending: Option<T> = a.first().and_then(|s| s.ins.clone());
    let mut bi = 0usize;
    let mut b_off = 0usize;
    let mut b_pending: Option<usize> = b.first().and_then(|s| s.ins.as_ref().map(U::units));

    loop {
        // Leave finished sections; a change walked over entirely by the other side still
        // emits its text at its end.
        if let Some(s) = a.get(ai) {
            let finished = match &s.ins {
                None => a_off == s.len,
                Some(_) if s.len == 0 => a_pending.is_none(),
                Some(_) => a_off == s.len,
            };
            if finished {
                if let Some(text) = a_pending.take() {
                    out.change(0, text, ai + 1);
                }
                ai += 1;
                a_off = 0;
                a_pending = a.get(ai).and_then(|s| s.ins.clone());
                continue;
            }
        }
        if let Some(s) = b.get(bi) {
            let finished = match &s.ins {
                None => b_off == s.len,
                Some(_) if s.len == 0 => b_pending.is_none(),
                Some(_) => b_off == s.len,
            };
            if finished {
                if let Some(units) = b_pending.take() {
                    out.keep(units);
                }
                bi += 1;
                b_off = 0;
                b_pending = b.get(bi).and_then(|s| s.ins.as_ref().map(U::units));
                continue;
            }
        }

        let sa = a.get(ai);
        let sb = b.get(bi);
        let a_change = sa.is_some_and(|s| s.ins.is_some());
        let b_change = sb.is_some_and(|s| s.ins.is_some());
        let a_rem = sa.map_or(0, |s| s.len - a_off);
        let b_rem = sb.map_or(0, |s| s.len - b_off);

        if (sa.is_none() && sb.is_none()) || ((sa.is_none() || sb.is_none()) && a_rem + b_rem > 0) {
            // Done, or (only with mismatched lengths, which callers rule out) stuck.
            break;
        }
        if !a_change && !b_change {
            if a_rem == 0 || b_rem == 0 {
                // Only possible with mismatched lengths, which callers rule out.
                break;
            }
            let d = a_rem.min(b_rem);
            out.keep(d);
            a_off += d;
            b_off += d;
            continue;
        }

        let a_goes = if !a_change {
            false
        } else if !b_change {
            true
        } else {
            let (sa, sb) = (sa.expect("change"), sb.expect("change"));
            let a_fresh = a_off == 0 && a_pending.is_some();
            let b_fresh = b_off == 0 && b_pending.is_some();
            if !a_fresh && a_pending.is_some() {
                // Partly covered by `b` and its text not placed yet: place it now.
                true
            } else if !b_fresh && b_pending.is_some() {
                false
            } else if a_fresh && b_fresh {
                !(sb.len < sa.len || (sb.len == sa.len && !before))
            } else {
                a_fresh || !b_fresh
            }
        };

        let d = a_rem.min(b_rem);
        if a_goes {
            let sa = sa.expect("change");
            // The text (if not placed yet) is placed now, together with the part of the range
            // `b` kept. Exception: a change starting strictly inside a deletion of `b` holds its
            // text back until the walk leaves that deletion.
            let kept = if b_change { 0 } else { d };
            let hold = b_change && b_off > 0 && a_off == 0 && d > 0;
            if !hold {
                let text = a_pending.take();
                if text.is_some() || kept > 0 {
                    out.change(kept, text.unwrap_or_default(), ai + 1);
                }
            }
            if sa.len == 0 {
                continue;
            }
        } else {
            let sb = sb.expect("change");
            if let Some(units) = b_pending.take() {
                out.keep(units);
            }
            if sb.len == 0 {
                continue;
            }
        }
        a_off += d;
        b_off += d;
    }
    out.finish()
}

/// Maps a position in the original document to the changed document.
pub(crate) fn map_pos<T: Insert>(
    sections: &[Section<T>],
    pos: usize,
    assoc: i32,
    mode: MapMode,
) -> Result<Option<usize>, OtError> {
    let len = old_len(sections);
    if pos > len {
        return Err(OtError::PositionOutOfRange { pos, len });
    }
    let (mut pos_a, mut pos_b) = (0usize, 0usize);
    for s in sections {
        let end = pos_a + s.len;
        match &s.ins {
            None => {
                if pos < end {
                    return Ok(Some(pos_b + (pos - pos_a)));
                }
                pos_b += s.len;
            }
            Some(ins) if s.len == 0 => {
                if pos == pos_a && assoc < 0 {
                    return Ok(Some(pos_b));
                }
                pos_b += ins.units();
            }
            Some(ins) => {
                if pos == pos_a {
                    // The character after the position is deleted.
                    return Ok(match mode {
                        MapMode::TrackAfter => None,
                        _ => Some(pos_b),
                    });
                }
                if pos < end {
                    // Strictly inside the replaced range.
                    return Ok(match mode {
                        MapMode::Simple if assoc < 0 => Some(pos_b),
                        MapMode::Simple => Some(pos_b + ins.units()),
                        _ => None,
                    });
                }
                if pos == end && mode == MapMode::TrackBefore {
                    return Ok(None);
                }
                pos_b += ins.units();
            }
        }
        pos_a = end;
    }
    Ok(Some(pos_b + (pos - pos_a)))
}
