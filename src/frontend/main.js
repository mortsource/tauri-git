// #region Setup and state
const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;
const { getCurrentWindow } = window.__TAURI__.window;
const { open: openDialog } = window.__TAURI__.dialog;
const autostart = window.__TAURI__.autostart;

const MAX_WEEKS = 53;
const MIN_CELL = 10;
const MAX_CELL = 22;
const COMMITS_MIN = 96; // px reserved below the calendar for the day's commit list
const REFRESH_MS = 15 * 60 * 1000;
const MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

let data = null;
let selected = null; // ISO date of the day being viewed; null follows today
let weeks = MAX_WEEKS;
let roots = []; // scan folders: [{ path, exists }]
let promptedForFolder = false;
// #endregion

// #region Dates and counts
const pad = (n) => String(n).padStart(2, "0");
const isoDate = (d) => `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
const addDays = (d, n) => new Date(d.getFullYear(), d.getMonth(), d.getDate() + n);

function parseIso(s) {
    const [y, m, d] = s.split("-").map(Number);
    return new Date(y, m - 1, d);
}

const countOn = (iso) => (data.days[iso] || []).length;

function level(count, max) {
    if (count === 0) return 0;
    const ratio = count / max;
    if (ratio <= 0.25) return 1;
    if (ratio <= 0.5) return 2;
    if (ratio <= 0.75) return 3;
    return 4;
}

function streak(today) {
    let d = countOn(isoDate(today)) ? today : addDays(today, -1);
    let n = 0;
    while (countOn(isoDate(d))) {
        n++;
        d = addDays(d, -1);
    }
    return n;
}
// #endregion

// #region Rendering
function renderHeatmap() {
    const today = parseIso(data.today);
    const start = addDays(today, -today.getDay() - (weeks - 1) * 7);
    const max = Math.max(1, ...Object.values(data.days).map((c) => c.length));
    const viewing = selected || data.today;

    const grid = document.getElementById("grid");
    const months = document.getElementById("months");
    grid.replaceChildren();
    months.replaceChildren();

    let lastMonth = -1;
    let lastLabelCol = -3;
    for (let week = 0; week < weeks; week++) {
        const weekStart = addDays(start, week * 7);
        if (weekStart.getMonth() !== lastMonth) {
            lastMonth = weekStart.getMonth();
            if (week - lastLabelCol >= 3) {
                const label = document.createElement("span");
                label.textContent = MONTHS[lastMonth];
                if (weeks - week < 3) {
                    label.style.gridColumn = `${week + 1} / -1`;
                    label.style.justifySelf = "end";
                } else {
                    label.style.gridColumn = week + 1;
                }
                months.appendChild(label);
                lastLabelCol = week;
            }
        }
        for (let dow = 0; dow < 7; dow++) {
            const day = addDays(weekStart, dow);
            const cell = document.createElement("i");
            cell.className = "cell";
            if (day > today) {
                cell.classList.add("blank");
            } else {
                const iso = isoDate(day);
                const count = countOn(iso);
                cell.dataset.date = iso;
                cell.classList.add(`l${level(count, max)}`);
                if (iso === data.today) cell.classList.add("now");
                if (iso === viewing) cell.classList.add("sel");
                cell.title = `${count} commit${count === 1 ? "" : "s"} on ${formatDay(day, true)}`;
            }
            grid.appendChild(cell);
        }
    }
}

function formatDay(date, withYear) {
    return date.toLocaleDateString(undefined, {
        weekday: "short",
        month: "short",
        day: "numeric",
        ...(withYear && { year: "numeric" }),
    });
}

const compact = new Intl.NumberFormat(undefined, { notation: "compact", maximumFractionDigits: 1 });
const formatCount = (n) => (n >= 10000 ? compact.format(n) : n.toLocaleString());

function lineStats(additions, deletions) {
    const stats = document.createElement("span");
    stats.className = "stats";
    stats.title = `${additions.toLocaleString()} additions, ${deletions.toLocaleString()} deletions`;
    const add = document.createElement("span");
    add.className = "add";
    add.textContent = `+${formatCount(additions)}`;
    const del = document.createElement("span");
    del.className = "del";
    del.textContent = `−${formatCount(deletions)}`;
    stats.append(add, del);
    return stats;
}

function renderCommits() {
    const viewing = selected || data.today;
    const commits = data.days[viewing] || [];
    const isToday = viewing === data.today;

    document.getElementById("dayTitle").textContent = isToday ? "Today" : formatDay(parseIso(viewing), true);
    document.getElementById("dayCount").textContent = `· ${commits.length}`;
    document.getElementById("backToToday").hidden = isToday;

    const list = document.getElementById("commits");
    list.replaceChildren();

    if (commits.length === 0) {
        const empty = document.createElement("li");
        empty.className = "empty";
        empty.textContent =
            data.rootCount === 0
                ? "Add a folder in settings (⚙) to start tracking."
                : isToday
                    ? "No commits yet today."
                    : "No commits on this day.";
        list.appendChild(empty);
        return;
    }

    for (const commit of commits) {
        const li = document.createElement("li");
        li.title = `${commit.path}\n${commit.hash} – click to open in VS Code`;

        const time = document.createElement("span");
        time.className = "time";
        time.textContent = commit.time;

        const who = document.createElement("span");
        who.className = "who";
        const repo = document.createElement("span");
        repo.className = "repo";
        repo.textContent = commit.repo;
        who.appendChild(repo);
        if (commit.context) {
            const context = document.createElement("span");
            context.className = "context";
            context.textContent = commit.context;
            who.appendChild(context);
        }

        const subject = document.createElement("span");
        subject.className = "subject";
        subject.textContent = commit.subject;

        li.append(time, who, lineStats(commit.additions, commit.deletions), subject);
        li.addEventListener("click", () => invoke("open_repo", { path: commit.path }).catch(console.error));
        list.appendChild(li);
    }
}

function renderBreakdown() {
    const byRepo = new Map();
    for (const commits of Object.values(data.days)) {
        for (const c of commits) {
            const entry = byRepo.get(c.path) || { ...c, count: 0, additions: 0, deletions: 0 };
            entry.count++;
            entry.additions += c.additions;
            entry.deletions += c.deletions;
            byRepo.set(c.path, entry);
        }
    }
    const repos = [...byRepo.values()].sort((a, b) => b.count - a.count || a.repo.localeCompare(b.repo));

    const rows = document.getElementById("rows");
    rows.replaceChildren();
    for (const r of repos) {
        const row = document.createElement("div");
        row.className = "row";
        row.title = `${r.path}\nClick to open in VS Code`;

        const name = document.createElement("span");
        name.className = "name";
        const repo = document.createElement("b");
        repo.textContent = r.repo;
        name.appendChild(repo);
        if (r.context) {
            const context = document.createElement("em");
            context.textContent = r.context;
            name.appendChild(context);
        }

        const n = document.createElement("span");
        n.className = "n";
        n.textContent = r.count;
        n.title = `${r.count} commit${r.count === 1 ? "" : "s"}`;

        row.append(name, lineStats(r.additions, r.deletions), n);
        row.addEventListener("click", () => invoke("open_repo", { path: r.path }).catch(console.error));
        rows.appendChild(row);
    }
}

function render() {
    const total = Object.values(data.days).reduce((sum, c) => sum + c.length, 0);
    const run = streak(parseIso(data.today));
    document.getElementById("summary").textContent =
        data.rootCount === 0
            ? "No folders to scan yet"
            : data.gitMissing
              ? "Git not found. Install Git and make sure it is on PATH."
              : `${total} commits in the last year · ${data.repos}${data.capped ? "+" : ""} repos · ${run}-day streak`;
    renderHeatmap();
    renderCommits();
    renderBreakdown();
}
// #endregion

// #region Refresh
let inFlight = false;
let refreshAgain = false;
async function refresh() {
    if (inFlight) {
        refreshAgain = true;
        return;
    }
    inFlight = true;
    try {
        data = await invoke("get_data");
        if (selected === data.today) selected = null;
        render();
        if (data.rootCount === 0 && !promptedForFolder) {
            promptedForFolder = true;
            openSettings();
        }
    } catch (err) {
        document.getElementById("summary").textContent = `Error: ${err}`;
    } finally {
        inFlight = false;
        if (refreshAgain) {
            refreshAgain = false;
            refresh();
        }
    }
}

// #endregion

// #region Settings panel
const settingsPanel = document.getElementById("settings");

function renderRoots() {
    const list = document.getElementById("roots");
    list.replaceChildren();

    if (roots.length === 0) {
        const empty = document.createElement("div");
        empty.className = "empty";
        empty.textContent = "No folders yet. Add one to start tracking.";
        list.appendChild(empty);
        return;
    }

    for (const root of roots) {
        const row = document.createElement("div");
        row.className = "root";

        const path = document.createElement("span");
        path.className = "path";
        path.title = root.path;
        path.textContent = root.path;
        if (!root.exists) {
            const missing = document.createElement("span");
            missing.className = "missing";
            missing.textContent = "not found";
            path.appendChild(missing);
        }

        const remove = document.createElement("button");
        remove.title = "Stop scanning this folder";
        remove.textContent = "×";
        remove.addEventListener("click", () =>
            saveRoots(roots.filter((r) => r.path !== root.path).map((r) => r.path)),
        );

        row.append(path, remove);
        list.appendChild(row);
    }
}

async function saveRoots(paths) {
    const error = document.getElementById("rootsError");
    try {
        roots = await invoke("set_roots", { roots: paths });
        error.hidden = true;
    } catch (err) {
        error.textContent = String(err);
        error.hidden = false;
        return;
    }
    renderRoots();
    refresh();
}

async function addRoots() {
    const win = getCurrentWindow();
    await win.setAlwaysOnBottom(false).catch(() => { });
    try {
        const picked = await openDialog({ directory: true, multiple: true, title: "Add folders to scan" });
        if (!picked) return;
        const paths = Array.isArray(picked) ? picked : [picked];
        await saveRoots([...roots.map((r) => r.path), ...paths]);
    } finally {
        await win.setAlwaysOnBottom(true).catch(() => { });
    }
}

async function openSettings() {
    settingsPanel.hidden = false;
    document.getElementById("rootsError").hidden = true;
    document.getElementById("webhookError").hidden = true;
    roots = await invoke("get_roots");
    renderRoots();
    document.getElementById("webhook").value = await invoke("get_webhook");
    document.getElementById("autostart").checked = await autostart.isEnabled().catch(() => false);
}

async function toggleAutostart(e) {
    const box = e.target;
    try {
        await (box.checked ? autostart.enable() : autostart.disable());
    } catch (err) {
        console.error(err);
        box.checked = !box.checked;
    }
}

async function saveWebhook() {
    const error = document.getElementById("webhookError");
    try {
        await invoke("set_webhook", { url: document.getElementById("webhook").value });
        error.hidden = true;
        return true;
    } catch (err) {
        error.textContent = String(err);
        error.classList.remove("ok");
        error.hidden = false;
        return false;
    }
}

async function testWebhook() {
    const error = document.getElementById("webhookError");
    const button = document.getElementById("testWebhook");
    button.disabled = true;
    try {
        await invoke("test_webhook", { url: document.getElementById("webhook").value });
        error.textContent = "Test message sent.";
        error.classList.add("ok");
    } catch (err) {
        error.textContent = String(err);
        error.classList.remove("ok");
    } finally {
        error.hidden = false;
        button.disabled = false;
    }
}

async function closeSettings() {
    if (settingsPanel.hidden || (await saveWebhook())) settingsPanel.hidden = true;
}
// #endregion

// #region Heatmap sizing
const mainCol = document.getElementById("main");
function fitHeatmap() {
    const width = mainCol.clientWidth - 30;
    const height = mainCol.clientHeight - 14 - 2 - 10 - 12 - 4 - COMMITS_MIN;
    const fit = (gap) =>
        Math.floor(
            Math.min((width + gap) / MAX_WEEKS - gap, Math.max(MIN_CELL, (height - 6 * gap) / 7)),
        );

    let gap = 3;
    let size = fit(gap);
    if (size < 14) {
        gap = 2;
        size = fit(gap);
    }
    size = Math.min(MAX_CELL, size);

    let nextWeeks = MAX_WEEKS;
    if (size < MIN_CELL) {
        size = MIN_CELL;
        nextWeeks = Math.max(4, Math.floor((width + gap) / (size + gap)));
    }

    const root = document.documentElement.style;
    root.setProperty("--c", `${size}px`);
    root.setProperty("--g", `${gap}px`);
    root.setProperty("--weeks", nextWeeks);
    if (nextWeeks !== weeks) {
        weeks = nextWeeks;
        if (data) renderHeatmap();
    }
}
new ResizeObserver(fitHeatmap).observe(mainCol);
fitHeatmap();
// #endregion

// #region Event wiring
document.getElementById("grid").addEventListener("click", (e) => {
    const iso = e.target.dataset?.date;
    if (!iso || !data) return;
    selected = iso === (selected || data.today) ? null : iso;
    render();
});
document.getElementById("backToToday").addEventListener("click", () => {
    selected = null;
    render();
});
document.getElementById("settingsBtn").addEventListener("click", () => {
    if (settingsPanel.hidden) openSettings();
    else closeSettings();
});
document.getElementById("addRoot").addEventListener("click", addRoots);
document.getElementById("autostart").addEventListener("change", toggleAutostart);
document.getElementById("testWebhook").addEventListener("click", testWebhook);
document.getElementById("closeSettings").addEventListener("click", closeSettings);
document.addEventListener("keydown", (e) => e.key === "Escape" && closeSettings());
document.getElementById("refresh").addEventListener("click", refresh);
document.getElementById("hide").addEventListener("click", () => getCurrentWindow().hide());
listen("refresh", refresh);
setInterval(refresh, REFRESH_MS);
refresh();
// #endregion
