# Project page

A dependency-free static site. Serve the `site/` directory locally with any static file server; no build or external assets are required. The banner is copied from `docs/assets/sheeps-banner.svg`. The terminal faces follow `docs/assets/sheep-faces.sh` and `crates/sheeps/src/tui/sheep.rs`. The activity scene is illustrative, not a screenshot.

## Publication at launch

Do not change repository visibility or enable Pages before the owner authorizes launch. The workflow skips both artifact upload and deployment while the repository is private, and only accepts `main` pushes, the `public` event, or a manual dispatch on `main`. It uses the shared `instabox-medium` runner. No Pages environment is entered by a skipped deploy job.

After approval and once the repository is public:

1. Ensure this workflow has been merged to the default branch and select **Settings → Pages → Build and deployment → GitHub Actions**. No custom domain is needed.
2. GitHub supports the [`public` event](https://docs.github.com/en/actions/reference/workflows-and-actions/events-that-trigger-workflows#public) when a private repository becomes public, provided the workflow exists on the default branch. If Pages was not configured in time or the run fails, trigger the workflow manually on `main` or push a new commit to `main`.
3. Watch the Actions run to completion and verify `https://luis-ota.github.io/sheeps/`, navigation, assets, and links. See [GitHub's custom workflow documentation](https://docs.github.com/en/pages/getting-started-with-github-pages/using-custom-workflows-with-github-pages).
4. The page uses relative local asset paths for the `/sheeps/` base. Update the absolute Open Graph image URL if the repository owner or name changes.

The integration owner should add a link to the project page from the root README only after coordinating with the release branch. Recheck feature status and the source quickstart when merging; add an installer command only when the release workflow actually publishes and verifies one.

The workflow checks current repository visibility through the read-only GitHub API before checkout, before upload, and before deployment. An API error or a response other than public stops the job. These checks cannot eliminate the time-of-check/time-of-use window: do not change visibility while a Pages run is in progress. The event guard skips the deployment job and environment for events recorded while private; an event recorded as public can enter the environment before the deploy step rechecks current visibility.
