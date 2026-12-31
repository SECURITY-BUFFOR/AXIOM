//! Nmap XML output (`-oX`): `nmaprun / host / ports / port`.
//!
//! Every port in state `open` becomes a place of the single check `open-services`, so
//! a scan turns into one finding listing all open services. The detected software (service
//! `product`, `version`, `extrainfo`) and the host names are kept as evidence.

use axiom_cvss::Level;
use roxmltree::Node;

use super::{MAX_NAME, MAX_PLACES, ReadError, child, children, short_name};
use crate::builtin::scans::model::{Observation, Place, Tool};
use crate::builtin::scans::text;

pub const CHECK: &str = "open-services";
pub const TITLE: &str = "Open network services";

const DESCRIPTION: &str = "A port scan with Nmap found the network services listed below \
reachable from the scanning position. Every reachable service is part of the attack surface: \
services that are not needed, or that should only be available from internal networks, \
increase the risk of a compromise.";

const REMEDIATION: &str = "Check for every listed service whether it has to be reachable from \
the scanned network. Switch off services that are not needed and restrict access to the \
others with a firewall or the service's own access control. Keep the exposed software up to \
date.";

pub fn read(root: Node) -> Result<Vec<Observation>, ReadError> {
    let mut places = Vec::new();
    for host in children(root, "host") {
        let Some(address) = address(host) else {
            continue;
        };
        let names = child(host, "hostnames")
            .into_iter()
            .flat_map(|h| children(h, "hostname"))
            .filter_map(|h| h.attribute("name"))
            .map(str::to_string);
        let names = text::truncate(&text::unique(names).join(", "), MAX_NAME);
        for port in child(host, "ports")
            .into_iter()
            .flat_map(|p| children(p, "port"))
        {
            let open = child(port, "state").and_then(|s| s.attribute("state")) == Some("open");
            if open {
                places.push(place(&address, &names, port));
            }
            if places.len() > MAX_PLACES {
                return Err(ReadError::TooMany);
            }
        }
    }
    if places.is_empty() {
        return Ok(Vec::new());
    }
    Ok(vec![Observation {
        tool: Tool::Nmap,
        check_ids: vec![CHECK.into()],
        title: TITLE.into(),
        level: Level::Info,
        cvss: None,
        places,
        summary: String::new(),
        description: DESCRIPTION.into(),
        remediation: REMEDIATION.into(),
        references: Vec::new(),
    }])
}

/// IPv4 or IPv6 address of a host (a MAC address only when nothing else is known).
fn address(host: Node) -> Option<String> {
    let all: Vec<(&str, &str)> = children(host, "address")
        .filter_map(|a| {
            Some((
                a.attribute("addr")?,
                a.attribute("addrtype").unwrap_or("ipv4"),
            ))
        })
        .collect();
    all.iter()
        .find(|(_, t)| *t == "ipv4" || *t == "ipv6")
        .or(all.first())
        .map(|(a, _)| short_name(a))
}

fn place(address: &str, names: &str, port: Node) -> Place {
    let proto = port.attribute("protocol").unwrap_or("tcp");
    let portid = port.attribute("portid").unwrap_or("?");
    let service = child(port, "service");
    let attr = |k: &str| {
        service
            .and_then(|s| s.attribute(k))
            .map(str::trim)
            .unwrap_or_default()
            .to_string()
    };
    let mut name = attr("name");
    if attr("tunnel") == "ssl" && !name.is_empty() {
        name = format!("ssl/{name}");
    }
    // IPv6 addresses in brackets, so the port stays recognisable.
    let host = if address.contains(':') {
        format!("[{address}]")
    } else {
        address.to_string()
    };
    let mut location = format!("{host}:{portid}/{proto}");
    if !name.is_empty() {
        location.push_str(&format!(" ({name})"));
    }
    // Shown the way Nmap prints it: product, version, then extra information in parentheses.
    let extra = attr("extrainfo");
    let extra = if extra.is_empty() {
        extra
    } else {
        format!("({extra})")
    };
    let software = [attr("product"), attr("version"), extra]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let mut evidence = Vec::new();
    if !software.is_empty() {
        evidence.push(software);
    }
    if !names.is_empty() {
        evidence.push(format!("host name: {names}"));
    }
    Place {
        location,
        evidence: (!evidence.is_empty()).then(|| text::plain(&evidence.join("; "))),
    }
}

#[cfg(test)]
mod tests {
    use crate::builtin::scans::compose::{Fields, from_issue};
    use crate::builtin::scans::model::{Tool, group};
    use crate::builtin::scans::read::read;
    use axiom_cvss::Level;

    #[test]
    fn many_open_ports_are_read_quickly() {
        let host = |h: usize| {
            let ports: String = (1..=1000)
                .map(|p| format!("<port protocol=\"tcp\" portid=\"{p}\"><state state=\"open\"/><service name=\"s\" product=\"x\"/></port>"))
                .collect();
            format!("<host><address addr=\"10.0.0.{h}\"/><ports>{ports}</ports></host>")
        };
        let file = format!(
            "<nmaprun>{}</nmaprun>",
            (0..20).map(host).collect::<String>()
        );
        let start = std::time::Instant::now();
        let f = read(file.as_bytes()).unwrap();
        assert!(
            f.observations
                .iter()
                .map(|o| o.description.len())
                .sum::<usize>()
                < 10_000
        );
        let issues = group(f.observations);
        assert_eq!(issues[0].locations.len(), 20_000);
        let fields = Fields::new(&axiom_core::design_defaults::default_fields().finding_fields);
        let data = from_issue(&issues[0], &fields);
        assert_eq!(
            data["affected_components"].as_array().unwrap().len(),
            20_000
        );
        assert!(start.elapsed().as_secs() < 5, "{:?}", start.elapsed());
    }

    #[test]
    fn open_services_become_one_issue() {
        let data = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/scans/nmap.xml"
        ))
        .unwrap();
        let f = read(&data).unwrap();
        assert_eq!(f.tool, Tool::Nmap);
        let issues = group(f.observations);
        assert_eq!(issues.len(), 1);
        let i = &issues[0];
        assert_eq!(i.key, "nmap:open-services");
        assert_eq!(i.level, Level::Info);
        assert_eq!(
            i.locations,
            vec![
                "192.0.2.10:22/tcp (ssh)",
                "192.0.2.10:443/tcp (ssl/http)",
                "192.0.2.11:53/udp (domain)",
                "[2001:db8::5]:25/tcp",
            ]
        );
        assert_eq!(
            i.evidence[0],
            (
                "192.0.2.10:22/tcp (ssh)".to_string(),
                "OpenSSH 9.6p1 Ubuntu 3ubuntu13 (Ubuntu Linux; protocol 2.0); host name: gw.example.test".to_string()
            )
        );
        // Closed and filtered ports and down hosts are left out.
        assert!(
            !i.locations
                .iter()
                .any(|l| l.contains(":80/") || l.contains("192.0.2.99"))
        );
    }
}
