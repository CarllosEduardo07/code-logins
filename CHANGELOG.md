# Changelog

All notable changes to Code Logins are recorded here.

Format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/); versioning
follows [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

The public contract is the on-disk shape — the account vault layout, the settings
file, and the usage-history database schema — plus the supported Windows versions. A
breaking change to any of those bumps the major version.

## [Unreleased]

Nothing yet.

## [1.1.0] - 2026-12-27

### Added

- **Choose which account comes 1st, 2nd and 3rd.** Settings, under Auto-switch, now has a numbered list of
  your accounts: drag one to its place, or use the arrow keys on its handle. It is there even with
  auto-switch off. The new Order button on Home goes straight to it, and so does search.
- If the rule chosen for auto-switch ignores that order, the list says so and offers "My order".

### Changed

- The language button at the top of the window shows 文A instead of a globe.
- The "My order" rule is described as what it does: it picks the first available account in your list.

## [1.0.0] - 2026-12-27

The first release of Code Logins, for Windows 10 and 11.

### Added

- **Your accounts come along from CC Logins.** The first start copies its accounts, settings and usage
  history, checks every file, and leaves the original as it was. If the copy fails or is interrupted,
  nothing changes and the next start tries again.
- **It won't run next to CC Logins.** Two apps renewing the same logins sign each other out, so Code
  Logins asks you to quit CC Logins first.
- **Portuguese and English everywhere**: the window, the widget, the tray, notifications and the
  installer. The app follows the computer's language until you pick one, in Settings or with the globe
  at the top of the window, and changes without a restart.
- A new icon.

### Changed

- Where Claude Code is can be set with `CODE_LOGINS_CLAUDE_BIN`. `CC_LOGINS_CLAUDE_BIN` still works.

### Fixed

- A spending limit typed the Brazilian way, such as "200,00", was read as 20000.
- An account could go on showing 100% used long after its 5-hour limit had refilled. The app now reads
  usage again soon after a limit refills, and until then its windows show no number for that limit.
- A crash or power cut in the middle of a switch or a login renewal could lose that login.
- Changing a setting could bring back percentages, or even the account, from hours before.
- Changing settings several times in a row sent a request each time, which made Claude refuse the
  next ones and left the numbers old for up to half an hour.

### Security

- Updated the list of trusted certificate authorities. The previous one still accepted leaked emSign
  certificates (RUSTSEC-2026-0381).
- An update is accepted only when it was signed for the exact version it announces, so an old release
  can't be passed off as a new one.

[Unreleased]: https://github.com/CarllosEduardo07/code-logins/compare/v1.1.0...HEAD
[1.1.0]: https://github.com/CarllosEduardo07/code-logins/compare/v1.0.0...v1.1.0
[1.0.0]: https://github.com/CarllosEduardo07/code-logins/releases/tag/v1.0.0
