# Security Policy

## Supported versions

Security fixes go into the latest release and the Nightly build. Please update
to the latest version before reporting.

| Version | Supported |
|---|---|
| Latest release (see [Releases](https://github.com/nhamtrieu/rustman/releases/latest)) | Yes |
| Nightly | Yes |
| Older releases | No |

## Reporting a vulnerability

**Please do not open a public issue for security problems.**

Report them privately through GitHub:

1. Go to the [Security tab](https://github.com/nhamtrieu/rustman/security) of the repository.
2. Click **Report a vulnerability**.
3. Describe the problem, the affected version and OS, and how to reproduce it.
   A proof of concept helps, but do not include real tokens or passwords.

What to expect:

- An acknowledgement within 7 days.
- An assessment and, if the report is confirmed, a plan for the fix.
- A fixed release, and a published security advisory crediting you unless you
  prefer otherwise.

Please give us a reasonable time to release a fix before disclosing the problem
publicly.

## Scope

Examples of what counts as a vulnerability in Rustman:

- Secrets (tokens, passwords, OAuth credentials, client certificate keys)
  leaking into logs, exported files or collection files written to Git.
- Scripts in an imported collection escaping the script sandbox (reading or
  writing local files, running programs).
- TLS certificate checks being skipped when "Enable SSL certificate
  verification" is on.
- The mock server, MCP server or OAuth callback listener being reachable or
  exploitable in a way they should not be.

Not in scope: problems in the APIs you call with Rustman, and behaviour you
turn on explicitly (for example disabling SSL verification, or running the
integrated terminal).
