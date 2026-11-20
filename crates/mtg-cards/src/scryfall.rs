//! Scryfall bulk data ingest (Oracle Cards + Rulings) into a canonical [`Snapshot`].
//!
//! Data source: Scryfall (https://scryfall.com). Card data is provided by Scryfall under its
//! terms of use; card text and names are property of Wizards of the Coast.
use crate::color::Colors;
use crate::mana_cost::ManaCost;
use crate::model::*;
use crate::typeline::{CardType, Supertype, TypeLine};
use anyhow::{Context, Result};
use once_cell::sync::Lazy;
use regex::Regex;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::io::{BufRead, BufReader, Read};
use std::path::Path;

/// Layouts that are not cards a Commander deck can contain.
fn is_excluded_layout(layout: &str) -> bool {
    matches!(
        layout,
        "art_series" | "planar" | "scheme" | "vanguard" | "token" | "double_faced_token" | "emblem"
    )
}

fn s(v: &Value, k: &str) -> String {
    v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string()
}
fn opt_s(v: &Value, k: &str) -> Option<String> {
    v.get(k).and_then(|x| x.as_str()).map(|x| x.to_string())
}
fn str_list(v: &Value, k: &str) -> Vec<String> {
    v.get(k)
        .and_then(|x| x.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default()
}

fn parse_face(f: &Value, fallback_colors: Colors) -> Face {
    let type_line_raw = s(f, "type_line");
    let colors = if f.get("colors").is_some() {
        Colors::from_letters(&str_list(f, "colors"))
    } else {
        fallback_colors
    };
    Face {
        name: s(f, "name"),
        mana_cost: ManaCost::parse(&s(f, "mana_cost")).unwrap_or_else(|_| ManaCost::none()),
        type_line: TypeLine::parse(&type_line_raw),
        type_line_raw,
        oracle_text: s(f, "oracle_text"),
        power: opt_s(f, "power"),
        toughness: opt_s(f, "toughness"),
        loyalty: opt_s(f, "loyalty"),
        defense: opt_s(f, "defense"),
        colors,
    }
}

static PARTNER_WITH: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?m)^Partner with ([^(\n]+?)\s*(\(|$)").unwrap());
static PARTNER_GROUP: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?m)^Partner—([^(\n]+?)\s*(\(|$)").unwrap());
static PARTNER_PLAIN: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?m)^Partner\s*(\(|$)").unwrap());
static UP_TO_N: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"A deck can have up to (\w+) cards named").unwrap());

fn word_number(w: &str) -> Option<u32> {
    let words = [
        "zero", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten",
        "eleven", "twelve",
    ];
    words
        .iter()
        .position(|x| x.eq_ignore_ascii_case(w))
        .map(|i| i as u32)
        .or_else(|| w.parse().ok())
}

pub fn commander_flags(faces: &[Face], keywords: &[String]) -> CommanderFlags {
    let front = &faces[0];
    let text = &front.oracle_text;
    let tl = &front.type_line;
    let mut f = CommanderFlags::default();
    let legendary_creature = tl.has_super(Supertype::Legendary) && tl.has(CardType::Creature);
    f.can_be_commander = legendary_creature || text.contains("can be your commander");
    if let Some(c) = PARTNER_WITH.captures(text) {
        f.partner_with = Some(c[1].trim().to_string());
    } else if let Some(c) = PARTNER_GROUP.captures(text) {
        f.partner_group = Some(c[1].trim().to_string());
    } else if PARTNER_PLAIN.is_match(text) {
        f.partner = true;
    }
    f.friends_forever = text.lines().any(|l| l.starts_with("Friends forever"));
    f.doctors_companion = text.lines().any(|l| l.starts_with("Doctor's companion"));
    f.is_doctor = tl.has_sub("Time") && tl.has_sub("Doctor");
    f.choose_a_background = text.lines().any(|l| l.starts_with("Choose a Background"));
    f.is_background = tl.has_sub("Background");
    f.companion = keywords.iter().any(|k| k == "Companion");
    f.any_number_of_copies = text.contains("A deck can have any number of cards named");
    if let Some(c) = UP_TO_N.captures(text) {
        f.max_copies = word_number(&c[1]);
    }
    f
}

pub fn parse_card(v: &Value) -> Option<Card> {
    let layout_s = s(v, "layout");
    let layout = Layout::from_scryfall(&layout_s);
    let top_colors = Colors::from_letters(&str_list(v, "colors"));
    let faces: Vec<Face> = match v.get("card_faces").and_then(|x| x.as_array()) {
        Some(fs) if !fs.is_empty() => fs.iter().map(|f| parse_face(f, top_colors)).collect(),
        _ => vec![parse_face(v, top_colors)],
    };
    let keywords = str_list(v, "keywords");
    let commander = commander_flags(&faces, &keywords);
    let colors = if v.get("colors").is_some() {
        top_colors
    } else {
        faces.iter().fold(Colors::NONE, |a, f| a.union(f.colors))
    };
    let leg = v
        .get("legalities")
        .and_then(|l| l.get("commander"))
        .and_then(|x| x.as_str())
        .unwrap_or("not_legal");
    let related = v
        .get("all_parts")
        .and_then(|x| x.as_array())
        .map(|a| {
            a.iter()
                .map(|p| RelatedPart {
                    name: s(p, "name"),
                    component: s(p, "component"),
                    scryfall_id: s(p, "id"),
                })
                .collect()
        })
        .unwrap_or_default();
    Some(Card {
        oracle_id: s(v, "oracle_id"),
        name: s(v, "name"),
        layout,
        faces,
        mana_value: v.get("cmc").and_then(|x| x.as_f64()).unwrap_or(0.0) as f32,
        colors,
        color_identity: Colors::from_letters(&str_list(v, "color_identity")),
        keywords,
        produced_mana: str_list(v, "produced_mana"),
        commander_legality: match leg {
            "legal" => Legality::Legal,
            "banned" => Legality::Banned,
            "restricted" => Legality::Restricted,
            _ => Legality::NotLegal,
        },
        game_changer: v
            .get("game_changer")
            .and_then(|x| x.as_bool())
            .unwrap_or(false),
        commander,
        edhrec_rank: v
            .get("edhrec_rank")
            .and_then(|x| x.as_u64())
            .map(|x| x as u32),
        related,
        set: s(v, "set"),
        collector_number: s(v, "collector_number"),
        is_token: matches!(layout_s.as_str(), "token" | "double_faced_token")
            || s(v, "set_type") == "token",
    })
}

fn open_lines(path: &Path) -> Result<Box<dyn BufRead>> {
    let f = std::fs::File::open(path).with_context(|| format!("opening {}", path.display()))?;
    let r: Box<dyn Read> = if path.extension().map(|e| e == "gz").unwrap_or(false) {
        Box::new(flate2::read::GzDecoder::new(f))
    } else {
        Box::new(f)
    };
    Ok(Box::new(BufReader::with_capacity(1 << 20, r)))
}

/// Read JSON objects from either JSONL or a JSON array file.
fn read_objects(path: &Path) -> Result<Vec<Value>> {
    let mut r = open_lines(path)?;
    let mut first = String::new();
    // Peek: JSON array files start with '['.
    let mut buf = Vec::new();
    r.read_to_end(&mut buf)?;
    let text = String::from_utf8(buf)?;
    first.push_str(text.trim_start().get(..1).unwrap_or(""));
    if first == "[" {
        Ok(serde_json::from_str::<Vec<Value>>(&text)?)
    } else {
        text.lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| Ok(serde_json::from_str(l)?))
            .collect()
    }
}

