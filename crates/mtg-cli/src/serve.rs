//! `mtg serve`: a local web UI (no auth; binds to 127.0.0.1 by default).
//! Pages: runs list, run report, replay viewer, deck import with resolution table, new run.
use crate::commands::{import, load_db, ImportArgs};
use anyhow::Result;
use std::path::{Path, PathBuf};
use tiny_http::{Header, Method, Response, Server};

const CSS: &str = r#"
:root { --bg:#fafaf9; --fg:#1c1c1a; --muted:#6b6b66; --line:#d9d9d4; --panel:#ffffff; --accent:#1f6feb; --bad:#b42318; --ok:#1a7f37; }
@media (prefers-color-scheme: dark) { :root { --bg:#151514; --fg:#e8e8e3; --muted:#9a9a94; --line:#33332f; --panel:#1d1d1b; --accent:#5b9dff; --bad:#ff7b72; --ok:#56d364; } }
* { box-sizing: border-box; }
body { margin:0; background:var(--bg); color:var(--fg); font:14px/1.45 system-ui, -apple-system, "Segoe UI", sans-serif; }
header { display:flex; gap:20px; align-items:baseline; padding:10px 16px; border-bottom:1px solid var(--line); background:var(--panel); }
header b { font-weight:600; } header a { color:var(--fg); text-decoration:none; } header a:hover, a { color:var(--accent); }
main { padding:16px; max-width:1200px; }
h1 { font-size:18px; margin:4px 0 12px; } h2 { font-size:15px; margin:20px 0 8px; }
table { border-collapse:collapse; width:100%; background:var(--panel); margin:8px 0 16px; }
th, td { border:1px solid var(--line); padding:4px 8px; text-align:left; vertical-align:top; }
th { font-weight:600; cursor:pointer; user-select:none; }
td.num, th.num { text-align:right; font-family: ui-monospace, "SF Mono", Menlo, monospace; }
code, pre, .mono { font-family: ui-monospace, "SF Mono", Menlo, monospace; font-size:12.5px; }
pre { background:var(--panel); border:1px solid var(--line); padding:8px; overflow:auto; }
.muted { color:var(--muted); } .bad { color:var(--bad); } .ok { color:var(--ok); }
input, textarea, select, button { font:inherit; color:var(--fg); background:var(--panel); border:1px solid var(--line); padding:4px 8px; }
button { cursor:pointer; } button.primary { border-color:var(--accent); color:var(--accent); }
textarea { width:100%; min-height:260px; font-family: ui-monospace, Menlo, monospace; }
.row { display:flex; gap:12px; align-items:center; flex-wrap:wrap; margin:8px 0; }
.replay { display:grid; grid-template-columns: 220px 1fr; gap:16px; }
.turns a { display:block; padding:2px 6px; border-left:2px solid transparent; text-decoration:none; color:var(--fg); }
.turns a.cur { border-left-color:var(--accent); }
.ev { padding:2px 6px; border-bottom:1px solid var(--line); font-family: ui-monospace, Menlo, monospace; font-size:12.5px; }
.ev.cur { outline:1px solid var(--accent); }
.ev .why { color:var(--muted); display:block; padding-left:16px; }
.kind { display:inline-block; width:78px; color:var(--muted); }
"#;

fn page(title: &str, body: &str) -> String {
    format!(
        "<!doctype html><html lang=en><head><meta charset=utf-8><meta name=viewport content='width=device-width,initial-scale=1'><title>{title}</title><style>{CSS}</style></head><body><header><b>mtg-tester</b><a href='/'>Runs</a><a href='/import'>Import deck</a><a href='/new'>New run</a><span class=muted>local, no data leaves this machine</span></header><main>{body}</main><script>{SORT_JS}</script></body></html>"
    )
}

const SORT_JS: &str = r#"
document.querySelectorAll('table').forEach(t => t.querySelectorAll('th').forEach((th, i) => th.addEventListener('click', () => {
  const rows = [...t.querySelectorAll('tr')].slice(1); const asc = th.dataset.asc !== '1'; th.dataset.asc = asc ? '1' : '0';
  const key = r => { const v = r.children[i]?.innerText.replace(/[%,]/g,'').split(' ')[0]; const n = parseFloat(v); return isNaN(n) ? v : n; };
  rows.sort((a, b) => { const x = key(a), y = key(b); return (x > y ? 1 : x < y ? -1 : 0) * (asc ? 1 : -1); });
  rows.forEach(r => t.appendChild(r));
})));
"#;

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn md_to_html(md: &str) -> String {
    let parser = pulldown_cmark::Parser::new_ext(md, pulldown_cmark::Options::ENABLE_TABLES);
    let mut out = String::new();
    pulldown_cmark::html::push_html(&mut out, parser);
    out
}

fn html(body: String) -> Response<std::io::Cursor<Vec<u8>>> {
    Response::from_string(body)
        .with_header(Header::from_bytes("Content-Type", "text/html; charset=utf-8").unwrap())
}

fn json(body: String) -> Response<std::io::Cursor<Vec<u8>>> {
    Response::from_string(body)
        .with_header(Header::from_bytes("Content-Type", "application/json").unwrap())
}

fn form_field(body: &str, name: &str) -> Option<String> {
    for kv in body.split('&') {
        let (k, v) = kv.split_once('=')?;
        if k == name {
            return Some(url_decode(v));
        }
    }
    None
}

fn url_decode(s: &str) -> String {
    let b = s.replace('+', " ");
    let bytes = b.as_bytes();
    let mut out = vec![];
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(v) = u8::from_str_radix(&b[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

fn runs_page(runs: &Path) -> String {
    let mut rows = vec![];
    if let Ok(rd) = std::fs::read_dir(runs) {
        let mut dirs: Vec<PathBuf> = rd
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        dirs.sort();
        for d in dirs {
            let name = d.file_name().unwrap().to_string_lossy().to_string();
            let (kind, summary) = if d.join("results.json").exists() {
                let v: serde_json::Value = std::fs::read_to_string(d.join("results.json"))
                    .ok()
                    .and_then(|t| serde_json::from_str(&t).ok())
                    .unwrap_or_default();
                (
                    "goldfish",
                    format!(
                        "{} games, median kill turn {:.1}",
                        v["games"],
                        v["median_kill_turn"]["value"].as_f64().unwrap_or(f64::NAN)
                    ),
                )
            } else if d.join("comparison.md").exists() {
                ("compare", String::new())
            } else if d.join("resilience.md").exists() {
                ("resilience", String::new())
            } else if d.join("pod.md").exists() {
                ("pod", String::new())
            } else if d.join("optimize.md").exists() {
                ("optimize", String::new())
            } else {
                continue;
            };
            rows.push(format!(
                "<tr><td><a href='/run/{n}'>{n}</a></td><td>{kind}</td><td>{s}</td></tr>",
                n = esc(&name),
                s = esc(&summary)
            ));
        }
    }
    if rows.is_empty() {
        return page("Runs", &format!("<h1>Runs</h1><p>No runs in <code>{}</code>. <a href='/new'>Start a run</a> or use <code>mtg run</code>.</p>", esc(&runs.display().to_string())));
    }
    page(
        "Runs",
        &format!(
            "<h1>Runs</h1><table><tr><th>Run</th><th>Type</th><th>Summary</th></tr>{}</table>",
            rows.join("")
        ),
    )
}

fn run_page(runs: &Path, name: &str) -> String {
    let d = runs.join(name);
    for f in [
        "report.md",
        "comparison.md",
        "resilience.md",
        "pod.md",
        "optimize.md",
    ] {
        if let Ok(md) = std::fs::read_to_string(d.join(f)) {
            let mut h = md_to_html(&md);
            // Link example games to the replay viewer.
            if d.join("games.jsonl.gz").exists() {
                h = h.replace(
                    "Example games (replay with",
                    "Example games (open in the replay viewer:",
                );
                let re = regex::Regex::new(r"<td>(\d+(?:, \d+)*)</td>\s*</tr>").unwrap();
                h = re
                    .replace_all(&h, |c: &regex::Captures| {
                        let links: Vec<String> = c[1]
                            .split(", ")
                            .map(|g| format!("<a href='/replay/{name}/{g}'>{g}</a>"))
                            .collect();
                        format!("<td>{}</td></tr>", links.join(", "))
                    })
                    .to_string();
                h.push_str(&format!("<h2>Replay</h2><form class=row action='/replay/{n}/' onsubmit=\"location='/replay/{n}/'+this.g.value;return false\"><label>Game <input name=g type=number min=0 value=0></label><button class=primary>Show replay</button></form>", n = esc(name)));
            }
            return page(name, &h);
        }
    }
    page(
        "Not found",
        &format!("<p class=bad>No report in run {}.</p>", esc(name)),
    )
}

const REPLAY_JS: &str = r#"
const data = JSON.parse(document.getElementById('data').textContent);
let cur = 0; const kinds = new Set(['turn','mulligan','land','cast','ability','trigger','token','attack','damage','opponent','elimination','end']);
const list = document.getElementById('events'), turns = document.getElementById('turns'), board = document.getElementById('board');
function visible() { const q = document.getElementById('q').value.toLowerCase(); return data.lines.map((l,i)=>[l,i]).filter(([l]) => (kinds.has(l.kind) || document.getElementById('detail').checked) && (!q || l.text.toLowerCase().includes(q))); }
function render() {
  const v = visible(); list.innerHTML = '';
  v.forEach(([l, i]) => { const d = document.createElement('div'); d.className = 'ev' + (i === cur ? ' cur' : ''); d.id = 'e' + i;
    d.innerHTML = `<span class=kind>${l.kind}</span>${escapeHtml(l.text)}` + (l.reason ? `<span class=why>reason: ${escapeHtml(l.reason)}</span>` : '');
    d.onclick = () => { cur = i; render(); }; list.appendChild(d); });
  const t = data.lines[cur]?.turn || 0; const s = data.samples.find(s => s.turn === t);
  board.innerHTML = s ? `<table><tr><th>Turn ${t}</th><th class=num>value</th></tr>` + ['lands','mana','hand','artifacts','creatures','power','castable','blocked'].map(k => `<tr><td>${k}</td><td class=num>${s[k]}</td></tr>`).join('') + '</table>' : '<p class=muted>No board sample for this turn.</p>';
  [...turns.children].forEach(a => a.classList.toggle('cur', +a.dataset.t === t));
  document.getElementById('e' + cur)?.scrollIntoView({block:'nearest'});
}
function escapeHtml(s) { return s.replace(/[&<>]/g, c => ({'&':'&amp;','<':'&lt;','>':'&gt;'}[c])); }
function step(d) { const v = visible().map(x => x[1]); const p = v.indexOf(cur); cur = v[Math.max(0, Math.min(v.length - 1, (p < 0 ? 0 : p) + d))] ?? cur; render(); }
function nextTurn(d) { const t = data.lines[cur].turn + d; const i = data.lines.findIndex(l => l.kind === 'turn' && l.turn === t); if (i >= 0) { cur = i; render(); } }
[...new Set(data.lines.filter(l => l.kind === 'turn').map(l => l.turn))].forEach(t => { const a = document.createElement('a'); a.href = '#'; a.dataset.t = t; a.textContent = 'Turn ' + t; a.onclick = e => { e.preventDefault(); cur = data.lines.findIndex(l => l.kind === 'turn' && l.turn === t); render(); }; turns.appendChild(a); });
document.addEventListener('keydown', e => { if (e.target.tagName === 'INPUT') return; if (e.key === 'j' || e.key === 'ArrowDown') step(1); if (e.key === 'k' || e.key === 'ArrowUp') step(-1); if (e.key === 'n') nextTurn(1); if (e.key === 'p') nextTurn(-1); });
document.getElementById('q').oninput = render; document.getElementById('detail').onchange = render;
document.getElementById('export').onclick = () => { const txt = data.lines.map(l => (l.kind === 'turn' ? '\n== ' + l.text + ' ==' : '  ' + l.text + (l.reason ? '   <- ' + l.reason : ''))).join('\n'); const b = new Blob([txt], {type:'text/markdown'}); const a = document.createElement('a'); a.href = URL.createObjectURL(b); a.download = 'replay-game-' + data.game + '.md'; a.click(); };
render();
"#;

fn replay_page(db: &mtg_cards::CardDb, runs: &Path, name: &str, game: usize) -> String {
    let d = runs.join(name);
    let m: mtg_sim::manifest::Manifest = match std::fs::read_to_string(d.join("manifest.json")).ok().and_then(|t| serde_json::from_str(&t).ok()) {
        Some(m) => m,
        None => return page("Replay", &format!("<p class=bad>Run {} has no manifest.json, so its games cannot be re-simulated.</p>", esc(name))),
    };
    match mtg_sim::replay::replay(db, &m, game, mtg_sim::replay::read_game_hash(&d, game)) {
        Err(e) => page(
            "Replay",
            &format!(
                "<p class=bad>Cannot replay game {game}: {}</p>",
                esc(&e.to_string())
            ),
        ),
        Ok(r) => {
            let data = serde_json::to_string(&r).unwrap().replace("</", "<\\/");
            let warn = if r.verified.starts_with("WARNING") {
                "bad"
            } else {
                "ok"
            };
            page(
                &format!("Replay {name} game {game}"),
                &format!(
                    "<h1>Replay: {n}, game {game}</h1><p>Seed <span class=mono>{seed}</span>. Outcome {o}, {turns} turns, kill turn {k}. Failure classification: {f}. <span class={warn}>{v}.</span></p>\
                     <div class=row><button onclick='step(-1)'>Previous (k)</button><button class=primary onclick='step(1)'>Next (j)</button><button onclick='nextTurn(-1)'>Previous turn (p)</button><button onclick='nextTurn(1)'>Next turn (n)</button><input id=q placeholder='Search card or event'><label><input type=checkbox id=detail> Show engine detail</label><button id=export>Export markdown</button><a href='/replay/{n}/{prev}'>Game {prev}</a><a href='/replay/{n}/{next}'>Game {next}</a></div>\
                     <div class=replay><div><div id=turns class=turns></div><h2>Board</h2><div id=board></div></div><div id=events></div></div><script type=application/json id=data>{data}</script><script>{REPLAY_JS}</script>",
                    n = esc(name),
                    seed = r.seed,
                    o = esc(&r.outcome),
                    turns = r.turns,
                    k = r.kill_turn.map(|t| t.to_string()).unwrap_or("none".into()),
                    f = esc(&r.failure.clone().unwrap_or_default()),
                    v = esc(&r.verified),
                    prev = game.saturating_sub(1),
                    next = game + 1
                ),
            )
        }
    }
}

fn import_form(text: &str) -> String {
    format!("<h1>Import deck</h1><form method=post action='/import'><p class=muted>Paste a decklist (plain text, Arena, Moxfield/Archidekt export, MTGO .dek or CSV) or a Moxfield/Archidekt URL.</p><textarea name=deck>{}</textarea><div class=row><button class=primary>Import deck</button></div></form>", esc(text))
}

fn import_result(db: &mtg_cards::CardDb, text: &str) -> String {
    let tmp = std::env::temp_dir().join(format!("mtg-import-{}.txt", std::process::id()));
    let input = if text.trim().starts_with("http") {
        text.trim().to_string()
    } else {
        let _ = std::fs::write(&tmp, text);
        tmp.display().to_string()
    };
    let r = import(
        db,
        &ImportArgs {
            input,
            commanders: vec![],
            out: None,
            strict: false,
        },
    );
    let _ = std::fs::remove_file(&tmp);
    let (deck, rep) = match r {
        Ok(x) => x,
        Err(e) => {
            return page(
                "Import deck",
                &format!(
                    "{}<p class=bad>Import failed: {}</p>",
                    import_form(text),
                    esc(&format!("{e:#}"))
                ),
            )
        }
    };
    let mut rows = String::new();
    for l in &rep.lines {
        use mtg_cards::deck::LineStatus::*;
        let (st, cls) = match l.status {
            Exact => ("ok", "ok"),
            FaceName => ("face name", "ok"),
            Fuzzy => ("fuzzy match", "bad"),
            Unresolved => ("not found", "bad"),
            Section => ("section", "muted"),
            Comment => ("ignored", "muted"),
            Blank => continue,
        };
        rows.push_str(&format!("<tr><td class=num>{}</td><td class={cls}>{st}</td><td>{:?}</td><td class=mono>{}</td><td>{}</td><td class=muted>{}</td></tr>", l.line_no, l.board, esc(l.raw.trim()), esc(l.resolved_name.as_deref().unwrap_or("")), esc(&l.note)));
    }
    let v = mtg_cards::validate::validate(db, &deck);
    let issues: String = v
        .issues
        .iter()
        .map(|i| {
            format!(
                "<li class={}>{:?}: {}</li>",
                if i.severity == mtg_cards::validate::Severity::Error {
                    "bad"
                } else {
                    "muted"
                },
                i.severity,
                esc(&i.message)
            )
        })
        .collect();
    let mut table = mtg_sim::decks::DefTable::with_forge(mtg_sim::scripts::default_forge());
    let fid = match mtg_sim::decks::load_deck(
        db,
        &deck,
        &mut table,
        mtg_sim::decks::UnsupportedPolicy::Stub,
    ) {
        Ok(l) => {
            let mut counts: std::collections::BTreeMap<u32, u32> = Default::default();
            for &c in &l.library {
                *counts.entry(c).or_default() += 1;
            }
            let mut cards: Vec<(&mtg_engine::CardDef, u32, bool)> = l
                .commanders
                .iter()
                .map(|&c| (&table.defs[c as usize], 1, true))
                .collect();
            for (c, n) in &counts {
                cards.push((&table.defs[*c as usize], *n, false));
            }
            mtg_sim::fidelity::deck_report(&cards, None, &l.removed, "stub").to_text(200)
        }
        Err(e) => format!("cannot load deck: {e}"),
    };
    let saved = mtg_cards::runs_dir().join("imported");
    let _ = std::fs::create_dir_all(&saved);
    // File name from the deck (or commander) name, so runs are easy to recognize.
    let base = if deck.name.trim().is_empty() {
        deck.id.clone()
    } else {
        deck.name.clone()
    };
    let slug: String = base
        .to_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect::<String>()
        .split('-')
        .filter(|x| !x.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    let slug = if slug.is_empty() {
        deck.id.clone()
    } else {
        slug.chars().take(40).collect()
    };
    let file = saved.join(format!("{slug}.txt"));
    let _ = std::fs::write(&file, deck.to_text());
    page(
        "Import deck",
        &format!(
            "<h1>Resolution report</h1><p>Format {}, commander {}. {} main deck cards, {} unresolved. Saved as <code>{}</code>.</p><form method=post action='/run'><input type=hidden name=deck value='{}'><div class=row><label>Games <input name=games type=number value=1000 min=10 max=20000></label><label>Seed <input name=seed type=number value=1></label><label>Opponents <select name=preset><option value=''>goldfish (passive)</option><option>casual</option><option>mid</option><option>high</option><option>cedh</option></select></label><label><input type=checkbox name=tune> Tune the pilot on this deck first (about a minute)</label><label><input type=checkbox name=search> Look-ahead search (stronger play, about 20x slower)</label><button class=primary>Run</button></div></form>\
             <h2>Validation: {}</h2><ul>{}</ul><h2>Lines</h2><table><tr><th class=num>Line</th><th>Status</th><th>Board</th><th>Input</th><th>Card</th><th>Note</th></tr>{}</table><h2>Fidelity</h2><pre>{}</pre>",
            esc(&rep.format_detected),
            esc(&rep.commander_detection),
            deck.main_count(),
            deck.unresolved.len(),
            esc(&file.display().to_string()),
            esc(&file.display().to_string()),
            if v.legal { "legal" } else { "not legal" },
            issues,
            rows,
            esc(&fid)
        ),
    )
}

/// Open a URL in the default browser (best effort).
pub fn open_browser(url: &str) {
    #[cfg(target_os = "windows")]
    let r = std::process::Command::new("cmd")
        .args(["/C", "start", "", url])
        .spawn();
    #[cfg(target_os = "macos")]
    let r = std::process::Command::new("open").arg(url).spawn();
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let r = std::process::Command::new("xdg-open").arg(url).spawn();
    if r.is_err() {
        eprintln!("Open {url} in your browser.");
    }
}

pub fn serve_opts(snapshot: &Option<PathBuf>, addr: &str, runs: &Path, open: bool) -> Result<()> {
    let db = load_db(snapshot)?;
    let server = Server::http(addr).map_err(|e| anyhow::anyhow!("cannot listen on {addr}: {e}"))?;
    let url = format!("http://{addr}");
    eprintln!(
        "mtg-tester is running at {url}  (runs are saved in {})",
        runs.display()
    );
    eprintln!("Keep this window open while you use it; close it (or press Ctrl+C) to stop.");
    if open {
        open_browser(&url);
    }
    for mut req in server.incoming_requests() {
        let url = req.url().to_string();
        let path = url.split('?').next().unwrap_or("/").to_string();
        let parts: Vec<&str> = path
            .trim_matches('/')
            .split('/')
            .filter(|p| !p.is_empty())
            .collect();
        let mut body = String::new();
        if *req.method() == Method::Post {
            let _ = req.as_reader().read_to_string(&mut body);
        }
        let resp = match (req.method(), parts.as_slice()) {
            (Method::Get, []) => html(runs_page(runs)),
            (Method::Get, ["run", name]) => html(run_page(runs, name)),
            (Method::Get, ["replay", name, g]) => {
                html(replay_page(&db, runs, name, g.parse().unwrap_or(0)))
            }
            (Method::Get, ["api", "replay", name, g]) => {
                let d = runs.join(name);
                let out = std::fs::read_to_string(d.join("manifest.json"))
                    .ok()
                    .and_then(|t| serde_json::from_str::<mtg_sim::manifest::Manifest>(&t).ok())
                    .and_then(|m| {
                        mtg_sim::replay::replay(
                            &db,
                            &m,
                            g.parse().unwrap_or(0),
                            mtg_sim::replay::read_game_hash(&d, g.parse().unwrap_or(0)),
                        )
                        .ok()
                    });
                json(serde_json::to_string(&out).unwrap_or("null".into()))
            }
            (Method::Get, ["import"]) | (Method::Get, ["new"]) => {
                html(page("Import deck", &import_form("")))
            }
            (Method::Post, ["import"]) => html(import_result(
                &db,
                &form_field(&body, "deck").unwrap_or_default(),
            )),
            (Method::Post, ["run"]) => {
                let deck = form_field(&body, "deck").unwrap_or_default();
                let games: usize = form_field(&body, "games")
                    .and_then(|g| g.parse().ok())
                    .unwrap_or(1000)
                    .min(20000);
                let seed: u64 = form_field(&body, "seed")
                    .and_then(|g| g.parse().ok())
                    .unwrap_or(1);
                let preset = form_field(&body, "preset").filter(|p| !p.is_empty());
                let out = runs.join(format!(
                    "{}-s{seed}{}",
                    Path::new(&deck)
                        .file_stem()
                        .map(|s| s.to_string_lossy().to_string())
                        .unwrap_or("deck".into()),
                    preset.as_ref().map(|p| format!("-{p}")).unwrap_or_default()
                ));
                let args = crate::commands::RunArgs {
                    input: Some(deck),
                    manifest: None,
                    commanders: vec![],
                    games,
                    seed,
                    opponents: 3,
                    turns: 20,
                    plan: None,
                    preset,
                    policy: "stub".into(),
                    out: Some(out.clone()),
                    search: form_field(&body, "search").is_some(),
                    tune: form_field(&body, "tune").is_some(),
                    engine: "auto".into(),
                    life: 40,
                };
                match crate::run::run(snapshot, &args, true) {
                    Ok(()) => Response::from_string("").with_status_code(303).with_header(
                        Header::from_bytes(
                            "Location",
                            format!("/run/{}", out.file_name().unwrap().to_string_lossy()),
                        )
                        .unwrap(),
                    ),
                    Err(e) => html(page(
                        "Run failed",
                        &format!("<p class=bad>Run failed: {}</p>", esc(&format!("{e:#}"))),
                    )),
                }
            }
            _ => html(page(
                "Not found",
                &format!("<p>No page at {}. <a href='/'>Runs</a></p>", esc(&path)),
            ))
            .with_status_code(404),
        };
        let _ = req.respond(resp);
    }
    Ok(())
}
