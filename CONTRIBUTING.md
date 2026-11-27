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

The release workflow is not yet qualified. After review and a successful CI,
update the workspace version and add `## [X.Y.Z]` to the changelog in a
reviewed commit on main. An explicitly approved `vX.Y.Z` tag on that commit
triggers a build; a manual dispatch must select the existing tag. The workflow
verifies that the commit is on main and the tag matches the Cargo version,
runs quality gates, builds Linux x86_64, smoke-tests `--help`, creates a
checksum, and creates a draft. It never publishes the draft. If a release for
the tag already exists, inspect it manually; the workflow will not overwrite
assets. A failed partial draft also requires manual inspection and remediation.

Before publishing, download the assets independently, verify SHA256SUMS and
the packaged files, test installation and execution on a clean compatible
machine, inspect notes and version, and approve each supported platform. The
current build uses the runner's glibc and has no established minimum version;
do not claim a portable glibc baseline until one is measured and tested.
No ARM64, macOS or Windows builds are implemented. Drafts are not latest.

Prepare release notes by moving the relevant Unreleased entries under a
versioned heading with its date. Group entries as Added, Changed, Fixed, and
Security when applicable; omit empty groups from published notes. Choose the
version deliberately in a reviewed change; CI must not bump it automatically.
The repository is currently private and has no published release, so anonymous
installation is unavailable. Do not change visibility without authorization.
