//! First-party plugins compiled into AXIOM.
//!
//! | Name | Former name (accepted for one release) | Purpose |
//! |------|----------------------------------------|---------|
//! | `scanimport` | | Nessus, Nmap, Burp Suite and OWASP ZAP results as findings |
//! | `numbering` | `projectnumber` | sequential project numbers as tags |
//! | `mdexport` | `markdownexport` | report as Markdown (ZIP) |
//! | `hooks` | `webhooks` | signed HTTP callbacks for domain events |
//! | `branding` | `customizetheme` | name, logo, icon, login message, colours |

use std::sync::Arc;

use crate::registry::BuiltinPlugin;

pub mod branding;
pub mod common;
pub mod hooks;
pub mod mdexport;
pub mod numbering;
pub mod scans;

/// Every builtin plugin of this build (enabled through `ENABLED_PLUGINS` like any other).
pub fn all() -> Vec<Arc<dyn BuiltinPlugin>> {
    vec![
        Arc::new(scans::ScanImport),
        Arc::new(numbering::Numbering),
        Arc::new(mdexport::MarkdownExport),
        Arc::new(hooks::Hooks::default()),
        Arc::new(branding::Branding),
    ]
}
