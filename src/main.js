(() => {
  const { invoke } = window.__TAURI__.core;
  const { listen } = window.__TAURI__.event;
  const dialog = window.__TAURI__.dialog;
  const appWindow = window.__TAURI__.window.getCurrentWindow();

  const $ = (id) => document.getElementById(id);

  const els = {
    setup: $("setup-view"), run: $("run-view"), done: $("done-view"),
    winList: $("window-list"), refresh: $("refresh-windows"),
    outDir: $("out-dir"), browse: $("browse"), bookName: $("book-name"),
    method: $("method"), clickRow: $("click-row"), pickSpot: $("pick-spot"),
    spotStatus: $("spot-status"), delay: $("delay"), maxPages: $("max-pages"),
    split: $("split"), trim: $("trim"), trimRow: $("trim-row"),
    trimTop: $("trim-top"), trimBottom: $("trim-bottom"),
    trimLeft: $("trim-left"), trimRight: $("trim-right"),
    makePdf: $("make-pdf"), makeTxt: $("make-txt"), start: $("start"), stop: $("stop"),
    progress: $("progress"), setupError: $("setup-error"), openSettings: $("open-settings"),
    doneTitle: $("done-title"), doneSummary: $("done-summary"),
    openFolder: $("open-folder"), again: $("again"),
  };

  let clickSpot = null; // {dx, dy}
  let lastFolder = null;

  // ---------- settings persistence ----------
  const SETTINGS_KEY = "booksnapper-settings";

  function saveSettings() {
    const s = {
      outDir: els.outDir.value,
      method: els.method.value,
      delay: els.delay.value,
      split: els.split.checked,
      trim: els.trim.checked,
      trimTop: els.trimTop.value,
      trimBottom: els.trimBottom.value,
      trimLeft: els.trimLeft.value,
      trimRight: els.trimRight.value,
      makePdf: els.makePdf.checked,
      makeTxt: els.makeTxt.checked,
    };
    localStorage.setItem(SETTINGS_KEY, JSON.stringify(s));
  }

  function loadSettings() {
    try {
      const s = JSON.parse(localStorage.getItem(SETTINGS_KEY) || "{}");
      if (s.outDir) els.outDir.value = s.outDir;
      if (s.method) els.method.value = s.method;
      if (s.delay) els.delay.value = s.delay;
      els.split.checked = !!s.split;
      els.trim.checked = !!s.trim;
      if (s.trimTop !== undefined) els.trimTop.value = s.trimTop;
      if (s.trimBottom !== undefined) els.trimBottom.value = s.trimBottom;
      if (s.trimLeft !== undefined) els.trimLeft.value = s.trimLeft;
      if (s.trimRight !== undefined) els.trimRight.value = s.trimRight;
      if (s.makePdf !== undefined) els.makePdf.checked = !!s.makePdf;
      if (s.makeTxt !== undefined) els.makeTxt.checked = !!s.makeTxt;
    } catch (_) { /* first run */ }
    syncVisibility();
  }

  function syncVisibility() {
    els.clickRow.hidden = els.method.value !== "click";
    els.trimRow.hidden = !els.trim.checked;
  }

  // ---------- window list ----------
  async function refreshWindows() {
    const keep = els.winList.value;
    let wins;
    try {
      wins = await invoke("list_windows");
    } catch (e) {
      failWithSettingsShortcut(String(e));
      return;
    }
    wins.sort((a, b) => {
      const key = (t) => {
        t = t.toLowerCase();
        if (t.includes("kindle")) return 0;
        if (t.endsWith("books")) return 1; // Apple Books
        return 2;
      };
      return key(a.title) - key(b.title) || a.title.localeCompare(b.title);
    });
    els.winList.innerHTML = "";
    for (const w of wins) {
      const opt = document.createElement("option");
      opt.value = String(w.windowId);
      opt.textContent = w.title;
      els.winList.appendChild(opt);
    }
    if (keep && [...els.winList.options].some((o) => o.value === keep)) {
      els.winList.value = keep;
    }
  }

  // ---------- views ----------
  function show(view) {
    els.setup.hidden = view !== "setup";
    els.run.hidden = view !== "run";
    els.done.hidden = view !== "done";
  }

  function fail(msg) {
    els.setupError.textContent = msg;
    els.setupError.hidden = false;
  }

  // When a permission is missing, offer a one-click jump to the right
  // System Settings pane instead of making the user hunt for it.
  function failWithSettingsShortcut(msg) {
    fail(msg);
    const m = msg.toLowerCase();
    let pane = null;
    let label = "";
    if (m.includes("accessibility")) {
      pane = "accessibility";
      label = "Open Accessibility Settings";
    } else if (m.includes("screen recording")) {
      pane = "screen";
      label = "Open Screen Recording Settings";
    }
    if (pane) {
      els.openSettings.textContent = label;
      els.openSettings.onclick = () => invoke("open_privacy_settings", { pane });
      els.openSettings.hidden = false;
    } else {
      els.openSettings.hidden = true;
    }
  }

  // ---------- pick click spot ----------
  els.pickSpot.addEventListener("click", async () => {
    const windowId = parseInt(els.winList.value, 10);
    if (!windowId) { fail("Pick the book window first (step 1)."); return; }
    els.setupError.hidden = true;
    let n = 5;
    els.spotStatus.textContent =
      "Move your mouse over the Next-Page spot and hold it there... 5";
    const timer = setInterval(() => {
      n -= 1;
      if (n > 0) {
        els.spotStatus.textContent =
          `Move your mouse over the Next-Page spot and hold it there... ${n}`;
      }
    }, 1000);
    try {
      const [dx, dy] = await invoke("pick_click_spot", { windowId });
      clickSpot = { dx, dy };
      els.spotStatus.textContent = `Spot saved ✓ (${dx}, ${dy} inside the window)`;
    } catch (e) {
      clickSpot = null;
      els.spotStatus.textContent = String(e);
    } finally {
      clearInterval(timer);
    }
  });

  // ---------- start / stop ----------
  els.start.addEventListener("click", async () => {
    els.setupError.hidden = true;
    els.openSettings.hidden = true;

    const windowId = parseInt(els.winList.value, 10);
    if (!windowId) { fail("Pick the book window in step 1."); return; }
    if (!els.outDir.value) { fail("Choose a folder to save into (step 2)."); return; }
    if (els.method.value === "click" && !clickSpot) {
      fail("You chose “Clicking a spot” — use the Pick-the-spot button first.");
      return;
    }

    const delaySec = parseFloat(els.delay.value) || 1.5;
    const args = {
      windowId,
      outDir: els.outDir.value,
      book: els.bookName.value.trim() || "Book",
      method: els.method.value,
      clickDx: clickSpot ? clickSpot.dx : 0,
      clickDy: clickSpot ? clickSpot.dy : 0,
      delayMs: Math.max(300, Math.round(delaySec * 1000)),
      maxPages: parseInt(els.maxPages.value, 10) || 0,
      split: els.split.checked,
      trimTop: els.trim.checked ? parseInt(els.trimTop.value, 10) || 0 : 0,
      trimBottom: els.trim.checked ? parseInt(els.trimBottom.value, 10) || 0 : 0,
      trimLeft: els.trim.checked ? parseInt(els.trimLeft.value, 10) || 0 : 0,
      trimRight: els.trim.checked ? parseInt(els.trimRight.value, 10) || 0 : 0,
      makePdf: els.makePdf.checked,
      makeTxt: els.makeTxt.checked,
    };

    saveSettings();
    try {
      await invoke("start_capture", { args });
    } catch (e) {
      failWithSettingsShortcut(String(e));
      return;
    }
    els.progress.textContent = "Starting…";
    show("run");
    await appWindow.minimize();
  });

  els.stop.addEventListener("click", () => invoke("stop_capture"));

  // ---------- events from the engine ----------
  listen("capture-progress", (ev) => {
    els.progress.textContent = ev.payload.message;
  });

  const REASONS = {
    end: "Reached the end of the book.",
    stopped: "Stopped early (Esc or the Stop button).",
    limit: "Reached the page limit you set.",
  };

  listen("capture-done", async (ev) => {
    const d = ev.payload;
    lastFolder = d.folder;
    els.doneTitle.innerHTML = "&#9989; Done!";
    let text = `Saved ${d.pages} page${d.pages === 1 ? "" : "s"}. ` +
      (REASONS[d.reason] || "");
    if (d.pdf && d.txt) text += " A combined PDF and a text file of the book are in the folder too.";
    else if (d.pdf) text += " A combined PDF is in the folder too.";
    else if (d.txt) text += " A text file of the book is in the folder too.";
    if (d.note) text += " " + d.note;
    els.doneSummary.textContent = text;
    show("done");
    await appWindow.unminimize();
    await invoke("activate_self");
    await appWindow.setFocus();
  });

  listen("capture-error", async (ev) => {
    lastFolder = null;
    els.doneTitle.innerHTML = "&#9888;&#65039; Something went wrong";
    els.doneSummary.textContent = String(ev.payload);
    show("done");
    await appWindow.unminimize();
    await invoke("activate_self");
    await appWindow.setFocus();
  });

  // ---------- snap the book window to the left half ----------
  $("snap-left").addEventListener("click", async () => {
    const windowId = parseInt(els.winList.value, 10);
    if (!windowId) { fail("Pick the book window first (step 1)."); return; }
    els.setupError.hidden = true;
    try {
      await invoke("snap_left", { windowId });
      await invoke("snap_self_right");
    } catch (e) {
      failWithSettingsShortcut(String(e));
    }
  });

  // ---------- trim guides (test picture + draggable lines) ----------
  const modal = $("trim-modal");
  const timg = $("trim-img");
  const shades = {
    top: $("shade-top"), bottom: $("shade-bottom"),
    left: $("shade-left"), right: $("shade-right"),
  };
  const lines = {
    top: $("line-top"), bottom: $("line-bottom"),
    left: $("line-left"), right: $("line-right"),
  };
  let nat = { w: 1, h: 1 };          // real size of the test picture
  let trims = { top: 0, bottom: 0, left: 0, right: 0 }; // in real pixels
  const MIN_KEEP = 50;               // never let the kept area collapse

  const clamp = (v, lo, hi) => Math.min(Math.max(v, lo), Math.max(lo, hi));

  function layoutGuides() {
    const dw = timg.clientWidth, dh = timg.clientHeight;
    const s = dw / nat.w; // display px per real px
    const yT = trims.top * s, yB = dh - trims.bottom * s;
    const xL = trims.left * s, xR = dw - trims.right * s;
    shades.top.style.cssText = `top:0;left:0;width:${dw}px;height:${yT}px`;
    shades.bottom.style.cssText = `top:${yB}px;left:0;width:${dw}px;height:${dh - yB}px`;
    shades.left.style.cssText = `top:${yT}px;left:0;width:${xL}px;height:${yB - yT}px`;
    shades.right.style.cssText = `top:${yT}px;left:${xR}px;width:${dw - xR}px;height:${yB - yT}px`;
    lines.top.style.top = (yT - 7) + "px";
    lines.bottom.style.top = (yB - 7) + "px";
    lines.left.style.left = (xL - 7) + "px";
    lines.right.style.left = (xR - 7) + "px";
    $("trim-readout").textContent =
      `Trimming — top ${trims.top}, bottom ${trims.bottom}, ` +
      `left ${trims.left}, right ${trims.right} pixels`;
  }

  function startDrag(which, ev) {
    ev.preventDefault();
    const rect = timg.getBoundingClientRect();
    const s = nat.w / rect.width; // real px per display px
    const move = (e) => {
      if (which === "top") {
        trims.top = clamp(Math.round((e.clientY - rect.top) * s),
          0, nat.h - trims.bottom - MIN_KEEP);
      } else if (which === "bottom") {
        trims.bottom = clamp(Math.round((rect.bottom - e.clientY) * s),
          0, nat.h - trims.top - MIN_KEEP);
      } else if (which === "left") {
        trims.left = clamp(Math.round((e.clientX - rect.left) * s),
          0, nat.w - trims.right - MIN_KEEP);
      } else {
        trims.right = clamp(Math.round((rect.right - e.clientX) * s),
          0, nat.w - trims.left - MIN_KEEP);
      }
      layoutGuides();
    };
    const up = () => {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
    };
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
  }

  for (const which of ["top", "bottom", "left", "right"]) {
    lines[which].addEventListener("pointerdown", (e) => startDrag(which, e));
  }

  $("trim-preview").addEventListener("click", async () => {
    const windowId = parseInt(els.winList.value, 10);
    if (!windowId) { fail("Pick the book window first (step 1)."); return; }
    els.setupError.hidden = true;
    let shot;
    try {
      shot = await invoke("capture_preview", { windowId });
    } catch (e) {
      failWithSettingsShortcut(String(e));
      return;
    }
    await appWindow.setFocus(); // taking the shot fronted the book window
    nat = { w: shot.w, h: shot.h };
    trims = {
      top: parseInt(els.trimTop.value, 10) || 0,
      bottom: parseInt(els.trimBottom.value, 10) || 0,
      left: parseInt(els.trimLeft.value, 10) || 0,
      right: parseInt(els.trimRight.value, 10) || 0,
    };
    timg.onload = layoutGuides;
    timg.src = "data:image/png;base64," + shot.b64;
    modal.hidden = false;
  });

  $("trim-use").addEventListener("click", () => {
    els.trimTop.value = trims.top;
    els.trimBottom.value = trims.bottom;
    els.trimLeft.value = trims.left;
    els.trimRight.value = trims.right;
    els.trim.checked = true;
    syncVisibility();
    saveSettings();
    modal.hidden = true;
  });

  $("trim-cancel").addEventListener("click", () => { modal.hidden = true; });

  // ---------- misc wiring ----------
  els.refresh.addEventListener("click", refreshWindows);
  els.method.addEventListener("change", () => { syncVisibility(); saveSettings(); });
  els.trim.addEventListener("change", () => { syncVisibility(); saveSettings(); });
  els.split.addEventListener("change", saveSettings);
  els.makePdf.addEventListener("change", saveSettings);
  els.makeTxt.addEventListener("change", saveSettings);
  els.delay.addEventListener("change", saveSettings);

  els.browse.addEventListener("click", async () => {
    const dir = await dialog.open({ directory: true, title: "Where should the pages go?" });
    if (dir) { els.outDir.value = dir; saveSettings(); }
  });

  els.openFolder.addEventListener("click", () => {
    if (lastFolder) invoke("open_folder", { path: lastFolder });
  });

  els.again.addEventListener("click", async () => {
    show("setup");
    await refreshWindows();
  });

  // ---------- boot ----------
  loadSettings();
  refreshWindows();
})();
