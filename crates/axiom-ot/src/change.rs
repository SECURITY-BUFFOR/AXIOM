use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;

use crate::core::{self, Builder, Section};
use crate::{MapMode, MapPos, OtError};

/// A set of changes to a document of a fixed length, with the inserted text
/// (CodeMirror's `ChangeSet`).
///
/// JSON form (as produced by `ChangeSet.toJSON()`): an array of sections; a number `n` keeps
/// `n` code units, an array `[n, line1, line2, …]` replaces `n` code units with the lines joined
/// by `\n` (`[n]` deletes).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangeSet {
    sections: Vec<Section<Vec<u16>>>,
}

/// A change set without the inserted text: only lengths (CodeMirror's `ChangeDesc`).
///
/// JSON form (as produced by `ChangeDesc.toJSON()`): a flat array of pairs
/// `[length, insertedLength]`, where `insertedLength` is `-1` for unchanged sections.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangeDesc {
    sections: Vec<Section<usize>>,
}

/// One change for [`ChangeSet::of`]: replace `from..to` (or insert at `from` when `to` is
/// `None`) with `insert`. Positions refer to the original document.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangeSpec {
    /// Start of the replaced range.
    pub from: usize,
    /// End of the replaced range; `None` means `from` (pure insertion).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<usize>,
    /// Inserted text. `\r\n` and `\r` are normalised to `\n`, as CodeMirror does.
    #[serde(default)]
    pub insert: String,
}

fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

fn utf16_to_string(units: &[u16]) -> Result<String, OtError> {
    String::from_utf16(units).map_err(|_| OtError::InvalidUtf16)
}

fn check_len(expected: usize, actual: usize) -> Result<(), OtError> {
    if expected == actual {
        Ok(())
    } else {
        Err(OtError::LengthMismatch { expected, actual })
    }
}

/// Longer than every document.
const MAX_LEN: u64 = u32::MAX as u64;

/// Reads lengths that belong to one document. Their sum has a limit, so nothing that is
/// calculated with them later can overflow.
#[derive(Default)]
struct Lengths(u64);

impl Lengths {
    fn read(&mut self, v: &Value) -> Result<usize, OtError> {
        let len = v.as_u64().ok_or_else(|| {
            OtError::InvalidJson(format!("expected a non-negative integer, got {v}"))
        })?;
        self.0 = self.0.saturating_add(len);
        if self.0 > MAX_LEN {
            return Err(OtError::InvalidJson("no document is that long".into()));
        }
        Ok(len as usize)
    }
}

impl ChangeSet {
    /// A change set that changes nothing in a document of length `len`.
    pub fn empty(len: usize) -> Self {
        let mut b = Builder::new();
        b.keep(len);
        ChangeSet {
            sections: b.finish(),
        }
    }

    /// Builds a change set from changes that all refer to the original document of length
    /// `len` (like CodeMirror's `ChangeSet.of`). Changes at the same position are applied in
    /// the given order; overlapping replacements are merged.
    ///
    /// Runs of changes that are sorted and do not overlap are laid out directly; when a change
    /// starts before the end of the previous one, the run so far is finished and the next run
    /// is rebased over it and composed.
    pub fn of(specs: &[ChangeSpec], len: usize) -> Result<Self, OtError> {
        let mut total: Option<ChangeSet> = None;
        let mut run = Builder::new();
        let mut run_pos = 0usize;
        let finish_run = |run: Builder<Vec<u16>>, run_pos: usize, total: Option<ChangeSet>| {
            let mut run = run;
            run.keep(len - run_pos);
            let set = ChangeSet {
                sections: run.finish(),
            };
            match total {
                None => Ok(set),
                Some(total) => total.compose(&set.map(&total, false)?),
            }
        };
        for spec in specs {
            let to = spec.to.unwrap_or(spec.from);
            if spec.from > to || to > len {
                return Err(OtError::PositionOutOfRange {
                    pos: spec.from.max(to),
                    len,
                });
            }
            if to == spec.from && spec.insert.is_empty() {
                // Changes nothing, and does not interrupt a run either.
                continue;
            }
            if spec.from < run_pos {
                let done = std::mem::replace(&mut run, Builder::new());
                total = Some(finish_run(done, run_pos, total.take())?);
                run_pos = 0;
            }
            let text = spec.insert.replace("\r\n", "\n").replace('\r', "\n");
            run.keep(spec.from - run_pos);
            run.change(to - spec.from, utf16(&text), 0);
            run_pos = to;
        }
        finish_run(run, run_pos, total)
    }