/// Build a snapshot from a Scryfall Oracle Cards bulk file and optional rulings file.
pub fn build_snapshot(
    oracle_path: &Path,
    rulings_path: Option<&Path>,
    source_updated_at: &str,
    created_at: &str,
) -> Result<Snapshot> {
    let mut cards = Vec::new();
    let mut tokens = Vec::new();
    for v in read_objects(oracle_path)? {
        let layout = s(&v, "layout");
        let is_tok = matches!(layout.as_str(), "token" | "double_faced_token" | "emblem");
        if is_excluded_layout(&layout) && !is_tok {
            continue;
        }
        // Skip digital-only and funny (Un-) cards that are not commander-legal and not tokens.
        if let Some(c) = parse_card(&v) {
            if is_tok {
                tokens.push(c);
            } else {
                cards.push(c);
            }
        }
    }
    cards.sort_by(|a, b| a.name.cmp(&b.name).then(a.oracle_id.cmp(&b.oracle_id)));
    tokens.sort_by(|a, b| a.name.cmp(&b.name).then(a.oracle_id.cmp(&b.oracle_id)));
    let mut rulings = Vec::new();
    if let Some(rp) = rulings_path {
        for v in read_objects(rp)? {
            rulings.push(Ruling {
                oracle_id: s(&v, "oracle_id"),
                published_at: s(&v, "published_at"),
                source: s(&v, "source"),
                comment: s(&v, "comment"),
            });
        }
        rulings.sort_by(|a, b| {
            a.oracle_id
                .cmp(&b.oracle_id)
                .then(a.published_at.cmp(&b.published_at))
                .then(a.comment.cmp(&b.comment))
        });
    }
    let mut h = Sha256::new();
    h.update(serde_json::to_vec(&cards)?);
    h.update(serde_json::to_vec(&tokens)?);
    let snapshot_id = hex16(&h.finalize());
    Ok(Snapshot {
        schema_version: SNAPSHOT_SCHEMA_VERSION,
        snapshot_id,
        source: "scryfall:oracle_cards".into(),
        source_updated_at: source_updated_at.into(),
        created_at: created_at.into(),
        cards,
        tokens,
        rulings,
    })
}

