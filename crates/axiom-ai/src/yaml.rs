//! Minimal YAML writer for JSON values (what the agent reads in project files). Multi-line
//! strings become block scalars so markdown stays readable; anything ambiguous is JSON-quoted.

use serde_json::Value;

pub fn to_yaml(v: &Value) -> String {
    let mut out = String::new();
    match v {
        Value::Object(m) if !m.is_empty() => write_map(&mut out, m, 0),
        Value::Array(a) if !a.is_empty() => write_list(&mut out, a, 0),
        other => {
            out.push_str(&scalar(other, 0));
            out.push('\n');
        }
    }
    out
}

fn pad(n: usize) -> String {
    " ".repeat(n)
}

fn write_map(out: &mut String, m: &serde_json::Map<String, Value>, indent: usize) {
    for (k, v) in m {
        out.push_str(&pad(indent));
        out.push_str(&key(k));
        out.push(':');
        write_value(out, v, indent);
    }
}

fn write_list(out: &mut String, a: &[Value], indent: usize) {
    for v in a {
        out.push_str(&pad(indent));
        out.push('-');
        match v {
            Value::Object(m) if !m.is_empty() => {
                // First key on the dash line.
                let mut inner = String::new();
                write_map(&mut inner, m, indent + 2);
                out.push(' ');
                out.push_str(inner.trim_start());
            }
            _ => write_value(out, v, indent),
        }
    }
}

fn write_value(out: &mut String, v: &Value, indent: usize) {
    match v {
        Value::Object(m) if !m.is_empty() => {
            out.push('\n');
            write_map(out, m, indent + 2);
        }
        Value::Array(a) if !a.is_empty() => {
            out.push('\n');
            write_list(out, a, indent + 2);
        }
        other => {
            out.push(' ');
            out.push_str(&scalar(other, indent + 2));
            out.push('\n');
        }
    }
}

fn key(k: &str) -> String {
    if !k.is_empty()
        && k.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.')
    {
        k.to_string()
    } else {
        Value::String(k.to_string()).to_string()
    }
}

fn plain_ok(s: &str) -> bool {
    !s.is_empty()
        && s.trim() == s
        && !s.contains(": ")
        && !s.contains(" #")
        && !s.ends_with(':')
        && !s.starts_with(|c: char| "-?:,[]{}#&*!|>'\"%@`".contains(c))
        && !matches!(
            s.to_lowercase().as_str(),
            "true" | "false" | "null" | "yes" | "no" | "on" | "off" | "~"
        )
        && s.parse::<f64>().is_err()
        && s.chars().all(|c| !c.is_control())
}

fn scalar(v: &Value, indent: usize) -> String {
    match v {
        Value::Null => "null".into(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::Object(_) => "{}".into(),
        Value::Array(_) => "[]".into(),
        Value::String(s)
            if s.contains('\n') && s.chars().all(|c| c == '\n' || c == '\t' || !c.is_control()) =>
        {
            let chomp = if s.ends_with('\n') { "" } else { "-" };
            let ind = if s.starts_with(' ') || s.starts_with('\n') {
                "2"
            } else {
                ""
            };
            let mut b = format!("|{ind}{chomp}");
            for line in s.strip_suffix('\n').unwrap_or(s).split('\n') {
                b.push('\n');
                if !line.is_empty() {
                    b.push_str(&pad(indent));
                    b.push_str(line);
                }
            }
            b
        }
        Value::String(s) if plain_ok(s) => s.clone(),
        Value::String(s) => Value::String(s.clone()).to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn writes_readable_yaml() {
        let y = to_yaml(&json!({
            "title": "SQL Injection", "cvss": "CVSS:3.1/AV:N", "n": 3, "empty": "", "flag": "true",
            "description": "Line 1\n\n- item\n", "list": ["a: b", {"k": 1, "j": [1]}], "obj": {}
        }));
        assert_eq!(
            y,
            "title: SQL Injection\ncvss: CVSS:3.1/AV:N\nn: 3\nempty: \"\"\nflag: \"true\"\ndescription: |\n  Line 1\n\n  - item\nlist:\n  - \"a: b\"\n  - k: 1\n    j:\n      - 1\nobj: {}\n"
        );
    }
}
