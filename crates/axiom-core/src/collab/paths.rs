//! Paths of values in collaboration messages: dot-separated keys, list items as `[n]`
//! (`findings.<id>.data.hosts.[1].name`).

use serde_json::Value;

/// Splits a path into its segments (`None` for empty segments).
pub fn split(path: &str) -> Option<Vec<&str>> {
    let parts: Vec<&str> = path.split('.').collect();
    if parts.iter().any(|p| p.is_empty()) {
        return None;
    }
    Some(parts)
}

/// The list index of a `[n]` segment.
pub fn index(seg: &str) -> Option<usize> {
    seg.strip_prefix('[')?.strip_suffix(']')?.parse().ok()
}

/// The value at `segs` inside `v`.
pub fn get<'a>(v: &'a Value, segs: &[&str]) -> Option<&'a Value> {
    let mut cur = v;
    for s in segs {
        cur = match index(s) {
            Some(i) => cur.as_array()?.get(i)?,
            None => cur.as_object()?.get(*s)?,
        };
    }
    Some(cur)
}

/// Replaces the value at `segs` (which must exist, except a missing last key of an object).
pub fn set(v: &mut Value, segs: &[&str], new: Value) -> bool {
    let Some((last, parents)) = segs.split_last() else {
        *v = new;
        return true;
    };
    let mut cur = v;
    for s in parents {
        cur = match index(s) {
            Some(i) => match cur.as_array_mut().and_then(|a| a.get_mut(i)) {
                Some(x) => x,
                None => return false,
            },
            None => match cur.as_object_mut().and_then(|o| o.get_mut(*s)) {
                Some(x) => x,
                None => return false,
            },
        };
    }
    match index(last) {
        Some(i) => match cur.as_array_mut().and_then(|a| a.get_mut(i)) {
            Some(x) => {
                *x = new;
                true
            }
            None => false,
        },
        None => match cur.as_object_mut() {
            Some(o) => {
                o.insert((*last).to_string(), new);
                true
            }
            None => false,
        },
    }
}

/// True when `ancestor` is `path` or one of its parents.
pub fn covers(ancestor: &str, path: &str) -> bool {
    path == ancestor
        || (path.len() > ancestor.len()
            && path.starts_with(ancestor)
            && path.as_bytes()[ancestor.len()] == b'.')
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn get_and_set() {
        let mut v = json!({"a": {"list": [{"x": "1"}, {"x": "2"}]}});
        let segs = split("a.list.[1].x").unwrap();
        assert_eq!(get(&v, &segs), Some(&json!("2")));
        assert!(set(&mut v, &segs, json!("3")));
        assert_eq!(v["a"]["list"][1]["x"], "3");
        assert!(!set(&mut v, &split("a.list.[5].x").unwrap(), json!(1)));
        assert!(split("a..b").is_none());
    }

    #[test]
    fn ancestors() {
        assert!(covers("findings.1", "findings.1.data.x"));
        assert!(covers("findings.1.data.x", "findings.1.data.x"));
        assert!(!covers("findings.1.data.x", "findings.1.data.xy"));
        assert!(!covers("findings.1.data.xy", "findings.1.data.x"));
    }
}
