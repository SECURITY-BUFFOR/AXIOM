<p align="center"><a href="https://axiom.securitybuffor.com"><img src=".github/banner.png" alt="AXIOM: pentest reports in Markdown, designed in HTML, delivered as PDF"></a></p>

<p align="center">
  <a href="https://axiom.securitybuffor.com">Website</a> ·
  <a href="https://axiom.securitybuffor.com/docs/">Documentation</a> ·
  <a href="https://axiom.securitybuffor.com/docs/setup/installation/">Installation</a> ·
  <a href="https://axiom.securitybuffor.com/docs/first-report/">Your first report</a>
</p>

<p align="center"><a href="https://github.com/SECURITY-BUFFOR/AXIOM/actions/workflows/ci.yml"><img src="https://github.com/SECURITY-BUFFOR/AXIOM/actions/workflows/ci.yml/badge.svg?branch=main" alt="CI"></a></p>

AXIOM is a platform for writing pentest reports. It is made for security teams who want their findings, evidence and customer
data to stay on servers they control.

![A finding in the editor, with its rating and the text beside its preview](.github/finding.png)

## What it does

- **Findings.** Markdown fields, CVSS 3.1 and 4.0, CWE and affected components, with a library of templates in several languages.
- **Working together.** Several people edit the same finding at once, comment on the exact words and see every earlier version.
- **Report designs.** HTML and CSS with Vue templates become a PDF with a cover, running headers, page numbers and a table of
  contents.
- **Import.** Results of Nessus, Nmap, Burp Suite and OWASP ZAP become findings, matched to your templates. The plugin of
  [SIPHON](https://siphon.securitybuffor.com) brings in the results of phishing campaigns.
- **Encryption.** Projects, notes, files and history are encrypted at rest. Finished projects can be archived so that only several
  people together can open them.
- **Sign-in.** Authenticator apps, security keys, backup codes and single sign-on, with an audit log.
- **Plugins.** Unpack one in the folder `plugins`, name it in `deploy/app.env` and
  [start AXIOM again](https://axiom.securitybuffor.com/docs/plugins/installing/).
- **AI assistant.** It drafts text within your permissions, with a model of your choice.
- **Compatibility.** Report designs and the REST API are compatible with SysReptor.

## Install

You need a Linux server with 2 CPU cores and 4 GB of memory, and Docker 25 or newer with its Compose and buildx plugins. The
script checks Docker first and offers to install it: Debian and Ubuntu often have an older one.

```sh
git clone https://github.com/SECURITY-BUFFOR/AXIOM.git axiom && cd axiom
deploy/install.sh --proxy
```

It asks for the name under which people open AXIOM and for the first superuser, builds the images and starts everything,
with an HTTPS proxy in front. The
[installation guide](https://axiom.securitybuffor.com/docs/setup/installation/) explains certificates, your own reverse proxy,
updates and backups.

## Development

AXIOM is written in Rust and Vue and keeps its data in PostgreSQL and Redis. WeasyPrint makes the PDFs.
[Development](https://axiom.securitybuffor.com/docs/development/) says how to run it on your own machine and how to test it, and
[CHANGELOG.md](CHANGELOG.md) what has changed. [CONTRIBUTING.md](CONTRIBUTING.md) says how to report problems and suggest changes.

Found a vulnerability? Please report it privately, as [SECURITY.md](SECURITY.md) says.

## Licence

AXIOM is free software under the GNU Affero General Public License v3.0 or later, see [LICENSE](LICENSE).

AXIOM is an independent project. It is not affiliated with or endorsed by Syslifters GmbH, the maker of SysReptor. SysReptor is a
trademark of its owner and is named here only to describe compatibility.
