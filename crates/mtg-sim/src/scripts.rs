//! Card script sets: our parser plus (optionally) translated Forge scripts. For each card the
//! better-tier definition is used; where both compile exactly they are cross-checked.
use mtg_cards::Card;
use mtg_engine::behavior::{compile, CardDef, Tier};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ForgeIndex {
    /// Forge git commit the scripts came from.
    pub commit: String,
    /// Card name (first face) -> script text.
    pub cards: BTreeMap<String, String>,
    /// Token script name -> script text.
    pub tokens: BTreeMap<String, String>,
}

impl ForgeIndex {
    /// Build from a Forge checkout's `forge-gui/res` directory.
    pub fn from_dir(res: &Path, commit: &str) -> anyhow::Result<ForgeIndex> {
        let mut idx = ForgeIndex {
            commit: commit.into(),
            ..Default::default()
        };
        for entry in walk(&res.join("cardsfolder"))? {
            let text = std::fs::read_to_string(&entry)?;
            if let Some(name) = text.lines().find_map(|l| l.strip_prefix("Name:")) {
                idx.cards.insert(name.trim().to_string(), text.clone());
            }
        }
        for entry in walk(&res.join("tokenscripts"))? {
            let stem = entry.file_stem().unwrap().to_string_lossy().to_string();
            idx.tokens.insert(stem, std::fs::read_to_string(&entry)?);
        }
        Ok(idx)
    }
    pub fn save(&self, path: &Path) -> anyhow::Result<()> {
        let f = std::fs::File::create(path)?;
        let mut w = flate2::write::GzEncoder::new(
            std::io::BufWriter::new(f),
            flate2::Compression::default(),
        );
        serde_json::to_writer(&mut w, self)?;
        w.finish()?;
        Ok(())
    }
    pub fn load(path: &Path) -> anyhow::Result<ForgeIndex> {
        let f = std::fs::File::open(path)?;
        let idx: ForgeIndex =
            serde_json::from_reader(std::io::BufReader::new(flate2::read::GzDecoder::new(f)))?;
        idx.install_tokens();
        Ok(idx)
    }
    /// Make token scripts available to the translator (process-wide, set once).
    pub fn install_tokens(&self) {
        let m: BTreeMap<String, mtg_engine::script::TokenSpec> = self
            .tokens
            .iter()
            .filter_map(|(k, v)| mtg_engine::forge::token_from_script(v).map(|t| (k.clone(), t)))
            .collect();
        let _ = mtg_engine::forge::TOKEN_SCRIPTS.set(m);
    }
    pub fn script_set_id(&self) -> String {
        format!(
            "{}+{}@{}",
            mtg_engine::behavior::COMPILER_VERSION,
            mtg_engine::forge::FORGE_TRANSLATOR_VERSION,
            &self.commit[..self.commit.len().min(10)]
        )
    }
}

fn walk(dir: &Path) -> anyhow::Result<Vec<std::path::PathBuf>> {
    let mut out = vec![];
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d)? {
            let p = e?.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.extension().map(|x| x == "txt").unwrap_or(false) {
                out.push(p);
            }
        }
    }
    out.sort();
    Ok(out)
}