    /// A change set replacing all of `old` with `new`, touching only the differing middle part
    /// (common prefix and suffix, compared by code point so surrogate pairs stay intact).
    pub fn diff(old: &str, new: &str) -> Self {
        let prefix: usize = old
            .chars()
            .zip(new.chars())
            .take_while(|(a, b)| a == b)
            .map(|(a, _)| a.len_utf16())
            .sum();
        let old_u = utf16(old);
        let new_u = utf16(new);
        let max_suffix = (old_u.len() - prefix).min(new_u.len() - prefix);
        let suffix: usize = old
            .chars()
            .rev()
            .zip(new.chars().rev())
            .take_while(|(a, b)| a == b)
            .map(|(a, _)| a.len_utf16())
            .scan(0usize, |acc, n| {
                *acc += n;
                (*acc <= max_suffix).then_some(n)
            })
            .sum();
        let mut b = Builder::new();
        b.keep(prefix);
        b.change(
            old_u.len() - prefix - suffix,
            new_u[prefix..new_u.len() - suffix].to_vec(),
            0,
        );
        b.keep(suffix);
        ChangeSet {
            sections: b.finish(),
        }
    }

    /// Parses the JSON form produced by CodeMirror's `ChangeSet.toJSON()`. The sections are
    /// kept exactly as given (no normalisation), like `ChangeSet.fromJSON`.
    pub fn from_json(json: &Value) -> Result<Self, OtError> {
        let parts = json
            .as_array()
            .ok_or_else(|| OtError::InvalidJson("expected an array".into()))?;
        let mut sections = Vec::with_capacity(parts.len());
        let mut old = Lengths::default();
        for part in parts {
            match part {
                Value::Number(_) => sections.push(Section {
                    len: old.read(part)?,
                    ins: None,
                }),
                Value::Array(items) => {
                    let (first, lines) = items
                        .split_first()
                        .ok_or_else(|| OtError::InvalidJson("empty array in change set".into()))?;
                    let len = old.read(first)?;
                    let mut text = Vec::new();
                    for (i, line) in lines.iter().enumerate() {
                        let line = line.as_str().ok_or_else(|| {
                            OtError::InvalidJson(format!("expected a string, got {line}"))
                        })?;
                        if i > 0 {
                            text.push(u16::from(b'\n'));
                        }
                        text.extend(line.encode_utf16());
                    }
                    sections.push(Section {
                        len,
                        ins: Some(text),
                    });
                }
                other => {
                    return Err(OtError::InvalidJson(format!(
                        "unexpected value in change set: {other}"
                    )));
                }
            }
        }
        Ok(ChangeSet { sections })
    }

    /// Serialises to the JSON form of CodeMirror's `ChangeSet.toJSON()`. Fails only when
    /// inserted text contains an unpaired surrogate (which JSON strings cannot carry here).
    pub fn to_json(&self) -> Result<Value, OtError> {
        let mut parts = Vec::with_capacity(self.sections.len());
        for s in &self.sections {
            match &s.ins {
                None => parts.push(Value::from(s.len)),
                Some(text) => {
                    let mut part = vec![Value::from(s.len)];
                    if !text.is_empty() {
                        for line in text.split(|&u| u == u16::from(b'\n')) {
                            part.push(Value::String(utf16_to_string(line)?));
                        }
                    }
                    parts.push(Value::Array(part));
                }
            }
        }
        Ok(Value::Array(parts))
    }

    /// Length of the document before the change.
    pub fn len(&self) -> usize {
        core::old_len(&self.sections)
    }

    /// Length of the document after the change.
    pub fn new_len(&self) -> usize {
        core::new_len(&self.sections)
    }

    /// True when the set contains no changes (CodeMirror's `empty`: a single unchanged
    /// section, or none). Sets parsed from unnormalised JSON such as `[2, 0, 2]` report `false`,
    /// as in the library.
    pub fn is_empty(&self) -> bool {
        core::is_trivial(&self.sections)
    }

    /// The change description (lengths only).
    pub fn desc(&self) -> ChangeDesc {
        ChangeDesc {
            sections: self
                .sections
                .iter()
                .map(|s| Section {
                    len: s.len,
                    ins: s.ins.as_ref().map(Vec::len),
                })
                .collect(),
        }
    }

