// Page chrome as strings, shared by the browser and docs/build.js so there is one copy.
// `href(slug)` differs between the two: a fragment in the preview, a real URL when built.
import config from "../site.config.js";

export function navHtml(href) {
  return config.navLinks
    .map((link) => {
      const external = link.external ? ' target="_blank" rel="noopener"' : "";
      const url = link.href.startsWith("#") ? href(link.href.slice(1)) : link.href;
      return `<a href="${url}"${external}>${link.label}</a>`;
    })
    .join("");
}

export function sidebarHtml(currentSlug, href) {
  return config.sidebar
    .map((section, i) => {
      const isOpen = section.children.some((c) => c.slug === currentSlug);
      return `
        <div class="sidebar-section">
          <button class="sidebar-group-toggle ${isOpen ? "open" : ""}" data-section="${section.title}" aria-expanded="${isOpen}" aria-controls="sidebar-group-${i}">
            ${section.title}
            <span class="chevron">&#9654;</span>
          </button>
          <div class="sidebar-group-children ${isOpen ? "open" : ""}" id="sidebar-group-${i}">
            ${section.children
              .map(
                (child) => `
              <a href="${href(child.slug)}" class="sidebar-link ${child.slug === currentSlug ? "active" : ""}">${child.title}</a>
            `
              )
              .join("")}
          </div>
        </div>
      `;
    })
    .join("");
}

export function footerHtml() {
  const authorName = config.author?.name || "us";
  const authorUrl = config.author?.url || "https://github.com/us";
  const githubLink = config.navLinks?.find((l) => l.href?.includes("github.com"))?.href;

  return `
    <div class="footer-col">
      <span class="footer-project">${config.name}</span>
      <span class="footer-license">${config.footer?.left || ""}</span>
    </div>
    <div class="footer-col footer-col-right">
      ${githubLink ? `<a href="${githubLink}" target="_blank" rel="noopener">GitHub</a>` : ""}
      <a href="${authorUrl}" target="_blank" rel="noopener">Created by ${authorName}</a>
      <span class="footer-license">${config.footer?.right || ""}</span>
    </div>
  `;
}

// The stylesheet's variables are only mapped here, so a page needs this to look right.
export function themeCss() {
  return ["light", "dark"]
    .filter((mode) => config.theme?.[mode])
    .map((mode) => {
      const rules = Object.entries(config.theme[mode])
        .map(([prop, val]) => `  ${prop}: ${val};\n`)
        .join("");
      return `[data-theme="${mode}"] {\n${rules}}\n`;
    })
    .join("");
}
