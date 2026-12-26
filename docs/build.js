// Writes the published site: one indexable HTML page per topic. Usage: bun docs/build.js <outdir>
import { cpSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { parseMarkdown } from "./js/markdown.js";
import { footerHtml, navHtml, sidebarHtml, themeCss } from "./js/templates.js";
import config from "./site.config.js";

const SITE = "https://usxperiments.com/wend/";
const ROOT = new URL(SITE).pathname;
const DESCRIPTION_LIMIT = 160;
const DESCRIPTION_MINIMUM = 50;

const source = import.meta.dirname;
const template = readFileSync(join(source, "index.html"), "utf8");
const pages = config.sidebar.flatMap((section) => section.children);
const slugs = new Set(pages.map((page) => page.slug));

// The default page lives at the root; its own folder only points there.
const pagePath = (slug) => (slug === config.defaultPage ? "" : `${slug}/`);
const pageHref = (slug) => ROOT + pagePath(slug);

function renderArticle(slug) {
  const markdown = readFileSync(join(source, "docs", `${slug}.md`), "utf8");
  return parseMarkdown(markdown).replace(/<a href="#([^"]+)">/g, (link, target) =>
    slugs.has(target) ? `<a href="${pageHref(target)}">` : link
  );
}

function describe(article) {
  const paragraph = article.match(/<p>([\s\S]*?)<\/p>/)?.[1] ?? "";
  const text = paragraph
    .replace(/<br>/g, " ")
    .replace(/<[^>]+>/g, "")
    .replace(/\s+/g, " ")
    .trim();
  if (text.length <= DESCRIPTION_LIMIT) return text;
  // A lone "No." or other short opener says nothing in a search result.
  const ends = [...text.matchAll(/[.!?](?=\s|$)/g)].map((match) => match.index + 1)
    .filter((end) => end >= DESCRIPTION_MINIMUM);
  const end = ends.findLast((i) => i <= DESCRIPTION_LIMIT) ?? ends[0] ?? text.length;
  return text.slice(0, end);
}

const escapeAttribute = (text) =>
  text.replace(/&/g, "&amp;").replace(/"/g, "&quot;").replace(/</g, "&lt;");

// Fails the build when the template changes shape, instead of publishing a half-filled page.
function replace(html, pattern, value) {
  if (!pattern.test(html)) throw new Error(`index.html: nothing matches ${pattern}`);
  return html.replace(pattern, (_, before = "", after = "") => before + value + after);
}

function setMeta(html, attribute, name, value) {
  const pattern = new RegExp(`(<meta ${attribute}="${name}" content=")[^"]*(")`);
  return replace(html, pattern, escapeAttribute(value));
}

// The root keeps the hand-written title and description of index.html.
function setHead(html, slug, title, article) {
  const url = SITE + pagePath(slug);
  html = replace(html, /(<link rel="canonical" href=")[^"]*(")/, url);
  html = setMeta(html, "property", "og:url", url);
  if (slug === config.defaultPage) return html;

  const fullTitle = `${title} | ${config.name}`;
  const description = describe(article);
  html = replace(html, /(<title>)[^<]*(<\/title>)/, escapeAttribute(fullTitle));
  html = setMeta(html, "name", "description", description);
  for (const [attribute, prefix] of [["property", "og"], ["name", "twitter"]]) {
    html = setMeta(html, attribute, `${prefix}:title`, fullTitle);
    html = setMeta(html, attribute, `${prefix}:description`, description);
  }
  return html;
}

function renderPage({ slug, title }) {
  const article = renderArticle(slug);
  let html = setHead(template, slug, title, article);
  html = html.replace(/(href|src)="(favicon\.svg|css\/|js\/)/g, `$1="${ROOT}$2`);
  // Without JavaScript nothing can open a collapsed sidebar group.
  html = replace(
    html,
    /()(?=<\/head>)()/,
    `<style>${themeCss()}</style>\n<noscript><style>.sidebar-group-children { max-height: none; }</style></noscript>\n`
  );
  html = replace(html, /(<a href=")#(" class="logo">)/, ROOT);
  html = replace(html, /(<nav class="navbar-links">)(<\/nav>)/, navHtml(pageHref));
  html = replace(html, /(<nav id="sidebar-nav">)(<\/nav>)/, sidebarHtml(slug, pageHref));
  html = replace(html, /(<footer class="footer">)[\s\S]*?(<\/footer>)/, footerHtml());
  html = replace(html, /(<article id="article")(>)/, ` data-slug="${slug}"`);
  return replace(html, /(<article [^>]*>)(<\/article>)/, article);
}

function write(path, content) {
  mkdirSync(dirname(path), { recursive: true });
  writeFileSync(path, content);
}

if (!process.argv[2]) throw new Error("usage: bun docs/build.js <outdir>");
const outdir = resolve(process.argv[2]);

cpSync(source, outdir, { recursive: true, filter: (path) => path !== import.meta.filename });

for (const page of pages) {
  const html = renderPage(page);
  write(join(outdir, page.slug, "index.html"), html);
  if (page.slug === config.defaultPage) write(join(outdir, "index.html"), html);
}

const urls = pages.map((page) => `  <url><loc>${SITE}${pagePath(page.slug)}</loc></url>`);
write(
  join(outdir, "sitemap.xml"),
  `<?xml version="1.0" encoding="UTF-8"?>\n<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">\n${urls.join("\n")}\n</urlset>\n`
);
console.log(`built ${pages.length} pages into ${outdir}`);
