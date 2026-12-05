//! Field paths such as `section.field[2].sub`: parsing, formatting, and reading or writing the
//! value (or the definition) a path points to.

use std::fmt;

use serde_json::{Map, Value};

use crate::field::{Field, FieldType};

/// One step of a path.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum PathSegment {
    Key(String),
    Index(usize),
}

/// A parsed field path.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct FieldPath(pub Vec<PathSegment>);

/// A path that cannot be parsed or applied.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PathError {
    /// The text is not a valid path.
    Syntax(String),
    /// A step does not exist in the value (or has the wrong kind).
    NotFound(String),
}

impl fmt::Display for PathError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PathError::Syntax(p) => write!(f, "invalid field path \"{p}\""),
            PathError::NotFound(p) => write!(f, "nothing at field path \"{p}\""),
        }
    }
}

impl std::error::Error for PathError {}

impl FieldPath {
    pub fn root() -> Self {
        FieldPath(Vec::new())
    }

    /// Parses `a.b[3].c`. Keys are non-empty and contain no `.`, `[` or `]`.
    pub fn parse(text: &str) -> Result<FieldPath, PathError> {
        let err = || PathError::Syntax(text.to_string());
        let mut out = Vec::new();
        if text.is_empty() {
            return Ok(FieldPath(out));
        }
        for part in text.split('.') {
            let (key, mut rest) = match part.find('[') {
                Some(i) => (&part[..i], &part[i..]),
                None => (part, ""),
            };
            if key.is_empty() || key.contains(']') {
                return Err(err());
            }
            out.push(PathSegment::Key(key.to_string()));
            while !rest.is_empty() {
                let inner = rest.strip_prefix('[').ok_or_else(err)?;
                let close = inner.find(']').ok_or_else(err)?;
                let digits = &inner[..close];
                if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
                    return Err(err());
                }
                out.push(PathSegment::Index(digits.parse().map_err(|_| err())?));
                rest = &inner[close + 1..];
            }
        }
        Ok(FieldPath(out))
    }

    pub fn segments(&self) -> &[PathSegment] {
        &self.0
    }

    pub fn is_root(&self) -> bool {
        self.0.is_empty()
    }

    /// This path followed by a key.
    pub fn key(&self, key: &str) -> FieldPath {
        let mut p = self.clone();
        p.0.push(PathSegment::Key(key.to_string()));
        p
    }

    /// This path followed by an index.
    pub fn index(&self, index: usize) -> FieldPath {
        let mut p = self.clone();
        p.0.push(PathSegment::Index(index));
        p
    }
}

impl fmt::Display for FieldPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, s) in self.0.iter().enumerate() {
            match s {
                PathSegment::Key(k) if i == 0 => f.write_str(k)?,
                PathSegment::Key(k) => write!(f, ".{k}")?,
                PathSegment::Index(n) => write!(f, "[{n}]")?,
            }
        }
        Ok(())
    }
}

impl std::str::FromStr for FieldPath {
    type Err = PathError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        FieldPath::parse(s)
    }
}

/// The value at `path` inside `data`.
pub fn get_value<'a>(data: &'a Value, path: &str) -> Result<Option<&'a Value>, PathError> {
    let p = FieldPath::parse(path)?;
    let mut cur = data;
    for s in &p.0 {
        let next = match (s, cur) {
            (PathSegment::Key(k), Value::Object(m)) => m.get(k),
            (PathSegment::Index(i), Value::Array(a)) => a.get(*i),
            _ => None,
        };
        match next {
            Some(v) => cur = v,
            None => return Ok(None),
        }
    }
    Ok(Some(cur))
}

/// A mutable reference to the value at `path` inside `data`.
pub fn get_value_mut<'a>(
    data: &'a mut Value,
    path: &str,
) -> Result<Option<&'a mut Value>, PathError> {
    let p = FieldPath::parse(path)?;
    let mut cur = data;
    for s in &p.0 {
        let next = match (s, cur) {
            (PathSegment::Key(k), Value::Object(m)) => m.get_mut(k),
            (PathSegment::Index(i), Value::Array(a)) => a.get_mut(*i),
            _ => None,
        };
        match next {
            Some(v) => cur = v,
            None => return Ok(None),
        }
    }
    Ok(Some(cur))
}

/// Writes `value` at `path` and returns the previous value.
///
/// Missing object keys and `null` values on the way become empty objects or lists (depending
/// on the next step); list indexes on the way must exist. The last step may add or replace a
/// key of an object, replace an element of a list, or append when the index equals the list
/// length.
pub fn set_value(data: &mut Value, path: &str, value: Value) -> Result<Option<Value>, PathError> {
    let p = FieldPath::parse(path)?;
    let Some((last, parents)) = p.0.split_last() else {
        return Ok(Some(std::mem::replace(data, value)));
    };
    let not_found = || PathError::NotFound(path.to_string());
    let mut cur = data;
    for (i, s) in parents.iter().enumerate() {
        let next_is_index = matches!(p.0[i + 1], PathSegment::Index(_));
        let slot = match (s, cur) {
            (PathSegment::Key(k), Value::Object(m)) => {
                Some(m.entry(k.clone()).or_insert(Value::Null))
            }
            (PathSegment::Index(n), Value::Array(a)) => a.get_mut(*n),
            _ => None,
        }
        .ok_or_else(not_found)?;
        if slot.is_null() {
            *slot = if next_is_index {
                Value::Array(Vec::new())
            } else {
                Value::Object(Map::new())
            };
        }
        cur = slot;
    }
    if cur.is_null() {
        *cur = match last {
            PathSegment::Index(_) => Value::Array(Vec::new()),
            PathSegment::Key(_) => Value::Object(Map::new()),
        };
    }
    match (last, cur) {
        (PathSegment::Key(k), Value::Object(m)) => Ok(m.insert(k.clone(), value)),
        (PathSegment::Index(n), Value::Array(a)) if *n < a.len() => {
            Ok(Some(std::mem::replace(&mut a[*n], value)))
        }
        (PathSegment::Index(n), Value::Array(a)) if *n == a.len() => {
            a.push(value);
            Ok(None)
        }
        _ => Err(not_found()),
    }
}

/// The definition a data path points to (`a.b[3].c` → property `c` of the items of `b`).
pub fn field_at<'a>(fields: &'a [Field], path: &str) -> Result<Option<&'a Field>, PathError> {
    let p = FieldPath::parse(path)?;
    let mut segs = p.0.iter();
    let Some(PathSegment::Key(first)) = segs.next() else {
        return Ok(None);
    };
    let Some(mut cur) = fields.iter().find(|f| &f.id == first) else {
        return Ok(None);
    };
    for s in segs {
        let next = match (s, cur.field_type) {
            (PathSegment::Key(k), FieldType::Object) => cur.property(k),
            (PathSegment::Index(_), FieldType::List) => cur.items.as_deref(),
            _ => None,
        };
        match next {
            Some(f) => cur = f,
            None => return Ok(None),
        }
    }
    Ok(Some(cur))
}
