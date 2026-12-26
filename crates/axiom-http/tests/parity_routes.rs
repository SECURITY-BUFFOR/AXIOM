//! Every REST route of the reference platform (tests/parity/reference-routes.txt, derived with
//! scripts/reference-routes.py) has a route with the same method and path shape in AXIOM.

use std::collections::BTreeSet;

fn shape(path: &str) -> String {
    let mut out = String::new();
    let mut in_param = false;
    for c in path.trim_end_matches('/').chars() {
        match c {
            '{' => {
                in_param = true;
                out.push_str("{}");
            }
            '}' => in_param = false,
            c if !in_param => out.push(c),
            _ => {}
        }
    }
    out
}

/// `(METHOD, path shape)` of every `.route("…", get(…).post(…))` in the router source.
fn axiom_routes() -> BTreeSet<(String, String)> {
    let src = include_str!("../src/routes/mod.rs");
    let mut out = BTreeSet::new();
    let mut rest = src;
    while let Some(i) = rest.find(".route(") {
        let body_start = i + ".route(".len();
        let bytes = rest.as_bytes();
        let (mut depth, mut k) = (1, body_start);
        while depth > 0 {
            match bytes[k] {
                b'(' => depth += 1,
                b')' => depth -= 1,
                _ => {}
            }
            k += 1;
        }
        let body = &rest[body_start..k - 1];
        rest = &rest[k..];
        let Some(q1) = body.find('"') else { continue };
        let q2 = q1 + 1 + body[q1 + 1..].find('"').expect("closing quote");
        let path = shape(&body[q1 + 1..q2]);
        let handlers = &body[q2..];
        for m in ["get", "post", "put", "patch", "delete", "any"] {
            for pos in handlers.match_indices(&format!("{m}(")).map(|(p, _)| p) {
                let before = handlers[..pos].chars().last();
                if before.is_some_and(|c| c.is_alphanumeric() || c == '_') {
                    continue;
                }
                let methods: &[&str] = if m == "any" {
                    &["GET", "POST", "PUT", "PATCH", "DELETE"]
                } else {
                    &[m]
                };
                for mm in methods {
                    out.insert((mm.to_uppercase(), path.clone()));
                }
            }
        }
    }
    out
}

#[test]
fn every_reference_route_exists() {
    let oracle = include_str!("../../../tests/parity/reference-routes.txt");
    let ours = axiom_routes();
    assert!(
        ours.len() > 250,
        "router parsing found only {} routes",
        ours.len()
    );
    let missing: Vec<String> = oracle
        .lines()
        .filter(|l| !l.starts_with('#') && !l.trim().is_empty())
        .filter_map(|l| l.split_once(' '))
        .filter(|(m, p)| !ours.contains(&(m.to_string(), shape(p))))
        .map(|(m, p)| format!("{m} {p}"))
        .collect();
    assert!(
        missing.is_empty(),
        "{} reference routes missing:\n{}",
        missing.len(),
        missing.join("\n")
    );
}
