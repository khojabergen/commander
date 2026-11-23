# Security policy

Commander is an SSH client that stores passwords, private keys and passphrases, and its MCP server runs commands on saved hosts. A flaw here can expose servers, so please report it privately.

## Reporting a vulnerability

Do not open a public issue, discussion or pull request for a security problem.

Use GitHub's private vulnerability reporting instead: open the **Security** tab of [khojabergen/commander](https://github.com/khojabergen/commander), then **Report a vulnerability**. The report is visible only to the maintainer until a fix is published.

Please include:

- the Commander version and operating system
- what an attacker can do and what they need first (local access, a malicious server, a crafted file or SSH config, an MCP client)
- steps to reproduce, or a proof of concept
- any logs or output, with real hostnames, addresses and secrets removed

## What to expect

Commander is a personal side project, maintained in spare time. Reports are answered on a best-effort basis, with no fixed response time. Confirmed issues are fixed in a new release, and the reporter is credited in the advisory unless they ask not to be.

## Supported versions

Only the latest release gets security fixes. Please check that the problem still exists in it before reporting.
