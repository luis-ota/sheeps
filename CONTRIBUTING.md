# Contributing

The project is in its research and scaffold phase. Describe observable changes
in `CHANGELOG.md` under Unreleased, distinguishing implemented behavior from
proposals. Never include credentials in code, issue reports, or logs.

CI runs on the shared instabox runner. The quality job checks formatting,
Clippy, workspace tests, the chat-proof feature configurations, and workflow
syntax. The runner's free plan has one shared slot, so jobs may wait for other
projects. Coordinate long or repeated runs rather than occupying another job's
slot.

## Releases

There is no qualified release workflow or public installation command yet.
Before publishing the first version, review a dedicated release implementation,
verify the version matches the tag, pass all quality checks, inspect artifacts
and checksums, and smoke-test each claimed platform. Maintain a draft until the
assets and notes are approved. Do not replace existing release assets silently.

Prepare release notes by moving the relevant Unreleased entries under a
versioned heading with its date. Group entries as Added, Changed, Fixed, and
Security when applicable; omit empty groups from published notes. Choose the
version deliberately in a reviewed change; CI must not bump it automatically.
The repository is currently private, so unauthenticated curl installation
cannot be promised. Resolve distribution access before documenting such a URL.
