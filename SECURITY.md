# Security policy

## Report a vulnerability

Please report it privately: open **Security → [Report a vulnerability](https://github.com/SECURITY-BUFFOR/AXIOM/security/advisories/new)**
in this repository. Do not open a public issue.

Include

- the version (`docker compose exec axiom axiom --version` in the folder `deploy`) and the plugins that are switched on;
- the steps to reproduce it, best on a new installation with invented data;
- what an attacker gains.

Leave out findings, names and files of real customers, also in screenshots and logs.

We confirm receipt within three working days, then agree with you on a fix and a date for making it public. If you like, we name
you in the release.

## Supported versions

The latest version gets security fixes. `deploy/update.sh` installs it.

## What we want to hear about

Everything that lets somebody

- read or change projects, notes, templates or files without the right to do so;
- get around the sign-in, a second factor or the encryption;
- run code on the server or in the browser of others, also through an imported file, a report design or a plugin;
- open an archived project without enough key holders.

Test only installations of your own. [Security](https://axiom.securitybuffor.com/docs/security/) describes what AXIOM protects
and how, and lists the advisories about dependencies that we have reviewed.