/// Register the subtypes present in the card data (needed by the Forge translator).
pub fn install_subtypes(db: &mtg_cards::CardDb) {
    let mut set = std::collections::BTreeSet::new();
    for c in db.cards() {
        for f in &c.faces {
            for st in &f.type_line.subtypes {
                set.insert(st.clone());
            }
        }
    }
    let _ = mtg_engine::forge::KNOWN_SUBTYPES.set(set);
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CrossCheck {
    /// Both compilers produced exact scripts with the same behavior signature.
    Agree,
    /// Both exact, but the behavior signatures differ (the card is demoted to tier B).
    Disagree(String),
    OnlyParser,
    OnlyForge,
    NoForgeScript,
    Neither,
}

/// Coarse behavior signature used to compare two independent compilations.
fn signature(d: &CardDef) -> Vec<String> {
    let mut v = vec![];
    for f in &d.faces {
        let mut kws: Vec<String> = f.keywords.iter().map(|k| format!("{k:?}")).collect();
        kws.sort();
        v.push(format!("kw {}", kws.join(",")));
        let mut mana: Vec<String> = f
            .mana_abilities
            .iter()
            .map(|m| {
                format!(
                    "{:?}/{}/{}/{}",
                    m.prod,
                    m.life,
                    m.sacrifice,
                    m.tap_others.is_some()
                )
            })
            .collect();
        mana.sort();
        v.push(format!("mana {}", mana.join(";")));
        v.push(format!(
            "etb_tapped {} counters {} cda {}",
            f.enters_tapped,
            f.etb_plus_counters,
            f.cda_count.is_some()
        ));
        let mut trig: Vec<String> = f
            .triggers
            .iter()
            .map(|t| {
                format!(
                    "{:?}: {}",
                    t.event,
                    t.effects
                        .iter()
                        .map(mtg_engine::script::describe)
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            })
            .collect();
        trig.sort();
        v.push(format!("triggers {}", trig.join(" | ")));
        if let Some(sp) = &f.spell {
            v.push(format!(
                "spell {} modes {}",
                sp.effects
                    .iter()
                    .map(mtg_engine::script::describe)
                    .collect::<Vec<_>>()
                    .join(", "),
                sp.modes.len()
            ));
        }
        let mut st: Vec<String> = f.statics.iter().map(|s| format!("{s:?}")).collect();
        st.sort();
        v.push(format!("statics {}", st.join(";")));
        v.push(format!(
            "reductions {:?}",
            f.cost_reductions
                .iter()
                .map(|c| c.generic)
                .collect::<Vec<_>>()
        ));
        let mut ab: Vec<String> = f
            .activated
            .iter()
            .map(|a| match a {
                mtg_engine::behavior::ActivatedDef::Equip { cost } => format!("equip {cost}"),
                mtg_engine::behavior::ActivatedDef::Ability(a) => format!(
                    "{:?}: {}",
                    a.zone,
                    a.effects
                        .iter()
                        .map(mtg_engine::script::describe)
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            })
            .collect();
        ab.sort();
        v.push(format!("abilities {}", ab.join(" | ")));
    }
    v
}

/// Play-hint tags from Forge's AI metadata (DeckHas, DeckHints, DeckNeeds, PlayMain1, SacMe,
/// BuffedBy, HasAttackEffect). Prefixed `forge:` so they are distinguishable from our tags.
pub fn forge_hint_tags(script: &str) -> Vec<String> {
    let mut out = std::collections::BTreeSet::new();
    for line in script.lines() {
        let (k, v) = match line.split_once(':') {
            Some(x) => x,
            None => continue,
        };
        match k {
            "DeckHas" | "DeckHints" | "DeckNeeds" => {
                let kind = match k {
                    "DeckHas" => "has",
                    "DeckHints" => "hints",
                    _ => "needs",
                };
                for part in v.split(['&', '|']) {
                    let part = part.trim();
                    let Some((cat, vals)) = part.split_once('$') else {
                        continue;
                    };
                    for val in vals.split(['&', ',', '|']) {
                        let val = val.trim().to_lowercase().replace(' ', "_");
                        if val.is_empty() {
                            continue;
                        }
                        let cat = cat.trim().to_lowercase();
                        if cat == "ability" {
                            out.insert(format!("forge:{kind}:{val}"));
                        } else {
                            out.insert(format!("forge:{kind}:{cat}:{val}"));
                        }
                    }
                }
            }
            "SVar" => {
                if let Some((name, val)) = v.split_once(':') {
                    match name {
                        "PlayMain1" => {
                            out.insert("forge:ai:play_main1".to_string());
                        }
                        "SacMe" => {
                            out.insert(format!("forge:ai:sac_me:{}", val.trim()));
                        }
                        "BuffedBy" => {
                            for t in val.split(',') {
                                out.insert(format!(
                                    "forge:ai:buffed_by:{}",
                                    t.trim().to_lowercase()
                                ));
                            }
                        }
                        "HasAttackEffect" => {
                            out.insert("forge:ai:has_attack_effect".to_string());
                        }
                        "MustBeBlocked" => {
                            out.insert("forge:ai:must_be_blocked".to_string());
                        }
                        _ => {}
                    }
                }
            }
            "AI" if v.starts_with("RemoveDeck") => {
                out.insert(format!("forge:ai:{}", v.to_lowercase().replace(':', "_")));
            }
            _ => {}
        }
    }
    out.into_iter().collect()
}

/// Compile a card with the parser and, if available, the Forge translator; pick the better.
/// Forge's AI hints are added to the definition's tags either way.
pub fn best_def(card: &Card, forge: Option<&ForgeIndex>) -> (CardDef, CrossCheck) {
    let (mut d, cc) = best_def_inner(card, forge);
    if let Some(text) = forge.and_then(|idx| {
        idx.cards
            .get(&card.faces[0].name)
            .or_else(|| idx.cards.get(&card.name))
    }) {
        for t in forge_hint_tags(text) {
            if !d.tags.contains(&t) {
                d.tags.push(t);
            }
        }
    }
    (d, cc)
}

fn best_def_inner(card: &Card, forge: Option<&ForgeIndex>) -> (CardDef, CrossCheck) {
    let p = compile(card);
    let Some(idx) = forge else {
        return (p, CrossCheck::NoForgeScript);
    };
    let Some(text) = idx
        .cards
        .get(&card.faces[0].name)
        .or_else(|| idx.cards.get(&card.name))
    else {
        let cc = if p.tier == Tier::A {
            CrossCheck::OnlyParser
        } else {
            CrossCheck::NoForgeScript
        };
        return (p, cc);
    };
    let Some(f) = mtg_engine::forge::translate(card, text) else {
        return (p, CrossCheck::NoForgeScript);
    };
    match (p.tier, f.tier) {
        (Tier::A, Tier::A) => {
            let (sp, sf) = (signature(&p), signature(&f));
            if sp == sf {
                (p, CrossCheck::Agree)
            } else {
                let diff: Vec<String> = sp
                    .iter()
                    .zip(sf.iter())
                    .filter(|(a, b)| a != b)
                    .map(|(a, b)| format!("parser `{a}` vs forge `{b}`"))
                    .take(2)
                    .collect();
                let mut d = p;
                d.tier = Tier::B;
                d.notes.push(format!(
                    "parser and Forge translation disagree: {}",
                    diff.join("; ")
                ));
                (d, CrossCheck::Disagree(diff.join("; ")))
            }
        }
        (pt, ft) if ft < pt => (
            f,
            if ft == Tier::A {
                CrossCheck::OnlyForge
            } else {
                CrossCheck::Neither
            },
        ),
        (pt, _) => (
            p,
            if pt == Tier::A {
                CrossCheck::OnlyParser
            } else {
                CrossCheck::Neither
            },
        ),
    }
}

static DEFAULT_FORGE: std::sync::OnceLock<Option<std::sync::Arc<ForgeIndex>>> =
    std::sync::OnceLock::new();

/// The Forge index at `$MTG_TESTER_DATA/forge-index.json.gz`, if it exists (loaded once).
pub fn default_forge() -> Option<std::sync::Arc<ForgeIndex>> {
    DEFAULT_FORGE
        .get_or_init(|| {
            let p = mtg_cards::data_dir().join("forge-index.json.gz");
            if p.exists() {
                ForgeIndex::load(&p).ok().map(std::sync::Arc::new)
            } else {
                None
            }
        })
        .clone()
}

/// Identifier of the script set in use: parser version, plus Forge translator and commit.
pub fn script_set_id(forge: Option<&ForgeIndex>) -> String {
    match forge {
        Some(f) => f.script_set_id(),
        None => mtg_engine::behavior::COMPILER_VERSION.to_string(),
    }
}
