<h1 align="center">
  <a href="https://axiom.securitybuffor.com"><img src="docs/assets/axiom-banner.svg" alt="AXIOM" width="100%"></a>
</h1>

<h4 align="center">Write pentest reports in Markdown, design them in HTML, deliver them as PDF, on your own servers.</h4>

<div align="center">

[![Website](https://img.shields.io/badge/website-axiom.securitybuffor.com-0b7a80?style=flat-square)](https://axiom.securitybuffor.com)
[![Version](https://img.shields.io/badge/version-1.0.0-0b7a80?style=flat-square)](CHANGELOG.md)
[![Built with Rust](https://img.shields.io/badge/built_with-Rust-b7410e?style=flat-square)](Cargo.toml)
[![GitHub stars](https://img.shields.io/github/stars/SECURITY-BUFFOR/AXIOM?style=flat-square&color=e3b341)](https://github.com/SECURITY-BUFFOR/AXIOM/stargazers)
[![Repo size](https://img.shields.io/github/repo-size/SECURITY-BUFFOR/AXIOM?style=flat-square&color=6e7681)](https://github.com/SECURITY-BUFFOR/AXIOM)

</div>

<div align="center">
  <a href="https://axiom.securitybuffor.com">Website</a> •
  <a href="docs/README.md">Documentation</a> •
  <a href="docs/install.md">Installation</a> •
  <a href="docs/designs.md">Report designs</a> •
  <a href="docs/migration-from-sysreptor.md">Migrating from SysReptor</a> •
  <a href="docs/api.md">REST API</a>
</div>

---

AXIOM is a pentest reporting platform for security teams who want their findings, evidence and
customer data to stay on infrastructure they control.

✍️ Write findings and report sections in Markdown, with colleagues editing at the same time<br>
🎨 Design the report in HTML and CSS, with live preview<br>
📄 Render it to PDF with running headers, page numbers and a table of contents<br>
🔒 Keep everything encrypted at rest, with MFA, SSO and an audit log<br>
🧩 Extend it with plugins, scan imports and an AI assistant that works inside your permissions

<h3 align="center">📐 Bring your SysReptor designs</h3>

AXIOM reads and writes the same design format as SysReptor (`projecttypes/v2`, and `v1` on
import), uses the same Vue template syntax and lays out pages with WeasyPrint, so an existing
SysReptor design imports as is and renders the same report. Projects, finding templates and notes
import too, and scripts written against the SysReptor REST API work after you change the base URL
and the token. The [migration guide](docs/migration-from-sysreptor.md) walks through it.

<br>

## Getting started

- 🚀 [Install AXIOM](docs/install.md) on a Linux host with Docker:

  ```sh
  git clone https://github.com/SECURITY-BUFFOR/AXIOM.git axiom && cd axiom
  deploy/install.sh --host axiom.example.com
  ```

- 📚 Read the [documentation](docs/README.md), starting with [report designs](docs/designs.md)
- 🔁 Moving over? Follow [Migrating from SysReptor](docs/migration-from-sysreptor.md)
- 🛠️ Working on AXIOM itself? See [Development](docs/development.md)
- 🛡️ Found a vulnerability? Report it privately as described in [SECURITY.md](SECURITY.md)

## Licence

AXIOM is free software under the GNU Affero General Public License v3.0 or later, see
[LICENSE](LICENSE).

<br>

<sub>AXIOM is an independent project. It is not affiliated with or endorsed by Syslifters GmbH,
the maker of SysReptor. SysReptor is a trademark of its owner and is named here only to describe
compatibility.</sub>
