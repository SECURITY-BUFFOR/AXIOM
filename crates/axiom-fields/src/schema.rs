//! JSON schemas of designs, looked at before they are used. The library that checks values
//! follows references without counting: a schema that leads back to itself for the same value
//! would end the program.

use std::collections::HashMap;

use serde_json::Value;

/// How many schemas may apply to a value through each other.
const MAX_DEPTH: usize = 32;
/// How many schemas may be tried for one value, counting repetitions.
const MAX_WORK: usize = 10_000;

/// Compiles a schema. The error is for the person who wrote it.
pub(crate) fn validator(schema: &Value) -> Result<jsonschema::Validator, String> {
    if !ends(schema) {
        return Err("it refers to itself in a circle or is nested too deeply".into());
    }
    jsonschema::validator_for(schema).map_err(|e| e.to_string())
}

/// True when checking a value against the schema comes to an end soon. Parts for the entries of a
/// value do not count: a value has an end itself.
fn ends(schema: &Value) -> bool {
    let nodes = Nodes::of(schema);
    let next: Vec<Vec<usize>> = (0..nodes.all.len()).map(|n| nodes.same_value(n)).collect();
    // From the schemas that nothing leads to down to the last ones; in a circle none is first.
    let mut waiting = vec![0_usize; next.len()];
    for &n in next.iter().flatten() {
        waiting[n] += 1;
    }
    let mut order: Vec<usize> = (0..next.len()).filter(|&n| waiting[n] == 0).collect();
    let mut done = 0;
    while let Some(&n) = order.get(done) {
        done += 1;
        for &m in &next[n] {
            waiting[m] -= 1;
            if waiting[m] == 0 {
                order.push(m);
            }
        }
    }
    if order.len() < next.len() {
        return false;
    }
    let mut depth = vec![1_usize; next.len()];
    let mut work = vec![1_usize; next.len()];
    for &n in order.iter().rev() {
        for &m in &next[n] {
            depth[n] = depth[n].max(depth[m] + 1);
            work[n] = work[n].saturating_add(work[m]);
        }
        if depth[n] > MAX_DEPTH || work[n] > MAX_WORK {
            return false;
        }
    }
    true
}

/// Every object in a schema. Some of them are no schemas, which does no harm.
struct Nodes<'a> {
    all: Vec<Node<'a>>,
    /// Place in `all` by address.
    place: HashMap<*const Value, usize>,
}

struct Node<'a> {
    value: &'a Value,
    /// The schema that `#` means here.
    root: usize,
}

fn text<'a>(schema: &'a Value, key: &str) -> Option<&'a str> {
    schema.get(key)?.as_str()
}

/// The own address of a schema (`id` in old drafts), without names of places in it.
fn address(schema: &Value) -> Option<&str> {
    let id = text(schema, "$id").or_else(|| text(schema, "id"))?;
    Some(id.trim_end_matches('#')).filter(|id| !id.is_empty() && !id.starts_with('#'))
}

impl<'a> Nodes<'a> {
    fn of(schema: &'a Value) -> Self {
        let mut nodes = Nodes {
            all: Vec::new(),
            place: HashMap::new(),
        };
        let mut open = vec![(schema, 0)];
        while let Some((value, root)) = open.pop() {
            let mut inside = root;
            if value.is_object() {
                let here = nodes.all.len();
                if address(value).is_some() {
                    inside = here;
                }
                nodes.place.insert(value, here);
                nodes.all.push(Node {
                    value,
                    root: inside,
                });
            }
            match value {
                Value::Object(m) => open.extend(m.values().map(|v| (v, inside))),
                Value::Array(a) => open.extend(a.iter().map(|v| (v, inside))),
                _ => {}
            }
        }
        nodes
    }

    /// The schemas that apply to the same value as the one at `n`.
    fn same_value(&self, n: usize) -> Vec<usize> {
        let schema = self.all[n].value;
        let mut found = Vec::new();
        for key in ["not", "if", "then", "else"] {
            found.extend(schema.get(key));
        }
        for key in ["allOf", "anyOf", "oneOf"] {
            found.extend(
                schema
                    .get(key)
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten(),
            );
        }
        for key in ["dependentSchemas", "dependencies"] {
            let all = schema.get(key).and_then(Value::as_object);
            found.extend(all.into_iter().flat_map(|m| m.values()));
        }
        let mut places: Vec<usize> = found
            .into_iter()
            .filter_map(|v| self.place.get(&std::ptr::from_ref(v)).copied())
            .collect();
        for key in ["$ref", "$dynamicRef", "$recursiveRef"] {
            if let Some(reference) = text(schema, key) {
                places.extend(self.targets(n, reference));
            }
        }
        places
    }

    /// What a reference can mean. Where that is not clear it is all that it could be.
    fn targets(&self, n: usize, reference: &str) -> Vec<usize> {
        let (address_part, place) = reference.split_once('#').unwrap_or((reference, ""));
        let with_address = |wanted: Option<&str>| -> Vec<usize> {
            let all = self.all.iter().enumerate();
            let named = all.filter_map(|(i, node)| address(node.value).map(|a| (i, a)));
            named
                .filter(|(_, a)| wanted.is_none_or(|w| w == *a))
                .map(|(i, _)| i)
                .collect()
        };
        let mut roots = if address_part.is_empty() {
            vec![self.all[n].root]
        } else {
            with_address(Some(address_part))
        };
        if roots.is_empty() {
            // Written in another way than the address it means, or a schema of the standard.
            roots = with_address(None);
        }
        if place.is_empty() {
            return roots;
        }
        let place = percent_decoded(place);
        if place.starts_with('/') {
            let inside = |&root: &usize| {
                let value = self.all[root].value.pointer(&place)?;
                self.place.get(&std::ptr::from_ref(value)).copied()
            };
            return roots.iter().filter_map(inside).collect();
        }
        let is_named = |schema: &Value| {
            ["$anchor", "$dynamicAnchor"]
                .iter()
                .any(|key| text(schema, key) == Some(&place))
                || ["$id", "id"].iter().any(|key| {
                    text(schema, key)
                        .and_then(|id| id.split_once('#'))
                        .is_some_and(|(_, name)| name == place)
                })
        };
        let all = self.all.iter().enumerate();
        all.filter(|(_, node)| is_named(node.value))
            .map(|(i, _)| i)
            .collect()
    }
}

fn percent_decoded(s: &str) -> String {
    let mut out = Vec::with_capacity(s.len());
    let mut rest = s.as_bytes();
    while let [first, tail @ ..] = rest {
        let code = |hex: &[u8]| u8::from_str_radix(std::str::from_utf8(hex).ok()?, 16).ok();
        match tail.get(..2).filter(|_| *first == b'%').and_then(code) {
            Some(byte) => {
                out.push(byte);
                rest = &tail[2..];
            }
            None => {
                out.push(*first);
                rest = tail;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}
