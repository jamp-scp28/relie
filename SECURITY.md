# Security policy

## Supported versions

Only the latest release on the [Releases page](https://github.com/jamp-scp28/relie/releases) receives security fixes. Please update before reporting.

## Reporting a vulnerability

**Do not open a public issue for a security problem.**

Report it privately through GitHub: go to the repository's **Security** tab and click **Report a vulnerability** ([direct link](https://github.com/jamp-scp28/relie/security/advisories/new)). Include:

- the Relie version (Settings → About, or the installer file name)
- what an attacker can do and what they need (local access, a crafted file, a malicious web page, etc.)
- steps to reproduce, or a proof of concept
- any logs, with secrets and personal data removed

What to expect:

- an acknowledgement within **7 days**
- an assessment and a fix plan, or a reasoned "not a vulnerability", within **30 days**
- credit in the release notes and the advisory, unless you ask to stay anonymous

Please give us a reasonable chance to ship a fix before you disclose publicly.

## In scope

- The Relie desktop app and its local server (`desktop/`, `server/`)
- The bundled plugins and scripts in this repository (`plugins/`, `scripts/`)
- The Windows installers published on the Releases page, including their code signatures

Bugs in third-party agent CLIs, MCP servers or cloud APIs that Relie talks to should go to their own maintainers.

## Code signing

Release binaries are not code-signed yet. Check each download against the `SHA256SUMS.txt` published with its release. If you find a Relie installer that doesn't match those hashes, wasn't published on our Releases page, or behaves maliciously, report it as a vulnerability using the steps above.
