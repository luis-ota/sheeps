# Contributing

The project ships a local Rust workspace (`v0.2.0`) alongside ongoing research
and proposals. Describe observable changes in `CHANGELOG.md` under Unreleased,
distinguishing implemented behavior from proposals. Never include credentials in
code, issue reports, or logs.

## Continuous integration

CI runs on the shared instabox runner (`runs-on: instabox-medium`). Each job gets
a fresh box, and the free plan has one slot shared across projects, so jobs may
wait. Do not start repeated or parallel runs just to rerun a check; push once and
watch the run.

See [How sheeps uses instabox](docs/engineering/instabox.md) for the shared local
queue, pre-push validation recipe, artifact builds, cache experiment and
troubleshooting. The queue helpers live on the owner's workstation; they are not
part of the repository or an installation requirement.

- `CI` runs on pushes to `main` and on pull requests. Work on a feature branch
  is checked by its pull request, so pushing a branch alone does not start a run.
  Pull requests cancel their own older runs; pushes to `main` are never
  cancelled.
- The `quality` job checks formatting, Clippy with `-D warnings`, the workspace
  tests, the chat-proof feature configurations, the installer tests and
  shellcheck, and workflow syntax (actionlint).
- The `package` job builds and packages the Linux x86_64 binary without
  publishing it.

This repository is private today, and the approval option for outside
contributors is offered only for public repositories. Before a repository is
opened to outside contributors, its Actions settings must have **Require
approval for all external contributors** enabled (repository **Settings** >
**Actions** > **General**). Otherwise fork pull requests run on the workspace's
instabox plan without review. Check this setting before making any repository
public; do not change it as part of a code change.

Third-party actions are pinned to full commit SHAs. When updating one, confirm
that the SHA is a commit (not an annotated tag object) and that it is the one the
tag names.

## Releases

Releases are drafts first. A publication is always a separate, reviewed step.

1. Land the version bump and the changelog section in a reviewed change on
   `main`: set `version` in the workspace `Cargo.toml` and add a heading
   `## [X.Y.Z] - YYYY-MM-DD` with at least one bullet under it in
   `CHANGELOG.md`. Choose the version deliberately; CI never bumps it.
2. With that commit on `main`, an approved annotated tag `vX.Y.Z` on that commit
   starts `release.yml`. A manual run (`workflow_dispatch`, from `main`, with the
   existing tag as its `tag` input) is a dry run: it runs the gates and builds the
   bundle, and stops before the `draft` job. Only a tag push creates a draft.
3. The workflow checks that the tag is a stable semver tag, that its commit is in
   the first-parent history of `main`, that it matches the Cargo version, and that
   the changelog section exists with real entries. It runs the quality gates,
   then `scripts/package-linux.sh` builds
   Linux x86_64, smoke-tests `--help`, writes a reproducible archive and
   `SHA256SUMS`, and creates a **draft release** with `--latest=false`. A draft
   is never marked latest, and the workflow never publishes it.
4. If a release already exists for the tag (draft or published), the workflow
   stops. It never replaces assets. A failed partial draft also needs manual
   inspection: delete it deliberately, then rerun.
5. Before publishing, download the assets independently, run
   `sha256sum -c SHA256SUMS`, install with `scripts/`-independent steps on a clean
   Linux x86_64 machine (for example, install into a temporary directory with
   `SHEEPS_INSTALL_DIR`), check the notes, and publish by hand.

### Owner setup before the first release (manual, once)

These are GitHub settings, not code. The repository owner applies them by hand,
and no change in this repository applies them. Status:

- **Tag ruleset "release tags" for `v*`: configured, not enforced on the current
  plan.** Its rules (creation, update and deletion of `v*` tags blocked, and
  non-fast-forward updates too; only the admin can bypass) take effect only on
  GitHub Pro or Team, or once the repository is public. On this private
  repository under the free plan they are not applied. The workflow's
  first-parent check is the only ancestry control: rulesets cannot check it.
- **`release` environment: configured with a `v*` tag policy, not enforced on the
  current plan.** The `draft` job runs in it (`environment: release`). Deployment
  branch and tag policies have the same plan limit as rulesets, so the tag
  restriction does not apply here either.
- **Required reviewers on `release`: not available.** The current plan does not
  support them. When a plan supports them, add the owner as a required reviewer.
- **The real gate today:** the repository has a single collaborator, the owner,
  who creates the tag and publishes the draft by hand. No tag or release is
  published without that manual step, and the workflow never publishes.
- **Approval for outside contributors: not applicable yet.** "Require approval
  for all external contributors" exists only for public repositories. Today
  "Run workflows from fork pull requests" is off on this private repository.
  When the repository becomes public, enable "Require approval for all external
  contributors" in Settings > Actions > General before anyone outside opens a
  pull request.

Check these in the Settings pages before cutting a public release. The workflow
still stops on an existing release for the tag and never publishes.

Current limits: only Linux x86_64 is built (`v0.1.0` and `v0.2.0` target Linux
x86_64 only). No ARM64, macOS or Windows build is implemented or qualified. The
glibc baseline of the binary has not been measured, so no portable glibc version
is claimed. Anonymous installation with `install.sh` works only when the
repository is public and a non-draft release exists; when private or
unpublished, the installer exits with a clear message.
