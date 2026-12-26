import { searchEngine } from "./search.js";
import config from "../site.config.js";
import { parseMarkdown } from "./markdown.js";
import { footerHtml, navHtml, sidebarHtml, themeCss } from "./templates.js";

const features = Object.assign(
  { scrollReveal: true, codeCopyButtons: true, readingProgress: true, skeletonLoading: true },
  config.features || {}
);

// docs/build.js marks its pages with the slug whose article is already in the HTML.
const builtSlug = document.getElementById("article").dataset.slug;
const siteRoot = new URL("..", import.meta.url).pathname;
const slugs = new Set(config.sidebar.flatMap((s) => s.children.map((c) => c.slug)));

function pageHref(slug) {
  if (!builtSlug) return `#${slug}`;
  return slug === config.defaultPage ? siteRoot : `${siteRoot}${slug}/`;
}

function markdownUrl(slug) {
  return new URL(`../docs/${slug}.md`, import.meta.url);
}

// ========== Render Navbar ==========
function renderNavbar() {
  // Logo: image or text
  const logoEl = document.querySelector(".logo");
  if (config.logo) {
    logoEl.innerHTML = `<img src="${config.logo}" alt="${config.name}" class="logo-img" />`;
  } else {
    logoEl.textContent = config.name;
  }

  document.title = config.description
    ? `${config.name} | ${config.description}`
    : config.name;

  document.querySelector(".navbar-links").innerHTML = navHtml(pageHref);

  // Profile link (author branding)
  const profileLink = document.getElementById("profile-link");
  if (profileLink && config.author?.url) {
    profileLink.href = config.author.url;
    profileLink.textContent = config.author.name || "us";
    profileLink.title = config.author.url;
  }

  document.querySelector(".footer").innerHTML = footerHtml();
}

// ========== Apply Custom Theme ==========
function applyThemeOverrides() {
  if (!config.theme) return;

  const style = document.createElement("style");
  style.textContent = themeCss();
  document.head.appendChild(style);
  // Overrides may change --paper, so re-sync the browser chrome color.
  document
    .querySelector('meta[name="theme-color"]')
    ?.setAttribute(
      "content",
      getComputedStyle(document.documentElement).getPropertyValue("--paper").trim()
    );
}