pub fn hex16(bytes: &[u8]) -> String {
    bytes.iter().take(8).map(|b| format!("{b:02x}")).collect()
}

pub fn save_snapshot(snap: &Snapshot, path: &Path) -> Result<()> {
    if let Some(p) = path.parent() {
        std::fs::create_dir_all(p)?;
    }
    let f = std::fs::File::create(path)?;
    let mut w =
        flate2::write::GzEncoder::new(std::io::BufWriter::new(f), flate2::Compression::default());
    serde_json::to_writer(&mut w, snap)?;
    w.finish()?;
    Ok(())
}

pub fn load_snapshot(path: &Path) -> Result<Snapshot> {
    let r = open_lines(path)?;
    let snap: Snapshot = serde_json::from_reader(r)
        .with_context(|| format!("parsing snapshot {}", path.display()))?;
    if snap.schema_version != SNAPSHOT_SCHEMA_VERSION {
        anyhow::bail!(
            "snapshot {} has schema version {}, expected {}; run `mtg cards update`",
            path.display(),
            snap.schema_version,
            SNAPSHOT_SCHEMA_VERSION
        );
    }
    Ok(snap)
}

#[cfg(feature = "net")]
pub mod net {
    //! Downloading Scryfall bulk files. Scryfall asks for a descriptive User-Agent, an Accept
    //! header, and at most ~10 requests/second; bulk files should be fetched at most daily.
    use anyhow::{Context, Result};
    use std::path::{Path, PathBuf};

    pub const USER_AGENT: &str = concat!("mtg-tester/", env!("CARGO_PKG_VERSION"));

    pub struct BulkInfo {
        pub kind: String,
        pub updated_at: String,
        pub url: String,
    }

    pub fn agent() -> ureq::Agent {
        ureq::AgentBuilder::new()
            .try_proxy_from_env(true)
            .timeout(std::time::Duration::from_secs(300))
            .build()
    }

    pub fn bulk_index() -> Result<Vec<BulkInfo>> {
        let v: serde_json::Value = agent()
            .get("https://api.scryfall.com/bulk-data")
            .set("User-Agent", USER_AGENT)
            .set("Accept", "application/json")
            .call()
            .context("fetching Scryfall bulk-data index")?
            .into_json()?;
        let mut out = vec![];
        for x in v["data"].as_array().cloned().unwrap_or_default() {
            let url = x
                .get("jsonl_download_uri")
                .or(x.get("download_uri"))
                .and_then(|u| u.as_str())
                .unwrap_or("")
                .to_string();
            out.push(BulkInfo {
                kind: x["type"].as_str().unwrap_or("").into(),
                updated_at: x["updated_at"].as_str().unwrap_or("").into(),
                url,
            });
        }
        Ok(out)
    }

    pub fn download(url: &str, dest: &Path) -> Result<PathBuf> {
        std::fs::create_dir_all(dest.parent().unwrap())?;
        let resp = agent()
            .get(url)
            .set("User-Agent", USER_AGENT)
            .call()
            .with_context(|| format!("downloading {url}"))?;
        let tmp = dest.with_extension("part");
        let mut f = std::fs::File::create(&tmp)?;
        std::io::copy(&mut resp.into_reader(), &mut f)?;
        std::fs::rename(&tmp, dest)?;
        Ok(dest.to_path_buf())
    }
}
