# Security policy

Code Logins reads, refreshes, and writes Claude Code OAuth credentials. A bug
here can expose an authentication token, so security reports are taken seriously
and handled privately.

## Reporting a vulnerability

**Please do not open a public issue for a security problem.** A public report
against a credential-handling app is a working exploit against everyone running
it, published before there is a fix.

Report it through GitHub's private reporting instead:

- **[Open a private security advisory](https://github.com/CarllosEduardo07/code-logins/security/advisories/new)**

Include what you would put in any bug report — Windows version, app version,
steps — plus what you believe the impact is. A proof of concept helps, but a
clear description of the mechanism is worth more than a script. Portuguese and
English are both fine.

This is a single-maintainer project. There is no guaranteed response time and it
would be dishonest to publish one.

**Never include a real token, credential file, or the contents of
`.credentials.json` in a report.** Redact them. If a bug can only be shown with
real credential material, say so and we will work out how to reproduce it
without sending any.

## Supported versions

Only the latest release.

## What this app does with your tokens

Stated here as well as in the README, because it defines what is and is not a
vulnerability in this project:

- Credentials are read from and written to Claude Code's own credentials file,
  and kept in this app's own vault, `%APPDATA%\code-logins\accounts`, encrypted
  with DPAPI for the Windows user.
- On its first start the app copies the data of CC Logins, if there is any, into
  its own folder. It checks every file, never changes the original, and won't
  run while CC Logins is open. A copy that was interrupted is a folder named
  `%APPDATA%\code-logins.migrating-<number>`; the next start removes it.
- Tokens are sent only to `platform.claude.com` and `api.anthropic.com`. The app
  also asks GitHub whether a newer version exists. There is no server, no
  telemetry, and no cloud sync. Any other network traffic **is** a
  vulnerability, and an urgent one.
- Updates are accepted only when signed with this project's key, for the exact
  version announced.

The code also has macOS and Linux branches. They are neither released nor tested
here, and on Linux the vault is a `0600` file that is not encrypted.

## The installer is unsigned

Releases are not code-signed, so Windows SmartScreen will warn. That is expected
and documented in the README — it is not a vulnerability report, but it does mean
**you should verify what you are running before trusting it with your tokens**.
Building from source is the strongest check available today.