// ========== Strip markdown for search indexing ==========
// Keeps code text and in-word - and _ so flags and env vars (--live, WEND_DB,
// older-than) stay searchable. Syntax characters become spaces so words never glue.
function stripMarkdown(md) {
  const text = /^\s*</.test(md)
    ? md.replace(/<(style|script)[\s\S]*?<\/\1>/gi, " ").replace(/<[^>]+>/g, " ")
    : md;
  return text
    .replace(/^\s*```.*$/gm, " ")
    .replace(/!?\[([^\]]*)\]\([^)]*\)/g, "$1")
    .replace(/`/g, "")
    .replace(/^\s*(?:#{1,6}|>|[-*+]|\d+\.)\s+/gm, "")
    .replace(/^\s*(?:-{3,}|\*{3,}|[\s|:-]+)$/gm, " ")
    .replace(/[*|]/g, " ")
    .replace(/\s+/g, " ")
    .trim();
}

// ========== Sidebar ==========
function renderSidebar() {
  document.getElementById("sidebar-nav").innerHTML = sidebarHtml(getCurrentSlug(), pageHref);
  bindSidebar();
}

function bindSidebar() {
  const nav = document.getElementById("sidebar-nav");

  // Toggle section collapse
  nav.querySelectorAll(".sidebar-group-toggle").forEach((btn) => {
    // Set here, not in the markup, so the groups stay usable without JavaScript.
    btn.nextElementSibling.inert = !btn.classList.contains("open");
    btn.addEventListener("click", () => {
      const open = btn.classList.toggle("open");
      btn.setAttribute("aria-expanded", open);
      btn.nextElementSibling.classList.toggle("open", open);
      btn.nextElementSibling.inert = !open;
    });
  });

  // Close sidebar on mobile when clicking a link
  nav.querySelectorAll(".sidebar-link").forEach((link) => {
    link.addEventListener("click", () => {
      if (window.innerWidth <= 768) {
        closeSidebar();
      }
    });
  });
}

// ========== Skeleton Loading ==========
function showContentSkeleton() {
  if (!features.skeletonLoading) return;
  const article = document.getElementById("article");
  article.innerHTML = `
    <div class="skeleton" style="width:45%;height:32px;margin-bottom:20px"></div>
    <div class="skeleton" style="width:100%;height:14px;margin-bottom:10px"></div>
    <div class="skeleton" style="width:92%;height:14px;margin-bottom:10px"></div>
    <div class="skeleton" style="width:78%;height:14px;margin-bottom:28px"></div>
    <div class="skeleton" style="width:55%;height:24px;margin-bottom:16px"></div>
    <div class="skeleton" style="width:100%;height:14px;margin-bottom:10px"></div>
    <div class="skeleton" style="width:85%;height:14px;margin-bottom:10px"></div>
    <div class="skeleton" style="width:96%;height:14px;margin-bottom:28px"></div>
    <div class="skeleton" style="width:100%;height:120px;margin-bottom:20px"></div>
  `;
}

// ========== Code Copy Buttons ==========
function addCodeCopyButtons(container) {
  if (!features.codeCopyButtons) return;
  container.querySelectorAll("pre").forEach((pre) => {
    pre.style.position = "relative";
    const btn = document.createElement("button");
    btn.className = "code-copy-btn";
    btn.textContent = "COPY";
    btn.setAttribute("aria-label", "Copy code");
    btn.addEventListener("click", () => {
      const code = pre.querySelector("code");
      navigator.clipboard.writeText(code ? code.textContent : pre.textContent);
      btn.textContent = "COPIED";
      btn.classList.add("copied");
      setTimeout(() => {
        btn.textContent = "COPY";
        btn.classList.remove("copied");
      }, 2000);
    });
    pre.appendChild(btn);
  });
}

// ========== Scroll Reveal ==========
function initScrollReveal() {
  if (!features.scrollReveal) return;
  const observer = new IntersectionObserver(
    (entries) => {
      entries.forEach((entry) => {
        if (entry.isIntersecting) {
          entry.target.classList.add("revealed");
          observer.unobserve(entry.target);
        }
      });
    },
    { threshold: 0.15 }
  );

  document.querySelectorAll(".reveal").forEach((el) => observer.observe(el));
}

function applyRevealToContent(container) {
  if (!features.scrollReveal) return;
  container.querySelectorAll("h1, h2, h3, pre, blockquote, table, img").forEach((el, i) => {
    el.classList.add("reveal");
    el.style.transitionDelay = `${Math.min(i * 40, 200)}ms`;
  });
  initScrollReveal();
}

// ========== Reading Progress ==========
function initReadingProgress() {
  if (!features.readingProgress) return;
  const bar = document.getElementById("reading-progress");
  if (!bar) return;

  const content = document.getElementById("content");
  const update = () => {
    const scrollTop = window.scrollY;
    const docHeight = content.scrollHeight - window.innerHeight;
    const progress = docHeight > 0 ? Math.min(scrollTop / docHeight, 1) : 0;
    bar.style.width = `${progress * 100}%`;
    bar.style.opacity = progress > 0.01 ? "1" : "0";
  };

  window.addEventListener("scroll", update, { passive: true });
  update();
}

// ========== Routing ==========
function getCurrentSlug() {
  return builtSlug || window.location.hash.slice(1) || config.defaultPage;
}

function getPageTitle(slug) {
  for (const section of config.sidebar) {
    const found = section.children.find((c) => c.slug === slug);
    if (found) return found.title;
  }
  return slug;
}

async function loadPage(slug) {
  const article = document.getElementById("article");

  showContentSkeleton();

  try {
    const response = await fetch(markdownUrl(slug));
    if (!response.ok) throw new Error("Not found");
    const md = await response.text();
    article.innerHTML = parseMarkdown(md);
    addCodeCopyButtons(article);
    applyRevealToContent(article);
  } catch {
    article.innerHTML = `
      <h1>Page Not Found</h1>
      <p>The page <code>${slug}</code> could not be found.</p>
      <p><a href="#${config.defaultPage}">Go to ${getPageTitle(config.defaultPage)}</a></p>
    `;
  }

  document.title = `${getPageTitle(slug)} | ${config.name}`;
  renderSidebar();
  window.scrollTo(0, 0);
}

// ========== Mobile Sidebar ==========
const hamburger = document.getElementById("hamburger");
const sidebar = document.getElementById("sidebar");
const overlay = document.getElementById("overlay");

const mobileQuery = window.matchMedia("(max-width: 768px)");

// A closed drawer is only translated off screen, so make it inert for Tab;
// an open one makes the page behind it inert.
function syncSidebarInert() {
  const drawerOpen = mobileQuery.matches && sidebar.classList.contains("open");
  sidebar.inert = mobileQuery.matches && !drawerOpen;
  document.querySelectorAll(".content, .footer").forEach((el) => {
    el.inert = drawerOpen;
  });
}

function setSidebar(open) {
  if (!open && sidebar.contains(document.activeElement)) hamburger.focus();
  sidebar.classList.toggle("open", open);
  overlay.classList.toggle("active", open);
  hamburger.classList.toggle("active", open);
  hamburger.setAttribute("aria-expanded", open);
  syncSidebarInert();
}

const openSidebar = () => setSidebar(true);
const closeSidebar = () => setSidebar(false);

hamburger.addEventListener("click", () => {
  sidebar.classList.contains("open") ? closeSidebar() : openSidebar();
});

document.addEventListener("keydown", (e) => {
  if (e.key === "Escape" && sidebar.classList.contains("open") && !searchEngine.modal.open) {
    closeSidebar();
  }
});

mobileQuery.addEventListener("change", () => {
  // Leaving the mobile layout also resets the open drawer.
  if (!mobileQuery.matches) closeSidebar();
  else syncSidebarInert();
});
syncSidebarInert();

overlay.addEventListener("click", closeSidebar);

// ========== Search Indexing ==========
async function buildSearchIndex() {
  const pages = [];

  for (const section of config.sidebar) {
    for (const child of section.children) {
      try {
        const response = await fetch(markdownUrl(child.slug));
        if (!response.ok) continue;
        const md = await response.text();
        pages.push({
          title: child.title,
          url: pageHref(child.slug),
          content: stripMarkdown(md),
        });
      } catch {
        // Skip pages that can't be fetched
      }
    }
  }

  searchEngine.buildIndex(pages);
}

// ========== Init ==========
// Links from before every topic had its own URL look like /wend/#slug.
function redirectFragmentUrl() {
  const slug = window.location.hash.slice(1);
  const onRoot = [siteRoot, `${siteRoot}index.html`].includes(window.location.pathname);
  if (!onRoot || !slugs.has(slug)) return false;
  window.location.replace(pageHref(slug));
  return true;
}

function initBuiltPage() {
  if (redirectFragmentUrl()) return;
  window.addEventListener("hashchange", redirectFragmentUrl);
  bindSidebar();
  addCodeCopyButtons(document.getElementById("article"));
}

function initPreview() {
  renderNavbar();
  applyThemeOverrides();
  loadPage(getCurrentSlug());

  window.addEventListener("hashchange", () => {
    // A heading anchor scrolls within the page; it is not another page.
    const hash = window.location.hash.slice(1);
    if (!slugs.has(hash) && document.getElementById(hash)) return;
    loadPage(getCurrentSlug());
  });
}

function init() {
  if (builtSlug) initBuiltPage();
  else initPreview();
  initReadingProgress();
  buildSearchIndex();
}

init();