    /// Applies the changes to a document given as UTF-16 code units.
    pub fn apply_utf16(&self, doc: &[u16]) -> Result<Vec<u16>, OtError> {
        check_len(self.len(), doc.len())?;
        let mut out = Vec::with_capacity(self.new_len());
        let mut pos = 0;
        for s in &self.sections {
            match &s.ins {
                None => out.extend_from_slice(&doc[pos..pos + s.len]),
                Some(text) => out.extend_from_slice(text),
            }
            pos += s.len;
        }
        Ok(out)
    }

    /// Applies the changes to a document. The document length (in UTF-16 code units) must
    /// equal [`ChangeSet::len`].
    pub fn apply_str(&self, doc: &str) -> Result<String, OtError> {
        utf16_to_string(&self.apply_utf16(&utf16(doc))?)
    }

    /// Combines this change set with `other`, which must start in the document this one
    /// produces. Applying the result equals applying `self` then `other`.
    pub fn compose(&self, other: &ChangeSet) -> Result<ChangeSet, OtError> {
        check_len(self.new_len(), other.len())?;
        if self.is_empty() {
            return Ok(other.clone());
        }
        if other.is_empty() {
            return Ok(self.clone());
        }
        Ok(ChangeSet {
            sections: core::compose(&self.sections, &other.sections),
        })
    }

    /// Rebases this change set over `other` (both start in the same document). The result
    /// applies to the document `other` produces. With `before == false` (CodeMirror's default)
    /// `other` is treated as having happened first, so its insertions at the same position come
    /// first; with `true`, this set's insertions come first.
    pub fn map(&self, other: &ChangeSet, before: bool) -> Result<ChangeSet, OtError> {
        self.map_desc(&other.desc(), before)
    }

    /// [`ChangeSet::map`] over a change description.
    pub fn map_desc(&self, other: &ChangeDesc, before: bool) -> Result<ChangeSet, OtError> {
        check_len(self.len(), other.len())?;
        if other.is_empty() {
            return Ok(self.clone());
        }
        Ok(ChangeSet {
            sections: core::map(&self.sections, &other.sections, before),
        })
    }

    /// The change set that undoes this one, given the document before the change (UTF-16).
    pub fn invert_utf16(&self, doc: &[u16]) -> Result<ChangeSet, OtError> {
        check_len(self.len(), doc.len())?;
        let mut pos = 0;
        let sections = self
            .sections
            .iter()
            .map(|s| {
                let inverted = match &s.ins {
                    None => Section {
                        len: s.len,
                        ins: None,
                    },
                    Some(text) => Section {
                        len: text.len(),
                        ins: Some(doc[pos..pos + s.len].to_vec()),
                    },
                };
                pos += s.len;
                inverted
            })
            .collect();
        Ok(ChangeSet { sections })
    }

    /// The change set that undoes this one, given the document before the change.
    pub fn invert(&self, doc: &str) -> Result<ChangeSet, OtError> {
        self.invert_utf16(&utf16(doc))
    }

    /// [`MapPos::map_pos`]: maps a position through the change (always yields a position).
    pub fn map_pos(&self, pos: usize, assoc: i32) -> Result<usize, OtError> {
        MapPos::map_pos(self, pos, assoc)
    }

    /// [`MapPos::map_pos_mode`]: maps a position, reporting deletions as `mode` asks.
    pub fn map_pos_mode(
        &self,
        pos: usize,
        assoc: i32,
        mode: MapMode,
    ) -> Result<Option<usize>, OtError> {
        core::map_pos(&self.sections, pos, assoc, mode)
    }

    /// The individual changes as `(from, to, inserted)` in original-document coordinates
    /// (adjacent changes are reported separately).
    pub fn changes(&self) -> Result<Vec<(usize, usize, String)>, OtError> {
        let mut out = Vec::new();
        let mut pos = 0;
        for s in &self.sections {
            if let Some(text) = &s.ins {
                out.push((pos, pos + s.len, utf16_to_string(text)?));
            }
            pos += s.len;
        }
        Ok(out)
    }
}

impl MapPos for ChangeSet {
    fn map_pos_mode(
        &self,
        pos: usize,
        assoc: i32,
        mode: MapMode,
    ) -> Result<Option<usize>, OtError> {
        core::map_pos(&self.sections, pos, assoc, mode)
    }
}

