//! Deck model and importers (plain text, Arena, Moxfield/Archidekt text, MTGO .dek, CSV, URLs).
//! Importers never silently drop a line: every input line appears in the [`ResolutionReport`].
use crate::db::{CardDb, MatchKind};
use anyhow::Result;
use once_cell::sync::Lazy;
use regex::Regex;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DeckEntry {
    pub name: String,
    pub oracle_id: String,
    pub qty: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UnresolvedEntry {
    pub raw_name: String,
    pub qty: u32,
    pub board: Board,
    pub line_no: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Board {
    Commander,
    Companion,
    Main,
    Sideboard,
    Maybeboard,
    Ignored,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Deck {
    pub id: String,
    pub name: String,
    pub format: String,
    pub commanders: Vec<DeckEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub companion: Option<DeckEntry>,
    pub mainboard: Vec<DeckEntry>,
    #[serde(default)]
    pub sideboard: Vec<DeckEntry>,
    #[serde(default)]
    pub maybeboard: Vec<DeckEntry>,
    #[serde(default)]
    pub unresolved: Vec<UnresolvedEntry>,
    pub source: String,
    pub version: u32,
    #[serde(default)]
    pub notes: String,
}

impl Deck {
    pub fn main_count(&self) -> u32 {
        self.mainboard.iter().map(|e| e.qty).sum()
    }
    /// Commander + main deck card count (companion excluded: it lives outside the deck).
    pub fn total_count(&self) -> u32 {
        self.main_count() + self.commanders.iter().map(|e| e.qty).sum::<u32>()
    }
    /// Stable content id (independent of name/notes).
    pub fn content_id(&self) -> String {
        let mut parts: Vec<String> = vec![];
        for (b, list) in [("c", &self.commanders), ("m", &self.mainboard)] {
            for e in list {
                parts.push(format!("{b}:{}:{}", e.oracle_id, e.qty));
            }
        }
        if let Some(c) = &self.companion {
            parts.push(format!("k:{}", c.oracle_id));
        }
        parts.sort();
        let mut h = Sha256::new();
        h.update(parts.join("\n"));
        crate::scryfall::hex16(&h.finalize())
    }
    /// Write as plain text in a canonical sectioned form.
    pub fn to_text(&self) -> String {
        let mut s = String::new();
        let sec = |s: &mut String, title: &str, list: &[DeckEntry]| {
            if list.is_empty() {
                return;
            }
            s.push_str(title);
            s.push('\n');
            for e in list {
                s.push_str(&format!("{} {}", e.qty, e.name));
                if !e.tags.is_empty() {
                    s.push_str(&format!(" #{}", e.tags.join(" #")));
                }
                s.push('\n');
            }
            s.push('\n');
        };
        sec(&mut s, "Commander", &self.commanders);
        if let Some(c) = &self.companion {
            sec(&mut s, "Companion", std::slice::from_ref(c));
        }
        sec(&mut s, "Deck", &self.mainboard);
        sec(&mut s, "Sideboard", &self.sideboard);
        sec(&mut s, "Maybeboard", &self.maybeboard);
        s
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LineStatus {
    Exact,
    FaceName,
    Fuzzy,
    Unresolved,
    Section,
    Blank,
    Comment,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LineResolution {
    pub line_no: usize,
    pub raw: String,
    pub status: LineStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_name: Option<String>,
    pub qty: u32,
    pub board: Board,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ResolutionReport {
    pub format_detected: String,
    pub lines: Vec<LineResolution>,
    pub commander_detection: String,
    pub warnings: Vec<String>,
}

impl ResolutionReport {
    pub fn needs_attention(&self) -> Vec<&LineResolution> {
        self.lines
            .iter()
            .filter(|l| matches!(l.status, LineStatus::Fuzzy | LineStatus::Unresolved))
            .collect()
    }
    pub fn to_text(&self) -> String {
        let mut s = format!(
            "Format: {}\nCommander: {}\n",
            self.format_detected, self.commander_detection
        );
        let att = self.needs_attention();
        let n_cards = self
            .lines
            .iter()
            .filter(|l| {
                matches!(
                    l.status,
                    LineStatus::Exact | LineStatus::FaceName | LineStatus::Fuzzy
                )
            })
            .count();
        s.push_str(&format!(
            "{} card lines resolved, {} need attention\n",
            n_cards,
            att.len()
        ));
        for l in &self.lines {
            let tag = match l.status {
                LineStatus::Exact => "ok   ",
                LineStatus::FaceName => "face ",
                LineStatus::Fuzzy => "FUZZY",
                LineStatus::Unresolved => "MISS ",
                LineStatus::Section => "sect ",
                LineStatus::Blank => continue,
                LineStatus::Comment => "note ",
            };
            s.push_str(&format!(
                "{:>4} {} {:<10} {}",
                l.line_no,
                tag,
                format!("{:?}", l.board).to_lowercase(),
                l.raw.trim()
            ));
            if let Some(n) = &l.resolved_name {
                if !matches!(l.status, LineStatus::Exact) {
                    s.push_str(&format!("  -> {n}"));
                }
            }
            if !l.note.is_empty() {
                s.push_str(&format!("  ({})", l.note));
            }
            s.push('\n');
        }
        for w in &self.warnings {
            s.push_str(&format!("warning: {w}\n"));
        }
        s
    }
}

/// One raw entry before resolution.
#[derive(Debug, Clone)]
struct RawEntry {
    line_no: usize,
    raw: String,
    qty: u32,
    name: String,
    board: Board,
    tags: Vec<String>,
    /// Commander marker on the line itself (e.g. `*CMDR*`, Archidekt `[Commander]`).
    commander_marker: bool,
    /// Index of the blank-line-separated block (for commander heuristics).
    block: usize,
}

#[derive(Debug)]
enum RawLine {
    Entry(RawEntry),
    Section(usize, String, Board),
    Blank(usize),
    Comment(usize, String),
}

static CARD_LINE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"^(?:(\d+)\s*[xX]?\s+)?(.+?)(?:\s+\(([A-Za-z0-9]{2,6})\)(?:\s+([A-Za-z0-9\-★†]+))?)?(?:\s+\*[A-Za-z]+\*)*(?:\s+\[([^\]]*)\])?(?:\s+\^[^^]*\^)?(?:\s+((?:#[^#]+)+))?$").unwrap()
});
static SECTION: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?i)^(?://\s*|#\s*)?(commanders?|companions?|deck|main ?deck|mainboard|main|sideboard|side|maybeboard|maybe|considering|tokens?|about)\s*(?:\(\d+\))?:?\s*$").unwrap()
});

fn section_board(name: &str) -> Board {
    let n = name.to_ascii_lowercase();
    if n.starts_with("commander") {
        Board::Commander
    } else if n.starts_with("companion") {
        Board::Companion
    } else if n.starts_with("side") {
        Board::Sideboard
    } else if n.starts_with("maybe") || n == "considering" {
        Board::Maybeboard
    } else if n.starts_with("token") || n == "about" {
        Board::Ignored
    } else {
        Board::Main
    }
}

fn parse_text_lines(text: &str) -> Vec<RawLine> {
    let mut out = Vec::new();
    let mut board = Board::Main;
    let mut block = 0usize;
    let mut prev_blank = false;
    for (i, line) in text.lines().enumerate() {
        let line_no = i + 1;
        let t = line.trim().trim_start_matches('\u{feff}');
        if t.is_empty() {
            out.push(RawLine::Blank(line_no));
            if !prev_blank {
                block += 1;
            }
            prev_blank = true;
            continue;
        }
        prev_blank = false;
        if let Some(c) = SECTION.captures(t) {
            board = section_board(&c[1]);
            out.push(RawLine::Section(line_no, t.to_string(), board));
            continue;
        }
        if board == Board::Ignored && t.to_ascii_lowercase().starts_with("name ") {
            out.push(RawLine::Comment(line_no, t.to_string()));
            continue;
        }
        if t.starts_with("//") || (t.starts_with('#') && !t.starts_with("#!")) {
            out.push(RawLine::Comment(line_no, t.to_string()));
            continue;
        }
        let (sb_prefix, t2) = if let Some(r) = t.strip_prefix("SB:") {
            (true, r.trim())
        } else {
            (false, t)
        };
        let Some(c) = CARD_LINE.captures(t2) else {
            out.push(RawLine::Comment(line_no, t.to_string()));
            continue;
        };
        let qty: u32 = c.get(1).and_then(|m| m.as_str().parse().ok()).unwrap_or(1);
        let name = c.get(2).unwrap().as_str().trim().to_string();
        let mut tags = Vec::new();
        let mut commander_marker = t2.contains("*CMDR*");
        let mut eboard = if sb_prefix { Board::Sideboard } else { board };
        if let Some(cats) = c.get(5) {
            for cat in cats.as_str().split(',') {
                let cat = cat.split('{').next().unwrap_or("").trim();
                if cat.is_empty() {
                    continue;
                }
                match cat.to_ascii_lowercase().as_str() {
                    "commander" => commander_marker = true,
                    "maybeboard" => eboard = Board::Maybeboard,
                    "sideboard" => eboard = Board::Sideboard,
                    _ => tags.push(cat.to_string()),
                }
            }
        }
        if let Some(h) = c.get(6) {
            for tag in h.as_str().split('#') {
                let tag = tag.trim();
                if !tag.is_empty() && !tag.starts_with('!') {
                    tags.push(tag.to_string());
                }
            }
        }
        out.push(RawLine::Entry(RawEntry {
            line_no,
            raw: line.to_string(),
            qty,
            name,
            board: eboard,
            tags,
            commander_marker,
            block,
        }));
    }
    out
}

fn parse_mtgo_dek(xml: &str) -> Result<Vec<RawLine>> {
    use quick_xml::events::Event;
    let mut r = quick_xml::Reader::from_str(xml);
    let mut out = vec![];
    let mut n = 0;
    loop {
        match r.read_event()? {
            Event::Empty(e) | Event::Start(e) if e.name().as_ref() == b"Cards" => {
                n += 1;
                let mut qty = 1;
                let mut name = String::new();
                let mut side = false;
                for a in e.attributes().flatten() {
                    let v = a.unescape_value()?.to_string();
                    match a.key.as_ref() {
                        b"Quantity" => qty = v.parse().unwrap_or(1),
                        b"Name" => name = v,
                        b"Sideboard" => side = v.eq_ignore_ascii_case("true"),
                        _ => {}
                    }
                }
                let raw = format!("{qty} {name}{}", if side { " (sideboard)" } else { "" });
                out.push(RawLine::Entry(RawEntry {
                    line_no: n,
                    raw,
                    qty,
                    name,
                    board: if side { Board::Sideboard } else { Board::Main },
                    tags: vec![],
                    commander_marker: false,
                    block: 0,
                }));
            }
            Event::Eof => break,
            _ => {}
        }
    }
    Ok(out)
}

fn parse_csv(text: &str) -> Result<Vec<RawLine>> {
    let mut rdr = csv::ReaderBuilder::new()
        .flexible(true)
        .from_reader(text.as_bytes());
    let headers: Vec<String> = rdr
        .headers()?
        .iter()
        .map(|h| h.trim().to_ascii_lowercase())
        .collect();
    let find = |names: &[&str]| headers.iter().position(|h| names.contains(&h.as_str()));
    let name_i = find(&["name", "card", "card name", "cardname"]).ok_or_else(|| {
        anyhow::anyhow!("CSV has no 'Name' column (headers: {})", headers.join(", "))
    })?;
    let qty_i = find(&["count", "quantity", "qty", "amount"]);
    let board_i = find(&["board", "section", "category", "categories", "zone"]);
    let tags_i = find(&["tags", "tag"]);
    let mut out = vec![];
    for (i, rec) in rdr.records().enumerate() {
        let rec = rec?;
        let name = rec.get(name_i).unwrap_or("").trim().to_string();
        let qty = qty_i
            .and_then(|q| rec.get(q))
            .and_then(|q| q.trim().parse().ok())
            .unwrap_or(1);
        let bstr = board_i.and_then(|b| rec.get(b)).unwrap_or("").to_string();
        let board = if bstr.is_empty() {
            Board::Main
        } else {
            section_board(bstr.split(',').next().unwrap_or("").trim())
        };
        let commander_marker = board == Board::Commander;
        let tags = tags_i
            .and_then(|t| rec.get(t))
            .map(|t| {
                t.split([',', ';'])
                    .map(|x| x.trim().to_string())
                    .filter(|x| !x.is_empty())
                    .collect()
            })
            .unwrap_or_default();
        out.push(RawLine::Entry(RawEntry {
            line_no: i + 2,
            raw: rec.iter().collect::<Vec<_>>().join(","),
            qty,
            name,
            board: if board == Board::Commander {
                Board::Main
            } else {
                board
            },
            tags,
            commander_marker,
            block: 0,
        }));
    }
    Ok(out)
}

/// Input formats.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputFormat {
    Auto,
    Text,
    MtgoDek,
    Csv,
}

fn detect_format(text: &str) -> InputFormat {
    let t = text.trim_start();
    if t.starts_with("<?xml") || t.contains("<Deck") && t.contains("<Cards") {
        return InputFormat::MtgoDek;
    }
    let first = t.lines().next().unwrap_or("").to_ascii_lowercase();
    if first.contains(',')
        && (first.contains("name")
            && (first.contains("count") || first.contains("quantity") || first.contains("qty")))
    {
        return InputFormat::Csv;
    }
    InputFormat::Text
}

#[derive(Debug, Clone, Default)]
pub struct ImportOptions {
    /// Explicit commander names (override detection).
    pub commanders: Vec<String>,
    pub deck_name: Option<String>,
    pub source: Option<String>,
}

/// Parse and resolve a deck from text in any supported format.
pub fn import_text(
    db: &CardDb,
    text: &str,
    fmt: InputFormat,
    opts: &ImportOptions,
) -> Result<(Deck, ResolutionReport)> {
    let fmt = if fmt == InputFormat::Auto {
        detect_format(text)
    } else {
        fmt
    };
    let lines = match fmt {
        InputFormat::MtgoDek => parse_mtgo_dek(text)?,
        InputFormat::Csv => parse_csv(text)?,
        _ => parse_text_lines(text),
    };
    let fmt_name = match fmt {
        InputFormat::MtgoDek => "mtgo .dek",
        InputFormat::Csv => "csv",
        _ => "text",
    };
    resolve_lines(db, lines, fmt_name, opts)
}

fn resolve_lines(
    db: &CardDb,
    lines: Vec<RawLine>,
    fmt_name: &str,
    opts: &ImportOptions,
) -> Result<(Deck, ResolutionReport)> {
    let mut report = ResolutionReport {
        format_detected: fmt_name.to_string(),
        ..Default::default()
    };
    let mut entries: Vec<(RawEntry, Option<crate::db::Resolved>)> = vec![];
    for l in lines {
        match l {
            RawLine::Blank(n) => report.lines.push(LineResolution {
                line_no: n,
                raw: String::new(),
                status: LineStatus::Blank,
                resolved_name: None,
                qty: 0,
                board: Board::Ignored,
                note: String::new(),
            }),
            RawLine::Comment(n, t) => report.lines.push(LineResolution {
                line_no: n,
                raw: t,
                status: LineStatus::Comment,
                resolved_name: None,
                qty: 0,
                board: Board::Ignored,
                note: "not a card line; ignored".into(),
            }),
            RawLine::Section(n, t, b) => report.lines.push(LineResolution {
                line_no: n,
                raw: t,
                status: LineStatus::Section,
                resolved_name: None,
                qty: 0,
                board: b,
                note: String::new(),
            }),
            RawLine::Entry(e) => {
                let r = if e.board == Board::Ignored {
                    None
                } else {
                    db.resolve(&e.name)
                };
                entries.push((e, r));
            }
        }
    }

    // Commander detection.
    let explicit: Vec<String> = opts
        .commanders
        .iter()
        .map(|n| crate::db::normalize_name(n))
        .collect();
    let mut is_cmd = vec![false; entries.len()];
    let detection;
    if !explicit.is_empty() {
        for (i, (e, r)) in entries.iter().enumerate() {
            let hit = r
                .as_ref()
                .map(|r| {
                    explicit.contains(&crate::db::normalize_name(&r.card.name))
                        || r.card
                            .faces
                            .iter()
                            .any(|f| explicit.contains(&crate::db::normalize_name(&f.name)))
                })
                .unwrap_or(false)
                || explicit.contains(&crate::db::normalize_name(&e.name));
            is_cmd[i] = hit;
        }
        detection = "given on the command line".to_string();
    } else if entries
        .iter()
        .any(|(e, _)| e.board == Board::Commander || e.commander_marker)
    {
        for (i, (e, _)) in entries.iter().enumerate() {
            is_cmd[i] = e.board == Board::Commander || e.commander_marker;
        }
        detection = "marked in the decklist".to_string();
    } else {
        // Heuristic: a block of 1-2 commander-eligible cards at the start or the end of the list,
        // separated by a blank line from a block of ~98 cards.
        let main_idx: Vec<usize> = (0..entries.len())
            .filter(|&i| entries[i].0.board == Board::Main)
            .collect();
        let blocks: Vec<usize> = {
            let mut b: Vec<usize> = main_idx.iter().map(|&i| entries[i].0.block).collect();
            b.dedup();
            b
        };
        let eligible = |i: usize| {
            entries[i]
                .1
                .as_ref()
                .map(|r| r.card.commander.can_be_commander || r.card.commander.is_background)
                .unwrap_or(false)
        };
        let mut found = None;
        if blocks.len() >= 2 {
            for cand in [*blocks.first().unwrap(), *blocks.last().unwrap()] {
                let members: Vec<usize> = main_idx
                    .iter()
                    .copied()
                    .filter(|&i| entries[i].0.block == cand)
                    .collect();
                let qty: u32 = members.iter().map(|&i| entries[i].0.qty).sum();
                if (1..=2).contains(&qty) && members.iter().all(|&i| eligible(i)) {
                    found = Some(members);
                    break;
                }
            }
        }
        match found {
            Some(m) => {
                for i in m {
                    is_cmd[i] = true;
                }
                detection = "inferred: a separate block of 1-2 legendary cards".to_string();
            }
            None => {
                detection = "not found; pass --commander NAME".to_string();
                report.warnings.push("No commander detected. Add a 'Commander' section, mark the line with *CMDR*, or pass --commander.".into());
            }
        }
    }

    report.commander_detection = detection;
    let mut deck = Deck {
        id: String::new(),
        name: opts
            .deck_name
            .clone()
            .unwrap_or_else(|| "Imported deck".into()),
        format: "commander".into(),
        commanders: vec![],
        companion: None,
        mainboard: vec![],
        sideboard: vec![],
        maybeboard: vec![],
        unresolved: vec![],
        source: opts.source.clone().unwrap_or_else(|| "text".into()),
        version: 1,
        notes: String::new(),
    };
    let mut filled = vec![];
    for (i, (e, r)) in entries.into_iter().enumerate() {
        let board = if is_cmd[i] { Board::Commander } else { e.board };
        let mut lr = LineResolution {
            line_no: e.line_no,
            raw: e.raw.clone(),
            status: LineStatus::Unresolved,
            resolved_name: None,
            qty: e.qty,
            board,
            note: String::new(),
        };
        match r {
            None if board == Board::Ignored => {
                lr.status = LineStatus::Comment;
                lr.note = "in an ignored section".into();
            }
            None => {
                lr.note = format!("no card named '{}' in snapshot {}", e.name, db.snapshot_id);
                deck.unresolved.push(UnresolvedEntry {
                    raw_name: e.name.clone(),
                    qty: e.qty,
                    board,
                    line_no: e.line_no,
                });
            }
            Some(res) => {
                lr.resolved_name = Some(res.card.name.clone());
                match &res.kind {
                    MatchKind::Exact => lr.status = LineStatus::Exact,
                    MatchKind::FaceName => lr.status = LineStatus::FaceName,
                    MatchKind::Fuzzy {
                        score,
                        alternatives,
                    } => {
                        lr.status = LineStatus::Fuzzy;
                        lr.note = format!("similarity {:.2}", score);
                        if !alternatives.is_empty() {
                            lr.note
                                .push_str(&format!("; also close: {}", alternatives.join(", ")));
                        }
                    }
                }
                let entry = DeckEntry {
                    name: res.card.name.clone(),
                    oracle_id: res.card.oracle_id.clone(),
                    qty: e.qty,
                    tags: e.tags.clone(),
                };
                let target = match board {
                    Board::Commander => &mut deck.commanders,
                    Board::Companion => {
                        if deck.companion.is_some() {
                            report.warnings.push(format!(
                                "more than one companion listed; '{}' kept in sideboard",
                                entry.name
                            ));
                            &mut deck.sideboard
                        } else {
                            deck.companion = Some(entry.clone());
                            filled.push(lr);
                            continue;
                        }
                    }
                    Board::Main => &mut deck.mainboard,
                    Board::Sideboard => &mut deck.sideboard,
                    Board::Maybeboard => &mut deck.maybeboard,
                    Board::Ignored => {
                        filled.push(lr);
                        continue;
                    }
                };
                if let Some(x) = target.iter_mut().find(|x| x.oracle_id == entry.oracle_id) {
                    x.qty += entry.qty;
                    for t in entry.tags {
                        if !x.tags.contains(&t) {
                            x.tags.push(t);
                        }
                    }
                } else {
                    target.push(entry);
                }
            }
        }
        filled.push(lr);
    }
    report.lines.extend(filled);
    report.lines.sort_by_key(|l| l.line_no);
    // Companion inferred from sideboard: a sideboard card with the Companion keyword when the
    // list has exactly one such card.
    if deck.companion.is_none() {
        let comps: Vec<usize> = deck
            .sideboard
            .iter()
            .enumerate()
            .filter(|(_, e)| {
                db.by_oracle_id(&e.oracle_id)
                    .map(|c| c.commander.companion)
                    .unwrap_or(false)
            })
            .map(|(i, _)| i)
            .collect();
        if comps.len() == 1 {
            let c = deck.sideboard.remove(comps[0]);
            report.warnings.push(format!(
                "'{}' in the sideboard treated as companion",
                c.name
            ));
            deck.companion = Some(c);
        }
    }
    for u in &deck.unresolved {
        report.warnings.push(format!(
            "line {}: '{}' was not found and is kept as unresolved (not dropped)",
            u.line_no, u.raw_name
        ));
    }
    deck.id = deck.content_id();
    Ok((deck, report))
}

/// Recognize deck-site URLs. Returns (site, id).
pub fn parse_deck_url(url: &str) -> Option<(&'static str, String)> {
    static MOX: Lazy<Regex> =
        Lazy::new(|| Regex::new(r"moxfield\.com/decks/([A-Za-z0-9_\-]+)").unwrap());
    static ARCH: Lazy<Regex> =
        Lazy::new(|| Regex::new(r"archidekt\.com/(?:api/)?decks/(\d+)").unwrap());
    if let Some(c) = MOX.captures(url) {
        return Some(("moxfield", c[1].to_string()));
    }
    if let Some(c) = ARCH.captures(url) {
        return Some(("archidekt", c[1].to_string()));
    }
    None
}

/// Convert a Moxfield v3 deck JSON into sectioned plain text.
pub fn moxfield_json_to_text(v: &serde_json::Value) -> (String, String) {
    let name = v["name"].as_str().unwrap_or("Moxfield deck").to_string();
    let mut s = String::new();
    for (board, title) in [
        ("commanders", "Commander"),
        ("companions", "Companion"),
        ("mainboard", "Deck"),
        ("sideboard", "Sideboard"),
        ("maybeboard", "Maybeboard"),
    ] {
        let cards = v["boards"][board]["cards"]
            .as_object()
            .or_else(|| v[board].as_object());
        let Some(cards) = cards else { continue };
        let mut lines: Vec<String> = cards
            .values()
            .map(|c| {
                format!(
                    "{} {}",
                    c["quantity"].as_u64().unwrap_or(1),
                    c["card"]["name"].as_str().unwrap_or("?")
                )
            })
            .collect();
        lines.sort();
        if !lines.is_empty() {
            s.push_str(title);
            s.push('\n');
            s.push_str(&lines.join("\n"));
            s.push_str("\n\n");
        }
    }
    (name, s)
}

/// Convert an Archidekt deck JSON into sectioned plain text.
pub fn archidekt_json_to_text(v: &serde_json::Value) -> (String, String) {
    let name = v["name"].as_str().unwrap_or("Archidekt deck").to_string();
    // Categories flagged includedInDeck=false are sideboard/maybeboard-like.
    let mut excluded = std::collections::HashSet::new();
    for c in v["categories"].as_array().cloned().unwrap_or_default() {
        if c["includedInDeck"] == serde_json::Value::Bool(false) {
            excluded.insert(c["name"].as_str().unwrap_or("").to_string());
        }
    }
    let mut cmd = vec![];
    let mut main = vec![];
    let mut maybe = vec![];
    for c in v["cards"].as_array().cloned().unwrap_or_default() {
        let qty = c["quantity"].as_u64().unwrap_or(1);
        let nm = c["card"]["oracleCard"]["name"]
            .as_str()
            .unwrap_or("?")
            .to_string();
        let cats: Vec<String> = c["categories"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .filter_map(|x| x.as_str().map(String::from))
            .collect();
        let tags: Vec<String> = cats
            .iter()
            .filter(|c| *c != "Commander")
            .map(|c| format!("#{c}"))
            .collect();
        let line = format!(
            "{qty} {nm}{}{}",
            if tags.is_empty() { "" } else { " " },
            tags.join(" ")
        );
        if cats.iter().any(|c| c == "Commander") {
            cmd.push(line);
        } else if cats.first().map(|c| excluded.contains(c)).unwrap_or(false) {
            maybe.push(line);
        } else {
            main.push(line);
        }
    }
    let mut s = String::new();
    for (t, l) in [("Commander", cmd), ("Deck", main), ("Maybeboard", maybe)] {
        if !l.is_empty() {
            s.push_str(&format!("{t}\n{}\n\n", l.join("\n")));
        }
    }
    (name, s)
}

#[cfg(feature = "net")]
pub fn fetch_deck_url(url: &str) -> Result<(String, String)> {
    let (site, id) = parse_deck_url(url)
        .ok_or_else(|| anyhow::anyhow!("not a recognized Moxfield or Archidekt deck URL: {url}"))?;
    let agent = crate::scryfall::net::agent();
    let api = match site {
        "moxfield" => format!("https://api2.moxfield.com/v3/decks/all/{id}"),
        _ => format!("https://archidekt.com/api/decks/{id}/"),
    };
    let resp = agent
        .get(&api)
        .set("User-Agent", crate::scryfall::net::USER_AGENT)
        .set("Accept", "application/json")
        .call();
    let v: serde_json::Value = match resp {
        Ok(r) => r.into_json()?,
        Err(e) => anyhow::bail!(
            "could not fetch {site} deck {id}: {e}. Next step: export the deck as text from the site and import the file instead."
        ),
    };
    Ok(match site {
        "moxfield" => moxfield_json_to_text(&v),
        _ => archidekt_json_to_text(&v),
    })
}
