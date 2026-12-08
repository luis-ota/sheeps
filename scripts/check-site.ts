import { strict as assert } from "node:assert";

// Static checks for the project page. No build step: it only reads the
// committed files under site/ and the Pages workflow.

const pages = [
  { path: "site/index.html", lang: "en" },
  { path: "site/pt-br/index.html", lang: "pt-BR" },
] as const;

const css = await Bun.file("site/style.css").text();
const svg = await Bun.file("site/sheeps-banner.svg").text();
const workflow = await Bun.file(".github/workflows/pages.yml").text();
const script = await Bun.file("site/lang.js").text();

for (const path of ["site/style.css", "site/sheeps-banner.svg", "site/lang.js", "site/pt-br/index.html"]) {
  assert(await Bun.file(path).exists(), `missing ${path}`);
}

// The og:image must be a real PNG (PNG signature and 1200x320 IHDR).
{
  const png = new Uint8Array(await Bun.file("site/sheeps-banner.png").arrayBuffer());
  assert.deepEqual(Array.from(png.slice(0, 8)), [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a], "banner is not a PNG");
  const view = new DataView(png.buffer, png.byteOffset, png.byteLength);
  assert.equal(view.getUint32(16), 1200, "banner width");
  assert.equal(view.getUint32(20), 320, "banner height");
}

// Structural skeleton (tag + class), with text and attribute values removed.
// Both language pages must match exactly so the translations cannot drift.
function skeleton(html: string): string {
  return [...html.matchAll(/<([a-z0-9]+)\b([^>]*)>/gi)]
    .map(([, tag, attrs]) => {
      const cls = attrs.match(/class="([^"]*)"/);
      return `${tag.toLowerCase()}${cls ? `.${cls[1]}` : ""}`;
    })
    .join("\n");
}

const htmls: string[] = [];
for (const page of pages) {
  const html = await Bun.file(page.path).text();
  htmls.push(html);

  assert(html.includes(`<html lang="${page.lang}">`), `${page.path}: wrong html lang`);
  assert(html.includes('rel="alternate" hreflang="en"'), `${page.path}: missing hreflang en`);
  assert(html.includes('rel="alternate" hreflang="pt-BR"'), `${page.path}: missing hreflang pt-BR`);
  assert(html.includes('hreflang="x-default"'), `${page.path}: missing x-default`);
  assert(html.includes('rel="canonical"'), `${page.path}: missing canonical`);
  assert(html.includes('data-lang-hint'), `${page.path}: missing language hint`);
  assert(html.includes('aria-label="language"') || html.includes('aria-label="idioma"'), `${page.path}: missing language switch`);
  assert(!/(src|href)="https?:\/\/[^"]*\.(css|js|svg|png)"/.test(html), `${page.path}: external asset`);
  assert(!/<script(?![^>]*src="[^"]*lang\.js")/.test(html), `${page.path}: unexpected inline script`);

  const ids = new Set([...html.matchAll(/\bid="([^"]+)"/g)].map((match) => match[1]));
  for (const [, target] of html.matchAll(/href="#([^"]+)"/g)) assert(ids.has(target), `${page.path}: missing anchor ${target}`);

  // Visible text and accessible labels stay lowercase in both languages.
  const visibleText = html.replace(/<head>[\s\S]*<\/head>/, "").replace(/<code>[\s\S]*?<\/code>/g, "").replace(/<[^>]*>/g, "");
  assert(!/[A-Z]/.test(visibleText), `${page.path}: visible text must be lowercase`);
  for (const [, value] of html.matchAll(/aria-label="([^"]+)"/g)) {
    assert(!/[A-Z]/.test(value), `${page.path}: uppercase accessible label: ${value}`);
  }

  assert(html.includes('<pre class="accessory flower">   ▄▀▄</pre>'), `${page.path}: flower must match sheep.rs`);
  assert(html.includes('role="group" aria-label='), `${page.path}: terminal scene needs a role for its label`);
  assert(!html.includes("’"), `${page.path}: use straight apostrophes`);
  assert(
    html.includes("curl -fsSL https://raw.githubusercontent.com/luis-ota/sheeps/main/install.sh | sh"),
    `${page.path}: missing quick install command`,
  );
  assert(html.includes("v0.2.0"), `${page.path}: missing v0.2.0 release version`);
  assert(!/no release has been published yet|nenhuma release foi publicada ainda/i.test(html), `${page.path}: stale release wording`);
  assert(!/no installer is promised|instalador prometido/.test(html), `${page.path}: stale installer wording`);
  assert(html.includes("sheeps-banner.png") && html.includes('property="og:image:width"'), `${page.path}: og:image must be the png`);
  assert.equal((html.match(/class="face"/g) ?? []).length, 4, `${page.path}: expected four faces`);
}

assert.equal(skeleton(htmls[0]), skeleton(htmls[1]), "en and pt-BR pages must share the same structure");

assert(css.includes("html{scroll-behavior:auto}"));
assert(!css.includes("flower-top"), "dead flower-top css must stay removed");
assert(css.includes("@media(prefers-reduced-motion:no-preference){html{scroll-behavior:smooth}}"));
assert(svg.includes('x="7" y="2" width="1"'));
assert(svg.includes('x="2" y="1" width="1"'));
assert(svg.includes('x="5" y="1" width="1"'));
assert(!svg.includes("herdr executa"));
assert(!/\bfetch\(|XMLHttpRequest|document\.write|innerHTML/.test(script), "lang.js must stay dependency-free and static");

// Pages guard: a private repository must never reach upload or deploy.
assert.equal((workflow.match(/github\.event\.repository\.private == false/g) ?? []).length, 2);
assert.equal((workflow.match(/\.private == false and \.visibility == "public"/g) ?? []).length, 3);
assert(workflow.includes("persist-credentials: false"));

console.log("site static checks passed");
