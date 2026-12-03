class SearchEngine {
  constructor() {
    this.index = [];
    this.modal = document.getElementById("search-modal");
    this.input = document.getElementById("search-input");
    this.results = document.getElementById("search-results");
    this.trigger = document.getElementById("search-trigger");
    this.status = document.getElementById("search-status");
    this.opener = null;
    this.selectedIndex = -1;

    this.bindEvents();
  }

  bindEvents() {
    this.trigger.addEventListener("click", () => this.open());

    document.addEventListener("keydown", (e) => {
      if ((e.ctrlKey || e.metaKey) && e.key === "k") {
        e.preventDefault();
        this.open();
      }
    });

    // Backdrop click: the dialog fills the viewport, so a click on it itself is outside the panel.
    this.modal.addEventListener("click", (e) => {
      if (e.target === this.modal) this.close();
    });

    // Fires for Esc, close() and result selection alike.
    this.modal.addEventListener("close", () => {
      this.input.value = "";
      this.results.innerHTML = "";
      this.status.textContent = "";
      this.setExpanded(false);
      (this.opener?.isConnected ? this.opener : this.trigger).focus();
      this.opener = null;
    });

    this.input.addEventListener("input", () => {
      this.selectedIndex = -1;
      this.search(this.input.value);
    });

    this.input.addEventListener("keydown", (e) => {
      const items = this.results.querySelectorAll(".search-result-item");
      if (e.key === "ArrowDown") {
        e.preventDefault();
        this.selectedIndex = Math.min(
          this.selectedIndex + 1,
          items.length - 1
        );
        this.updateSelection(items);
      } else if (e.key === "ArrowUp") {
        e.preventDefault();
        this.selectedIndex = Math.max(this.selectedIndex - 1, 0);
        this.updateSelection(items);
      } else if (e.key === "Enter" && items.length) {
        e.preventDefault();
        items[Math.max(this.selectedIndex, 0)].click();
      }
    });
  }

  updateSelection(items) {
    items.forEach((item, i) => {
      const selected = i === this.selectedIndex;
      item.classList.toggle("selected", selected);
      item.setAttribute("aria-selected", selected);
    });
    const active = items[this.selectedIndex];
    if (active) this.input.setAttribute("aria-activedescendant", active.id);
    else this.input.removeAttribute("aria-activedescendant");
    items[this.selectedIndex]?.scrollIntoView({ block: "nearest" });
  }

  open() {
    if (this.modal.open) return;
    const active = document.activeElement;
    this.opener = active && active !== document.body ? active : this.trigger;
    this.input.value = "";
    this.results.innerHTML = "";
    this.selectedIndex = -1;
    this.modal.showModal();
  }

  close() {
    this.modal.close();
  }

  setExpanded(expanded) {
    this.input.setAttribute("aria-expanded", expanded);
    if (!expanded) this.input.removeAttribute("aria-activedescendant");
  }

  buildIndex(pages) {
    this.index = pages.map((page) => ({
      title: page.title,
      slug: page.slug,
      content: page.content.toLowerCase(),
      rawContent: page.content,
    }));
  }

  search(query) {
    if (!query.trim()) {
      this.results.innerHTML = "";
      this.status.textContent = "";
      this.setExpanded(false);
      return;
    }

    const terms = query.toLowerCase().trim().split(/\s+/);
    const matches = [];

    for (const page of this.index) {
      const allMatch = terms.every((term) => page.content.includes(term));
      if (!allMatch) continue;

      const snippet = this.getSnippet(page.rawContent, terms[0]);
      matches.push({
        title: page.title,
        slug: page.slug,
        snippet,
      });
    }

    this.renderResults(matches, terms);
  }

  getSnippet(content, term) {
    const lower = content.toLowerCase();
    const idx = lower.indexOf(term.toLowerCase());
    if (idx === -1) return content.slice(0, 120) + "...";

    const start = Math.max(0, idx - 50);
    const end = Math.min(content.length, idx + 80);
    let snippet = content.slice(start, end);

    if (start > 0) snippet = "..." + snippet;
    if (end < content.length) snippet += "...";

    return snippet;
  }

  // Escapes the text, wrapping term matches in <mark>. Splitting on one combined
  // regex keeps entities intact and never marks inside an existing <mark>.
  highlightTerms(text, terms) {
    const pattern = [...terms]
      .sort((a, b) => b.length - a.length)
      .map((t) => t.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"))
      .join("|");
    const escape = (s) =>
      s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");
    return text
      .split(new RegExp(`(${pattern})`, "gi"))
      .map((part, i) => (i % 2 ? `<mark>${escape(part)}</mark>` : escape(part)))
      .join("");
  }

  renderResults(matches, terms) {
    this.status.textContent = matches.length ? "" : "No results found.";
    this.setExpanded(matches.length > 0);
    this.results.innerHTML = matches
      .map(
        (match, i) => `
      <div class="search-result-item" role="option" aria-selected="false" id="search-opt-${i}" data-slug="${match.slug}">
        <div class="search-result-title">${this.highlightTerms(match.title, terms)}</div>
        <div class="search-result-snippet">${this.highlightTerms(match.snippet, terms)}</div>
      </div>
    `
      )
      .join("");

    this.results.querySelectorAll(".search-result-item").forEach((item) => {
      item.addEventListener("click", () => {
        window.location.hash = item.dataset.slug;
        this.close();
      });
    });
  }
}

const searchEngine = new SearchEngine();
export { searchEngine };
