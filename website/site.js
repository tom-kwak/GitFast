// gf website: install-command copy, OS detection, the hero's agents, the screenshot tabs, docs table of contents.
(() => {
  const RELEASE = "https://github.com/tom-kwak/GitFast/releases/latest/download";
  const COMMANDS = {
    unix: { prompt: "$", text: `curl -fsSL ${RELEASE}/install.sh | bash`, label: "macOS · Git Bash" },
    ps: { prompt: "PS>", text: `irm ${RELEASE}/install.ps1 | iex`, label: "Windows PowerShell" },
  };
  const isWindows = /Windows|Win64|Win32/i.test(navigator.userAgent) ||
    (navigator.userAgentData && /Windows/i.test(navigator.userAgentData.platform || ""));
  let current = localStorage.getItem("gf-os") || (isWindows ? "ps" : "unix");
  if (!COMMANDS[current]) current = "unix";

  const COPY_ICON = '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" aria-hidden="true"><rect x="5.5" y="5.5" width="8" height="8" rx="1.5"/><path d="M10.5 3.5v-.5a1.5 1.5 0 0 0-1.5-1.5H4A1.5 1.5 0 0 0 2.5 3v5A1.5 1.5 0 0 0 4 9.5h.5"/></svg>';
  const DONE_ICON = '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.8" aria-hidden="true"><path d="M3 8.5l3.2 3L13 4.5"/></svg>';

  const toast = document.createElement("div");
  toast.className = "toast";
  toast.setAttribute("role", "status");
  document.body.appendChild(toast);
  let toastTimer;
  function showToast(html) {
    toast.innerHTML = html;
    toast.classList.add("show");
    clearTimeout(toastTimer);
    toastTimer = setTimeout(() => toast.classList.remove("show"), 2200);
  }

  async function copyText(text) {
    try {
      await navigator.clipboard.writeText(text);
      return true;
    } catch {
      const ta = document.createElement("textarea");
      ta.value = text;
      ta.style.position = "fixed";
      ta.style.opacity = "0";
      document.body.appendChild(ta);
      ta.select();
      const ok = document.execCommand("copy");
      ta.remove();
      return ok;
    }
  }

  // Every .install-line holds one command: its own data-cmd, or the page-wide OS choice.
  function lineCommand(line) {
    return COMMANDS[line.dataset.cmd || current];
  }

  function render() {
    document.querySelectorAll("[data-install]").forEach((box) => {
      box.querySelectorAll(".install-tabs button").forEach((b) => {
        b.setAttribute("aria-pressed", String(b.dataset.os === current));
      });
    });
    document.querySelectorAll(".install-line").forEach((line) => {
      const cmd = lineCommand(line);
      line.querySelector(".prompt").textContent = cmd.prompt;
      line.querySelector("code").textContent = cmd.text;
    });
  }

  async function copyFrom(line) {
    const cmd = lineCommand(line);
    if (!(await copyText(cmd.text))) return;
    const btn = line.querySelector(".copy");
    btn.dataset.state = "done";
    btn.innerHTML = `${DONE_ICON}Copied`;
    line.classList.add("flash");
    showToast(`Copied. Paste it into ${cmd === COMMANDS.ps ? "PowerShell" : "Terminal or Git Bash"}`);
    setTimeout(() => {
      btn.dataset.state = "";
      btn.innerHTML = `${COPY_ICON}Copy`;
      line.classList.remove("flash");
    }, 1800);
  }

  document.querySelectorAll(".install-line").forEach((line) => {
    if (!line.querySelector(".copy")) {
      line.insertAdjacentHTML(
        "beforeend",
        `<button class="copy" type="button" aria-label="Copy install command">${COPY_ICON}Copy</button>`,
      );
    }
    line.querySelector(".copy").addEventListener("click", () => copyFrom(line));
  });

  document.querySelectorAll("[data-install] .install-tabs button").forEach((b) => {
    b.addEventListener("click", () => {
      current = b.dataset.os;
      localStorage.setItem("gf-os", current);
      render();
    });
  });

  // Download page: mark the card for this machine's OS.
  document.querySelectorAll("[data-platform]").forEach((card) => {
    if (card.dataset.platform === (isWindows ? "windows" : "macos")) {
      card.classList.add("detected");
      const tag = card.querySelector(".tag");
      if (tag) tag.textContent = "detected";
    }
  });

  // `c` copies the first install command on screen, like a key in the app.
  document.addEventListener("keydown", (e) => {
    if (e.key !== "c" || e.metaKey || e.ctrlKey || e.altKey) return;
    if (/INPUT|TEXTAREA|SELECT/.test(document.activeElement.tagName)) return;
    if (String(window.getSelection())) return;
    const lines = [...document.querySelectorAll(".install-line")];
    const visible = lines.find((l) => {
      const r = l.getBoundingClientRect();
      return r.bottom > 0 && r.top < innerHeight;
    });
    copyFrom(visible || lines[0]);
  });

  render();

  // Nav border once the page scrolls.
  const nav = document.querySelector(".nav");
  const onScroll = () => nav && nav.classList.toggle("scrolled", scrollY > 8);
  addEventListener("scroll", onScroll, { passive: true });
  onScroll();

  // The screenshots become tabs; without this script they are all shown.
  document.querySelectorAll("[data-tour]").forEach((tour) => {
    const shots = [...tour.querySelectorAll(".shot")];
    const bar = document.createElement("div");
    bar.className = "tour-tabs";
    bar.setAttribute("role", "tablist");
    bar.setAttribute("aria-label", "Screens");
    const tabs = shots.map((shot, i) => {
      const tab = document.createElement("button");
      tab.type = "button";
      tab.id = `tour-tab-${i}`;
      tab.textContent = shot.dataset.tab;
      tab.setAttribute("role", "tab");
      shot.id = `tour-${i}`;
      shot.setAttribute("role", "tabpanel");
      shot.setAttribute("aria-labelledby", tab.id);
      tab.setAttribute("aria-controls", shot.id);
      tab.addEventListener("click", () => show(i));
      bar.append(tab);
      return tab;
    });
    const show = (at) => tabs.forEach((tab, i) => {
      tab.setAttribute("aria-selected", String(i === at));
      tab.tabIndex = i === at ? 0 : -1;
      shots[i].hidden = i !== at;
    });
    bar.addEventListener("keydown", (e) => {
      const step = { ArrowRight: 1, ArrowLeft: -1 }[e.key];
      if (!step) return;
      const next = (tabs.indexOf(document.activeElement) + step + tabs.length) % tabs.length;
      show(next);
      tabs[next].focus();
    });
    tour.prepend(bar);
    tour.classList.add("js");
    show(0);
  });

  // The hero's agents go on working, one card at a time.
  const live = document.querySelector("[data-live]");
  if (live && !matchMedia("(prefers-reduced-motion: reduce)").matches) {
    const TURNS = [
      [["asking", "npm test"], ["working", "npm test"], ["done", "All checkout tests pass"], ["working", "Edit src/checkout.ts"]],
      [["working", "Edit src/search.ts"], ["done", "Search ignores case now"], ["working", "Read src/catalog.ts"], ["asking", "npm run build"]],
      [["done", "Added dark colors to the theme"], ["working", "Edit src/theme.css"], ["asking", "npm run lint"], ["working", "npm run lint"]],
    ];
    const cards = [...live.querySelectorAll(".card")];
    const at = cards.map(() => 0);
    let turn = 0;
    setInterval(() => {
      if (document.hidden) return;
      const i = turn++ % cards.length;
      at[i] = (at[i] + 1) % TURNS[i].length;
      const [state, text] = TURNS[i][at[i]];
      cards[i].dataset.state = state;
      cards[i].querySelector("p span").textContent = text;
    }, 1800);
  }

  // Docs: highlight the section being read.
  const toc = document.querySelector(".toc");
  if (toc) {
    const links = new Map([...toc.querySelectorAll("a")].map((a) => [a.getAttribute("href").slice(1), a]));
    const heads = [...links.keys()].map((id) => document.getElementById(id)).filter(Boolean);
    const spy = () => {
      let active = heads[0];
      for (const h of heads) if (h.getBoundingClientRect().top < 160) active = h;
      links.forEach((a) => a.classList.remove("active"));
      if (active) links.get(active.id).classList.add("active");
    };
    addEventListener("scroll", spy, { passive: true });
    spy();
  }
})();
