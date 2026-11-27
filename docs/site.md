# Project page

A dependency-free static site in `site/`. Serve the `site/` directory with any static file server; no build step or external asset is required. The banner is derived from `docs/assets/sheeps-banner.svg` but is not an exact copy; see [Banner](#banner). The terminal faces follow `docs/assets/sheep-faces.sh` and `crates/sheeps/src/tui/sheep.rs`. The activity scene is illustrative, not a screenshot.

## Files

| Path | Purpose |
|---|---|
| `site/index.html` | English page. Source of truth for content and structure. |
| `site/pt-br/index.html` | Brazilian Portuguese page. Same structure, translated text. |
| `site/lang.js` | Optional language hint and persisted choice. Under 60 lines, no dependencies. |
| `site/style.css` | All styles, including the reduced-motion rules. |
| `site/sheeps-banner.svg` | Banner and favicon. Derived from the repository asset with the edits described below. |
| `site/sheeps-banner.png` | Open Graph image (1200×320), rasterized from `site/sheeps-banner.svg` with headless Chromium. Social platforms do not reliably render SVG previews. |
| `scripts/check-site.ts` | Static checks, run with `bun run scripts/check-site.ts` (in the instabox queue). |
| `.github/workflows/pages.yml` | Publication workflow with the private-repository guard. |

## Banner

`site/sheeps-banner.svg` starts from `docs/assets/sheeps-banner.svg` and differs from it on purpose:

- The eye and shadow rectangles of the pixel faces were corrected to whole cells, and the third row of the face (`x=7`) was fixed, so the geometry matches the 8×3 faces in `crates/sheeps/src/tui/sheep.rs`.
- The visible text was translated to lowercase English (`research phase` became `early preview`, to match the page's status wording; `herdr executa · sheeps decide` became `herdr executes · sheeps decides`). The `title` and `desc` elements were lowercased too.

`site/sheeps-banner.png` is generated from the SVG with `chromium --headless=new --window-size=1200,320 --screenshot`. Regenerate it whenever the SVG changes; the Pages workflow and `scripts/check-site.ts` both require it to exist and to be a 1200×320 PNG. No image is generated with a model.

## Languages

English is the default and the source of truth. Strings live directly in each page's HTML: there is no translation file and no build step.

To add a language, for example `es` with the directory `site/es/`:

1. Copy `site/index.html` to `site/es/index.html`. Keep every tag, class and `id` unchanged; translate only text, `aria-label` values, `title`, `description` and `og:*` content.
2. Set `<html lang="es">` and the `lang` attribute of the language links and hint to the BCP 47 tag, for example `es`.
3. Use relative asset paths from the subdirectory: `../style.css`, `../lang.js` and `../sheeps-banner.svg`.
4. Add a language link to the `lang-switch` navigation in **every** page, with `data-lang-choice` and `aria-current="true"` on the current language only.
5. Add `<link rel="alternate" hreflang="...">` tags for every language, including the new one, to every page. Keep `x-default` pointing at English. The `og:url`, `canonical` and `hreflang` URLs are absolute.
6. Add the new page to `pages`, `skeleton` and the `pages.yml` file check, then run the check script.

### How the language choice works

- There are no redirects, cookies or analytics.
- If the browser's first preferred language is Portuguese on the English page (or English on the Portuguese page), `lang.js` reveals a dismissible hint. It only suggests the other page.
- Choosing a language in the switcher, following the hint, or dismissing the hint stores the value under `localStorage["sheeps-lang"]`. A stored value suppresses the hint. Storage errors are ignored, and the page works without it.

### Writing rules

- Visible text and accessible labels are lowercase in both languages, following the project's lowercase surface rule. The check script enforces this for visible text and `aria-label` values.
- Keep product names, commands, URLs and file names as they are: `sheeps`, `herdr`, `herdr-core`, `bento`, `mimosa`, `cargo run`, `apache-2.0`.
- Keep the terminal scene identical across languages, including the faces, the accessories and the flower line `   ▄▀▄`, which matches `sheep.rs`. Translate natural-language labels inside the scene; keep command-like labels in English.
- Do not change the wording of status labels unless the project's status changes. Each feature must keep its honest status in both languages (implemented, experimental, proposed).

## Publication at launch

Do not change repository visibility or enable Pages before the owner authorizes launch. The workflow skips both artifact upload and deployment while the repository is private. It only accepts `main` pushes, the `public` event, or a manual dispatch on `main`. It uses the shared `instabox-medium` runner. A skipped deploy job never enters the `github-pages` environment.

After approval and once the repository is public:

1. Ensure this workflow has been merged to the default branch and select **Settings → Pages → Build and deployment → GitHub Actions**. No custom domain is needed.
2. GitHub supports the [`public` event](https://docs.github.com/en/actions/reference/workflows-and-actions/events-that-trigger-workflows#public) when a private repository becomes public, provided the workflow exists on the default branch. If Pages was not configured in time or the run fails, trigger the workflow manually on `main` or push a new commit to `main`.
3. Watch the Actions run to completion and verify `https://luis-ota.github.io/sheeps/` and `https://luis-ota.github.io/sheeps/pt-br/`, navigation, assets and links. See [GitHub's custom workflow documentation](https://docs.github.com/en/pages/getting-started-with-github-pages/using-custom-workflows-with-github-pages).
4. The pages use relative local asset paths, so they work under the `/sheeps/` base. Update the absolute Open Graph image, canonical and `hreflang` URLs if the repository owner or name changes.

The integration owner should add a link to the project page from the root README only after coordinating with the release branch. Recheck feature status and the source quickstart when merging; add an installer command only when the release workflow actually publishes and verifies one.

The workflow checks current repository visibility through the read-only GitHub API before checkout, before upload and before deployment. An API error or a response other than public stops the job. These checks cannot eliminate the time-of-check/time-of-use window: do not change visibility while a Pages run is in progress. The event guard skips the deployment job and environment for events recorded while private. An event recorded as public can enter the environment before the deploy step rechecks current visibility.