impl ChangeDesc {
    /// Parses the JSON form produced by CodeMirror's `ChangeDesc.toJSON()`.
    pub fn from_json(json: &Value) -> Result<Self, OtError> {
        let parts = json
            .as_array()
            .ok_or_else(|| OtError::InvalidJson("expected an array".into()))?;
        if parts.len() % 2 != 0 {
            return Err(OtError::InvalidJson(
                "change description must have an even number of entries".into(),
            ));
        }
        let (mut old, mut new) = (Lengths::default(), Lengths::default());
        let sections = parts
            .chunks(2)
            .map(|pair| {
                let len = old.read(&pair[0])?;
                let ins = if pair[1].as_i64() == Some(-1) {
                    new.read(&pair[0])?;
                    None
                } else {
                    Some(new.read(&pair[1])?)
                };
                Ok(Section { len, ins })
            })
            .collect::<Result<_, OtError>>()?;
        Ok(ChangeDesc { sections })
    }

    /// Serialises to the JSON form of CodeMirror's `ChangeDesc.toJSON()`.
    pub fn to_json(&self) -> Value {
        let mut parts = Vec::with_capacity(self.sections.len() * 2);
        for s in &self.sections {
            parts.push(Value::from(s.len));
            parts.push(match s.ins {
                None => Value::from(-1),
                Some(n) => Value::from(n),
            });
        }
        Value::Array(parts)
    }

    /// Length of the document before the change.
    pub fn len(&self) -> usize {
        core::old_len(&self.sections)
    }

    /// Length of the document after the change.
    pub fn new_len(&self) -> usize {
        core::new_len(&self.sections)
    }

    /// True when the description contains no changes.
    pub fn is_empty(&self) -> bool {
        core::is_trivial(&self.sections)
    }

    /// The description of the inverse change.
    pub fn inverted(&self) -> ChangeDesc {
        ChangeDesc {
            sections: self
                .sections
                .iter()
                .map(|s| match s.ins {
                    None => s.clone(),
                    Some(n) => Section {
                        len: n,
                        ins: Some(s.len),
                    },
                })
                .collect(),
        }
    }

    /// Combined effect of this description followed by `other` (CodeMirror's `composeDesc`).
    pub fn compose(&self, other: &ChangeDesc) -> Result<ChangeDesc, OtError> {
        check_len(self.new_len(), other.len())?;
        if self.is_empty() {
            return Ok(other.clone());
        }
        if other.is_empty() {
            return Ok(self.clone());
        }
        Ok(ChangeDesc {
            sections: core::compose(&self.sections, &other.sections),
        })
    }

    /// Rebases this description over `other` (CodeMirror's `mapDesc`).
    pub fn map(&self, other: &ChangeDesc, before: bool) -> Result<ChangeDesc, OtError> {
        check_len(self.len(), other.len())?;
        if other.is_empty() {
            return Ok(self.clone());
        }
        Ok(ChangeDesc {
            sections: core::map(&self.sections, &other.sections, before),
        })
    }

    /// [`MapPos::map_pos`]: maps a position through the change (always yields a position).
    pub fn map_pos(&self, pos: usize, assoc: i32) -> Result<usize, OtError> {
        MapPos::map_pos(self, pos, assoc)
    }

    /// [`MapPos::map_pos_mode`]: maps a position, reporting deletions as `mode` asks.
    pub fn map_pos_mode(
        &self,
        pos: usize,
        assoc: i32,
        mode: MapMode,
    ) -> Result<Option<usize>, OtError> {
        core::map_pos(&self.sections, pos, assoc, mode)
    }
}

impl MapPos for ChangeDesc {
    fn map_pos_mode(
        &self,
        pos: usize,
        assoc: i32,
        mode: MapMode,
    ) -> Result<Option<usize>, OtError> {
        core::map_pos(&self.sections, pos, assoc, mode)
    }
}

impl Serialize for ChangeSet {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.to_json()
            .map_err(serde::ser::Error::custom)?
            .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for ChangeSet {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        ChangeSet::from_json(&value).map_err(serde::de::Error::custom)
    }
}

impl Serialize for ChangeDesc {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.to_json().serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for ChangeDesc {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        ChangeDesc::from_json(&value).map_err(serde::de::Error::custom)
    }
}
