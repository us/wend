const nid = () => ({
  "--paper": "var(--background)",
  "--paper-warm": "var(--muted)",
  "--paper-cool": "var(--secondary)",
  "--paper-deep": "var(--chrome)",
  "--ink": "var(--foreground)",
  "--ink-2": "var(--foreground-2)",
  "--ink-3": "var(--muted-foreground)",
  "--ink-4": "var(--muted-foreground)",
  "--ink-5": "var(--border)",
  "--surface-dark": "var(--chrome)",
  "--border-mid": "var(--input)",
  "--border-strong": "var(--muted-foreground)",
  "--nav-bg": "var(--glass-regular)",
  "--code-bg": "var(--muted)",
  "--code-text": "var(--foreground-2)",
  "--code-border": "var(--border)",
  "--callout-bg": "var(--card)",
  "--callout-border": "var(--input)",
  "--highlight": "var(--fill-2)",
  "--accent-gold": "var(--brand-accent)",
  "--accent-gold-dim": "var(--fill-3)",
  "--accent-blue": "var(--foreground-2)",
  "--accent-green": "var(--foreground-2)",
  "--font-primary": "var(--brand-font-sans)",
  "--font-mono": "ui-monospace, 'SF Mono', SFMono-Regular, Menlo, Consolas, monospace",
  "--t-micro": "var(--dur-hover) var(--ease-out)",
  "--t-fast": "var(--dur-hover) var(--ease-out)",
  "--t-base": "var(--dur-effects) var(--ease-out)",
  "--t-slow": "var(--dur-sheet) var(--ease-sheet)",
});

export default {
  name: "wend",
  description: "Find, read and resume your past coding-agent sessions",
  author: {
    name: "us",
    url: "https://github.com/us",
  },
  navLinks: [
    { label: "Docs", href: "#introduction" },
    { label: "Commands", href: "#commands" },
    { label: "wend cloud", href: "https://wend.usxperiments.com", external: true },
    { label: "GitHub", href: "https://github.com/us/wend", external: true },
  ],
  sidebar: [
    {
      title: "Getting Started",
      children: [
        { title: "Introduction", slug: "introduction" },
        { title: "Install", slug: "install" },
        { title: "Quick start", slug: "quick-start" },
      ],
    },
    {
      title: "Using wend",
      children: [
        { title: "Search", slug: "search" },
        { title: "Show and resume", slug: "show-and-resume" },
        { title: "Recall and recap", slug: "recall-and-recap" },
        { title: "Why is this line here", slug: "why" },
      ],
    },
    {
      title: "Integrations",
      children: [
        { title: "Claude Code plugin", slug: "claude-code-plugin" },
        { title: "Codex and opencode", slug: "codex-and-opencode" },
      ],
    },
    {
      title: "Cloud and privacy",
      children: [
        { title: "wend cloud: getting started", slug: "cloud-getting-started" },
        { title: "Teams and sharing", slug: "teams-and-sharing" },
        { title: "Offload", slug: "offload" },
        { title: "Privacy: what leaves your machine", slug: "privacy" },
      ],
    },
    {
      title: "Reference",
      children: [
        { title: "Commands", slug: "commands" },
        { title: "Troubleshooting", slug: "troubleshooting" },
        { title: "FAQ", slug: "faq" },
      ],
    },
  ],
  defaultPage: "introduction",
  footer: {
    left: "Released under the MIT License",
    right: "Sessions shown on these pages: four. None is yours.",
  },
  // Docs follow the NORMAL IS DEAD house: the template's variables are mapped onto the
  // brand tokens declared in index.html, which switch value with the theme.
  // No scroll reveal, no reading-progress gradient and no skeleton: the house does not
  // animate on load or on scroll.
  features: { scrollReveal: false, readingProgress: false, skeletonLoading: false },
  theme: { light: nid(), dark: nid() },
};
