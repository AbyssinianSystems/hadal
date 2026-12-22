# Security policy

## Supported versions

None. Hadal is pre-alpha (shell 0.1, internal feasibility testing). Releases are unsigned test builds that get no security fixes, and the code must not be used to open untrusted files.

## Known weaknesses

Security findings in unreleased code are tracked as ordinary public issues with the `security` label. Adapter sandboxing is a gate before any real engine parses untrusted input.

## Reporting a vulnerability

Report privately through GitHub: the repository's **Security** tab, **Report a vulnerability**. Do not open a public issue for a vulnerability that affects a released build or a fix that has not landed. You will get an answer as time allows; this is a one-person project with no service-level commitment.
