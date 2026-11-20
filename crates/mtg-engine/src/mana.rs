//! Mana types, mana pools and the least-harm mana payment solver.
//!
//! The solver chooses which mana sources to activate (and which color each produces) so that
//! the mana pool plus produced mana pays a cost, minimizing a harm score: base cost of tapping
//! the source, life paid, and wasted (unused) mana. It is exact (branch and bound) up to a node
//! budget; past the budget it returns the best solution found and reports `budget_hit`.
use mtg_cards::{Color, ManaCost, ManaSymbol};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum ManaType {
    W,
    U,
    B,
    R,
    G,
    C,
}

impl ManaType {
    pub const ALL: [ManaType; 6] = [
        ManaType::W,
        ManaType::U,
        ManaType::B,
        ManaType::R,
        ManaType::G,
        ManaType::C,
    ];
    pub const COLORS: [ManaType; 5] = [
        ManaType::W,
        ManaType::U,
        ManaType::B,
        ManaType::R,
        ManaType::G,
    ];
    pub fn from_color(c: Color) -> ManaType {
        match c {
            Color::W => ManaType::W,
            Color::U => ManaType::U,
            Color::B => ManaType::B,
            Color::R => ManaType::R,
            Color::G => ManaType::G,
        }
    }
    pub fn from_letter(s: &str) -> Option<ManaType> {
        match s {
            "W" => Some(ManaType::W),
            "U" => Some(ManaType::U),
            "B" => Some(ManaType::B),
            "R" => Some(ManaType::R),
            "G" => Some(ManaType::G),
            "C" => Some(ManaType::C),
            _ => None,
        }
    }
    pub fn color(self) -> Option<Color> {
        match self {
            ManaType::W => Some(Color::W),
            ManaType::U => Some(Color::U),
            ManaType::B => Some(Color::B),
            ManaType::R => Some(Color::R),
            ManaType::G => Some(Color::G),
            ManaType::C => None,
        }
    }
    pub fn idx(self) -> usize {
        self as usize
    }
    fn bit(self) -> u8 {
        1 << (self as u8)
    }
}

/// A set of mana types (6-bit).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct ManaTypeSet(pub u8);
impl ManaTypeSet {
    pub fn of(ts: &[ManaType]) -> Self {
        ManaTypeSet(ts.iter().fold(0, |a, t| a | t.bit()))
    }
    pub fn contains(self, t: ManaType) -> bool {
        self.0 & t.bit() != 0
    }
    pub fn iter(self) -> impl Iterator<Item = ManaType> {
        ManaType::ALL.into_iter().filter(move |t| self.contains(*t))
    }
    pub fn count(self) -> u32 {
        self.0.count_ones()
    }
    pub fn union(self, o: Self) -> Self {
        ManaTypeSet(self.0 | o.0)
    }
}

/// A unit of mana in a pool.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ManaUnit {
    pub ty: ManaType,
    pub snow: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ManaPool {
    pub units: Vec<ManaUnit>,
}

impl ManaPool {
    pub fn add(&mut self, ty: ManaType, snow: bool) {
        self.units.push(ManaUnit { ty, snow });
        self.units.sort();
    }
    pub fn is_empty(&self) -> bool {
        self.units.is_empty()
    }
    pub fn len(&self) -> usize {
        self.units.len()
    }
    pub fn clear(&mut self) {
        self.units.clear();
    }
}

/// One mana output of a source activation: produces one unit whose type is chosen from `choices`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutputSlot {
    pub choices: ManaTypeSet,
}

/// One way to activate a source.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SourceOption {
    /// Each slot yields one unit. "Three mana of any one color" is expressed with `same_type = true`.
    pub slots: Vec<OutputSlot>,
    /// All slots must produce the same type.
    pub same_type: bool,
    pub life_cost: u32,
    pub extra_harm: f64,
    /// Generic mana this activation itself costs (filter sources such as "{1}, {T}: Add {U}{B}").
    /// It must be paid from other mana: at least this much must come from the pool or from
    /// sources without an input cost.
    #[serde(default)]
    pub input_generic: u32,
}

/// A mana source the solver may use (each at most once, e.g. one tap).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ManaSource {
    pub id: u32,
    pub options: Vec<SourceOption>,
    /// Harm of using this source at all (e.g. tapping a creature is worse than a land).
    pub base_harm: f64,
    pub snow: bool,
}

/// Units the solver reasons about: a pool unit (fixed) or a produced slot (choice set).
#[derive(Debug, Clone, Copy)]
struct Unit {
    choices: ManaTypeSet,
    snow: bool,
    /// Group id for same_type constraints (u32::MAX = none).
    group: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Activation {
    pub source: u32,
    pub option: usize,
    /// Type produced by each slot.
    pub produced: Vec<ManaType>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Payment {
    pub activations: Vec<Activation>,
    /// Life paid for Phyrexian symbols.
    pub phyrexian_life: u32,
    /// Life paid as part of mana ability costs.
    pub ability_life: u32,
    pub harm: f64,
    /// Units (from pool + produced) consumed by the cost, as types.
    pub spent: Vec<ManaUnit>,
    pub budget_hit: bool,
}

pub const LIFE_HARM: f64 = 1.5;
pub const WASTE_HARM: f64 = 0.4;

/// Cost after choosing modes for Phyrexian and mono-hybrid symbols.
#[derive(Debug, Clone, Default)]
struct Slots {
    /// Each requirement accepts a set of types.
    reqs: Vec<(ManaTypeSet, bool /*snow*/)>,
    generic: u32,
    life: u32,
}

fn color_set(c: Color) -> ManaTypeSet {
    ManaTypeSet::of(&[ManaType::from_color(c)])
}

/// Expand a cost into slot variants (one per combination of Phyrexian/mono-hybrid modes).
fn expand(cost: &ManaCost, life_available: i64, allow_phyrexian_life: bool) -> Vec<Slots> {
    let mut variants = vec![Slots::default()];
    for s in &cost.symbols {
        let mut next = Vec::new();
        for v in variants {
            match s {
                ManaSymbol::Generic(n) => {
                    let mut v = v;
                    v.generic += n;
                    next.push(v);
                }
                ManaSymbol::X => next.push(v),
                ManaSymbol::Colored(c) => {
                    let mut v = v;
                    v.reqs.push((color_set(*c), false));
                    next.push(v);
                }
                ManaSymbol::Colorless => {
                    let mut v = v;
                    v.reqs.push((ManaTypeSet::of(&[ManaType::C]), false));
                    next.push(v);
                }
                ManaSymbol::Snow => {
                    let mut v = v;
                    v.reqs.push((ManaTypeSet(0b111111), true));
                    next.push(v);
                }
                ManaSymbol::Hybrid(a, b) => {
                    let mut v = v;
                    v.reqs.push((color_set(*a).union(color_set(*b)), false));
                    next.push(v);
                }
                ManaSymbol::ColorlessHybrid(c) => {
                    let mut v = v;
                    v.reqs
                        .push((color_set(*c).union(ManaTypeSet::of(&[ManaType::C])), false));
                    next.push(v);
                }
                ManaSymbol::MonoHybrid(c) => {
                    let mut a = v.clone();
                    a.reqs.push((color_set(*c), false));
                    next.push(a);
                    let mut b = v;
                    b.generic += 2;
                    next.push(b);
                }
                ManaSymbol::Phyrexian(c) | ManaSymbol::HybridPhyrexian(c, _) => {
                    let set = match s {
                        ManaSymbol::HybridPhyrexian(a, b) => color_set(*a).union(color_set(*b)),
                        _ => color_set(*c),
                    };
                    let mut a = v.clone();
                    a.reqs.push((set, false));
                    next.push(a);
                    if allow_phyrexian_life {
                        let mut b = v;
                        b.life += 2;
                        next.push(b);
                    }
                }
            }
        }
        variants = next;
    }
    variants.retain(|v| (v.life as i64) < life_available || v.life == 0);
    variants
}

/// Can `units` satisfy `slots`? Bipartite matching (Kuhn) of requirements to units, with
/// same-type groups enumerated over the group's possible types.
fn feasible(units: &[Unit], slots: &Slots) -> bool {
    let need = slots.reqs.len() + slots.generic as usize;
    if units.len() < need {
        return false;
    }
    // Enumerate fixed types for same_type groups (usually zero or one group, few types).
    let mut groups: Vec<u32> = units
        .iter()
        .filter(|u| u.group != u32::MAX)
        .map(|u| u.group)
        .collect();
    groups.sort();
    groups.dedup();
    if groups.is_empty() {
        return matching(units, slots);
    }
    fn rec(units: &mut Vec<Unit>, groups: &[u32], slots: &Slots) -> bool {
        let Some((&g, rest)) = groups.split_first() else {
            return matching(units, slots);
        };
        let choices = units.iter().find(|u| u.group == g).unwrap().choices;
        for t in choices.iter() {
            let saved: Vec<(usize, ManaTypeSet)> = units
                .iter()
                .enumerate()
                .filter(|(_, u)| u.group == g)
                .map(|(i, u)| (i, u.choices))
                .collect();
            for (i, _) in &saved {
                units[*i].choices = ManaTypeSet::of(&[t]);
            }
            let ok = rec(units, rest, slots);
            for (i, c) in saved {
                units[i].choices = c;
            }
            if ok {
                return true;
            }
        }
        false
    }
    let mut u = units.to_vec();
    rec(&mut u, &groups, slots)
}

fn matching(units: &[Unit], slots: &Slots) -> bool {
    // Colored/specific requirements first via augmenting paths; generic needs only a count.
    let n = units.len();
    let mut owner: Vec<Option<usize>> = vec![None; n];
    fn try_req(
        r: usize,
        reqs: &[(ManaTypeSet, bool)],
        units: &[Unit],
        owner: &mut [Option<usize>],
        seen: &mut [bool],
    ) -> bool {
        for u in 0..units.len() {
            if seen[u] {
                continue;
            }
            let (set, snow) = reqs[r];
            if units[u].choices.0 & set.0 == 0 || (snow && !units[u].snow) {
                continue;
            }
            seen[u] = true;
            if owner[u].is_none() || try_req(owner[u].unwrap(), reqs, units, owner, seen) {
                owner[u] = Some(r);
                return true;
            }
        }
        false
    }
    // Most constrained requirements first (fewer acceptable units).
    let mut order: Vec<usize> = (0..slots.reqs.len()).collect();
    order.sort_by_key(|&r| {
        units
            .iter()
            .filter(|u| u.choices.0 & slots.reqs[r].0 .0 != 0)
            .count()
    });
    for r in order {
        let mut seen = vec![false; n];
        if !try_req(r, &slots.reqs, units, &mut owner, &mut seen) {
            return false;
        }
    }
    let free = owner.iter().filter(|o| o.is_none()).count();
    free >= slots.generic as usize
}

/// Assign concrete types for the chosen units (after feasibility is known). Returns spent units
/// and the produced type of each unit index.
fn assign(units: &[Unit], slots: &Slots) -> Option<(Vec<ManaType>, Vec<bool>)> {
    // Brute-force-free approach: fix group types by trying, then match; record owners.
    let mut groups: Vec<u32> = units
        .iter()
        .filter(|u| u.group != u32::MAX)
        .map(|u| u.group)
        .collect();
    groups.sort();
    groups.dedup();
    let mut u = units.to_vec();
    fn fix(u: &mut Vec<Unit>, groups: &[u32], slots: &Slots) -> bool {
        let Some((&g, rest)) = groups.split_first() else {
            return matching(u, slots);
        };
        let choices = u.iter().find(|x| x.group == g).unwrap().choices;
        for t in choices.iter() {
            let saved: Vec<(usize, ManaTypeSet)> = u
                .iter()
                .enumerate()
                .filter(|(_, x)| x.group == g)
                .map(|(i, x)| (i, x.choices))
                .collect();
            for (i, _) in &saved {
                u[*i].choices = ManaTypeSet::of(&[t]);
            }
            if fix(u, rest, slots) {
                return true;
            }
            for (i, c) in saved {
                u[i].choices = c;
            }
        }
        false
    }
    if !fix(&mut u, &groups, slots) {
        return None;
    }
    // Re-run matching while recording owners.
    let n = u.len();
    let mut owner: Vec<Option<usize>> = vec![None; n];
    fn try_req(
        r: usize,
        reqs: &[(ManaTypeSet, bool)],
        units: &[Unit],
        owner: &mut [Option<usize>],
        seen: &mut [bool],
    ) -> bool {
        for x in 0..units.len() {
            if seen[x] {
                continue;
            }
            let (set, snow) = reqs[r];
            if units[x].choices.0 & set.0 == 0 || (snow && !units[x].snow) {
                continue;
            }
            seen[x] = true;
            if owner[x].is_none() || try_req(owner[x].unwrap(), reqs, units, owner, seen) {
                owner[x] = Some(r);
                return true;
            }
        }
        false
    }
    let mut order: Vec<usize> = (0..slots.reqs.len()).collect();
    order.sort_by_key(|&r| {
        u.iter()
            .filter(|x| x.choices.0 & slots.reqs[r].0 .0 != 0)
            .count()
    });
    for r in order {
        let mut seen = vec![false; n];
        if !try_req(r, &slots.reqs, &u, &mut owner, &mut seen) {
            return None;
        }
    }
    let mut types = vec![ManaType::C; n];
    let mut used = vec![false; n];
    for i in 0..n {
        let bit: u32 = match owner[i] {
            Some(r) => (u[i].choices.0 & slots.reqs[r].0 .0).trailing_zeros(),
            None => {
                // Free unit: pick its least valuable choice (colorless first, then W..G).
                let c = u[i].choices.0;
                if c & ManaType::C.bit() != 0 {
                    ManaType::C as u32
                } else {
                    c.trailing_zeros()
                }
            }
        };
        types[i] = ManaType::ALL[bit.min(5) as usize];
        used[i] = owner[i].is_some();
    }
    // Mark generic-paying units: the first `generic` free units, preferring pool units (lower index).
    let mut g = slots.generic;
    for i in 0..n {
        if g == 0 {
            break;
        }
        if !used[i] {
            used[i] = true;
            g -= 1;
        }
    }
    Some((types, used))
}

pub struct SolveRequest<'a> {
    pub cost: &'a ManaCost,
    pub pool: &'a ManaPool,
    pub sources: &'a [ManaSource],
    pub life: i64,
    pub allow_phyrexian_life: bool,
    pub node_budget: u64,
}

/// Find the least-harm payment, or None if the cost cannot be paid.
pub fn solve(req: &SolveRequest) -> Option<Payment> {
    let variants = expand(req.cost, req.life, req.allow_phyrexian_life);
    let pool_units: Vec<Unit> = req
        .pool
        .units
        .iter()
        .map(|u| Unit {
            choices: ManaTypeSet::of(&[u.ty]),
            snow: u.snow,
            group: u32::MAX,
        })
        .collect();
    // Sort sources by cheapest option harm (more flexible sources later), ties by id.
    let mut order: Vec<usize> = (0..req.sources.len()).collect();
    let src_min_harm = |s: &ManaSource| {
        s.base_harm
            + s.options
                .iter()
                .map(|o| o.life_cost as f64 * LIFE_HARM + o.extra_harm)
                .fold(f64::INFINITY, f64::min)
    };
    let flex = |s: &ManaSource| {
        s.options
            .iter()
            .map(|o| o.slots.iter().map(|sl| sl.choices.count()).sum::<u32>())
            .max()
            .unwrap_or(0)
    };
    // Interchangeable sources (same options, harm, snow) get the same signature and are adjacent
    // in the order; the search then only decides how many of them to use (symmetry breaking).
    let sig = |s: &ManaSource| format!("{:?}|{}|{}", s.options, s.base_harm, s.snow);
    order.sort_by(|&a, &b| {
        let (sa, sb) = (&req.sources[a], &req.sources[b]);
        src_min_harm(sa)
            .partial_cmp(&src_min_harm(sb))
            .unwrap()
            .then(flex(sa).cmp(&flex(sb)))
            .then(sig(sa).cmp(&sig(sb)))
            .then(sa.id.cmp(&sb.id))
    });
    let sigs: Vec<String> = order.iter().map(|&i| sig(&req.sources[i])).collect();
    // next_group[k] = first position after k with a different signature
    let mut next_group = vec![order.len(); order.len()];
    for k in (0..order.len()).rev() {
        next_group[k] = if k + 1 < order.len() && sigs[k + 1] == sigs[k] {
            next_group[k + 1]
        } else {
            k + 1
        };
    }
    let mut best: Option<(f64, Vec<(usize, usize)>, usize)> = None; // (harm, chosen (src, option), variant)
    let mut nodes = 0u64;
    let mut budget_hit = false;
    for (vi, slots) in variants.iter().enumerate() {
        let life_harm = slots.life as f64 * LIFE_HARM;
        // Necessary-condition precheck with every source's union of options.
        let mut all = pool_units.clone();
        for s in req.sources.iter() {
            let maxslots = s.options.iter().map(|o| o.slots.len()).max().unwrap_or(0);
            let mut u = ManaTypeSet(0);
            for o in &s.options {
                for sl in &o.slots {
                    u = u.union(sl.choices);
                }
            }
            for _ in 0..maxslots {
                all.push(Unit {
                    choices: u,
                    snow: s.snow,
                    group: u32::MAX,
                });
            }
        }
        if !matching(&all, slots) {
            continue;
        }
        let mut chosen: Vec<(usize, usize)> = Vec::new();
        let mut units = pool_units.clone();
        let need = slots.reqs.len() + slots.generic as usize;
        let base0 = pool_units.len();
        #[allow(clippy::too_many_arguments)]
        fn dfs(
            k: usize,
            order: &[usize],
            req: &SolveRequest,
            slots: &Slots,
            units: &mut Vec<Unit>,
            chosen: &mut Vec<(usize, usize)>,
            harm: f64,
            need: usize,
            best: &mut Option<(f64, Vec<(usize, usize)>, usize)>,
            vi: usize,
            nodes: &mut u64,
            budget_hit: &mut bool,
            remaining_units: &[usize],
            next_group: &[usize],
            extra: u32,
            base: usize,
            max_input: u32,
        ) {
            *nodes += 1;
            if *nodes > req.node_budget {
                *budget_hit = true;
                return;
            }
            if let Some((bh, _, _)) = best {
                if harm >= *bh - 1e-9 {
                    return;
                }
            }
            let total_need = need + extra as usize;
            if units.len() >= total_need
                && base >= max_input as usize
                && feasible(units, &with_extra(slots, extra))
            {
                let waste = (units.len() - total_need) as f64 * WASTE_HARM;
                let total = harm + waste;
                if best.as_ref().map(|b| total < b.0 - 1e-9).unwrap_or(true) {
                    *best = Some((total, chosen.clone(), vi));
                }
                return;
            }
            if k == order.len() || units.len() + remaining_units[k] < need {
                return;
            }
            let si = order[k];
            let s = &req.sources[si];
            for (oi, o) in s.options.iter().enumerate() {
                let group = if o.same_type && o.slots.len() > 1 {
                    (si * 16 + oi) as u32
                } else {
                    u32::MAX
                };
                let before = units.len();
                for sl in &o.slots {
                    units.push(Unit {
                        choices: sl.choices,
                        snow: s.snow,
                        group,
                    });
                }
                chosen.push((si, oi));
                let h = harm + s.base_harm + o.life_cost as f64 * LIFE_HARM + o.extra_harm;
                let nb = if o.input_generic == 0 {
                    base + o.slots.len()
                } else {
                    base
                };
                dfs(
                    k + 1,
                    order,
                    req,
                    slots,
                    units,
                    chosen,
                    h,
                    need,
                    best,
                    vi,
                    nodes,
                    budget_hit,
                    remaining_units,
                    next_group,
                    extra + o.input_generic,
                    nb,
                    max_input.max(o.input_generic),
                );
                chosen.pop();
                units.truncate(before);
            }
            // Skipping this source skips the rest of its identical group too.
            dfs(
                next_group[k],
                order,
                req,
                slots,
                units,
                chosen,
                harm,
                need,
                best,
                vi,
                nodes,
                budget_hit,
                remaining_units,
                next_group,
                extra,
                base,
                max_input,
            );
        }
        // remaining_units[k] = max units obtainable from order[k..]
        let mut remaining = vec![0usize; order.len() + 1];
        for k in (0..order.len()).rev() {
            let s = &req.sources[order[k]];
            remaining[k] =
                remaining[k + 1] + s.options.iter().map(|o| o.slots.len()).max().unwrap_or(0);
        }
        dfs(
            0,
            &order,
            req,
            slots,
            &mut units,
            &mut chosen,
            life_harm,
            need,
            &mut best,
            vi,
            &mut nodes,
            &mut budget_hit,
            &remaining,
            &next_group,
            0,
            base0,
            0,
        );
    }
    let (harm, chosen, vi) = best?;
    let slots = &variants[vi];
    // Rebuild units in the chosen order to assign types.
    let mut units = pool_units.clone();
    let mut spans = vec![];
    for &(si, oi) in &chosen {
        let s = &req.sources[si];
        let o = &s.options[oi];
        let group = if o.same_type && o.slots.len() > 1 {
            (si * 16 + oi) as u32
        } else {
            u32::MAX
        };
        let start = units.len();
        for sl in &o.slots {
            units.push(Unit {
                choices: sl.choices,
                snow: s.snow,
                group,
            });
        }
        spans.push((si, oi, start, units.len()));
    }
    let extra: u32 = chosen
        .iter()
        .map(|&(si, oi)| req.sources[si].options[oi].input_generic)
        .sum();
    let (types, used) = assign(&units, &with_extra(slots, extra))?;
    let activations = spans
        .iter()
        .map(|&(si, oi, a, b)| Activation {
            source: req.sources[si].id,
            option: oi,
            produced: types[a..b].to_vec(),
        })
        .collect();
    let spent = (0..units.len())
        .filter(|&i| used[i])
        .map(|i| ManaUnit {
            ty: types[i],
            snow: units[i].snow,
        })
        .collect();
    let ability_life = chosen
        .iter()
        .map(|&(si, oi)| req.sources[si].options[oi].life_cost)
        .sum();
    Some(Payment {
        activations,
        phyrexian_life: slots.life,
        ability_life,
        harm,
        spent,
        budget_hit,
    })
}

fn with_extra(slots: &Slots, extra: u32) -> Slots {
    if extra == 0 {
        return slots.clone();
    }
    let mut s = slots.clone();
    s.generic += extra;
    s
}

/// Generic mana consumed by the inputs of the chosen activations (part of `Payment::spent`).
pub fn input_generic_of(req: &SolveRequest, p: &Payment) -> u32 {
    p.activations
        .iter()
        .map(|a| {
            req.sources
                .iter()
                .find(|s| s.id == a.source)
                .map(|s| s.options[a.option].input_generic)
                .unwrap_or(0)
        })
        .sum()
}

/// Brute-force reference: enumerate every subset/option/color assignment. Exponential; tests only.
pub fn brute_force_min_harm(req: &SolveRequest) -> Option<f64> {
    let variants = expand(req.cost, req.life, req.allow_phyrexian_life);
    let mut best: Option<f64> = None;
    let n = req.sources.len();
    // choice per source: 0 = skip, k = option k-1
    let mut choice = vec![0usize; n];
    loop {
        let mut harm = 0.0;
        let mut units: Vec<Vec<ManaTypeSet>> = Vec::new(); // per unit list of fixed alternatives (same_type expanded later)
        let mut groups: Vec<(Vec<OutputSlot>, bool)> = Vec::new();
        let mut inputs = 0u32;
        let mut base = req.pool.units.len();
        let mut max_input = 0u32;
        for (i, &c) in choice.iter().enumerate() {
            if c > 0 {
                let s = &req.sources[i];
                let o = &s.options[c - 1];
                harm += s.base_harm + o.life_cost as f64 * LIFE_HARM + o.extra_harm;
                groups.push((o.slots.clone(), o.same_type));
                inputs += o.input_generic;
                max_input = max_input.max(o.input_generic);
                if o.input_generic == 0 {
                    base += o.slots.len();
                }
            }
        }
        let _ = &mut units;
        // Enumerate concrete types for every produced slot.
        let mut concrete: Vec<Vec<ManaType>> = vec![req.pool.units.iter().map(|u| u.ty).collect()];
        let mut snows: Vec<bool> = req.pool.units.iter().map(|u| u.snow).collect();
        let mut gi = 0;
        for (i, &c) in choice.iter().enumerate() {
            if c == 0 {
                continue;
            }
            let (slots, same) = &groups[gi];
            gi += 1;
            let snow = req.sources[i].snow;
            let mut next = vec![];
            if *same && slots.len() > 1 {
                for t in slots[0].choices.iter() {
                    for base in &concrete {
                        let mut b = base.clone();
                        b.extend(std::iter::repeat(t).take(slots.len()));
                        next.push(b);
                    }
                }
            } else {
                next = concrete.clone();
                for sl in slots {
                    let mut nn = vec![];
                    for base in &next {
                        for t in sl.choices.iter() {
                            let mut b = base.clone();
                            b.push(t);
                            nn.push(b);
                        }
                    }
                    next = nn;
                }
            }
            concrete = next;
            snows.extend(std::iter::repeat(snow).take(slots.len()));
        }
        for v0 in &variants {
            if base < max_input as usize {
                break;
            }
            let v = &with_extra(v0, inputs);
            let need = v.reqs.len() + v.generic as usize;
            for types in &concrete {
                // exact check by trying all assignments of requirements to units (permutations via matching on fixed types is exact)
                let us: Vec<Unit> = types
                    .iter()
                    .zip(&snows)
                    .map(|(t, s)| Unit {
                        choices: ManaTypeSet::of(&[*t]),
                        snow: *s,
                        group: u32::MAX,
                    })
                    .collect();
                if us.len() >= need && matching(&us, v) {
                    let total =
                        harm + v.life as f64 * LIFE_HARM + (us.len() - need) as f64 * WASTE_HARM;
                    if best.map(|b| total < b).unwrap_or(true) {
                        best = Some(total);
                    }
                }
            }
        }
        // next choice vector
        let mut i = 0;
        loop {
            if i == n {
                return best;
            }
            choice[i] += 1;
            if choice[i] > req.sources[i].options.len() {
                choice[i] = 0;
                i += 1;
            } else {
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand::{Rng, SeedableRng};

    fn src(id: u32, opts: Vec<(Vec<&[ManaType]>, bool, u32)>, base: f64) -> ManaSource {
        ManaSource {
            id,
            options: opts
                .into_iter()
                .map(|(sl, same, life)| SourceOption {
                    slots: sl
                        .into_iter()
                        .map(|c| OutputSlot {
                            choices: ManaTypeSet::of(c),
                        })
                        .collect(),
                    same_type: same,
                    life_cost: life,
                    extra_harm: 0.0,
                    input_generic: 0,
                })
                .collect(),
            base_harm: base,
            snow: false,
        }
    }
    use ManaType::*;

    fn req<'a>(
        cost: &'a ManaCost,
        pool: &'a ManaPool,
        sources: &'a [ManaSource],
    ) -> SolveRequest<'a> {
        SolveRequest {
            cost,
            pool,
            sources,
            life: 40,
            allow_phyrexian_life: true,
            node_budget: 1_000_000,
        }
    }

    #[test]
    fn simple_payment() {
        let cost = ManaCost::parse("{1}{G}").unwrap();
        let pool = ManaPool::default();
        let s = vec![
            src(1, vec![(vec![&[G]], false, 0)], 1.0),
            src(2, vec![(vec![&[U]], false, 0)], 1.0),
            src(3, vec![(vec![&[W, U, B, R, G]], false, 0)], 1.0),
        ];
        let p = solve(&req(&cost, &pool, &s)).unwrap();
        // Should not use the any-color source (flexibility preserved).
        let ids: Vec<u32> = p.activations.iter().map(|a| a.source).collect();
        assert_eq!(ids, vec![1, 2]);
    }

    #[test]
    fn hybrid_and_phyrexian() {
        let cost = ManaCost::parse("{W/U}{B/P}").unwrap();
        let pool = ManaPool::default();
        let s = vec![src(1, vec![(vec![&[U]], false, 0)], 1.0)];
        let p = solve(&req(&cost, &pool, &s)).unwrap();
        assert_eq!(p.phyrexian_life, 2);
        let cost2 = ManaCost::parse("{2/R}").unwrap();
        let s2 = vec![
            src(1, vec![(vec![&[C]], false, 0)], 1.0),
            src(2, vec![(vec![&[C]], false, 0)], 1.0),
        ];
        assert!(solve(&req(&cost2, &pool, &s2)).is_some());
    }

    #[test]
    fn sol_ring_and_same_type() {
        let cost = ManaCost::parse("{3}{G}{G}").unwrap();
        let pool = ManaPool::default();
        let s = vec![
            src(1, vec![(vec![&[C], &[C]], false, 0)], 1.0),
            src(
                2,
                vec![(
                    vec![&[W, U, B, R, G], &[W, U, B, R, G], &[W, U, B, R, G]],
                    true,
                    0,
                )],
                1.0,
            ),
        ];
        let p = solve(&req(&cost, &pool, &s)).unwrap();
        assert_eq!(p.activations.len(), 2);
        let lotus = p.activations.iter().find(|a| a.source == 2).unwrap();
        assert_eq!(lotus.produced, vec![G, G, G]);
    }

    #[test]
    fn impossible() {
        let cost = ManaCost::parse("{R}").unwrap();
        let pool = ManaPool::default();
        let s = vec![src(1, vec![(vec![&[G]], false, 0)], 1.0)];
        assert!(solve(&req(&cost, &pool, &s)).is_none());
        assert!(brute_force_min_harm(&req(&cost, &pool, &s)).is_none());
    }

    #[test]
    fn pool_is_used_first() {
        let cost = ManaCost::parse("{1}").unwrap();
        let mut pool = ManaPool::default();
        pool.add(R, false);
        let s = vec![src(1, vec![(vec![&[G]], false, 0)], 1.0)];
        let p = solve(&req(&cost, &pool, &s)).unwrap();
        assert!(p.activations.is_empty());
    }

    #[test]
    fn pain_land_prefers_colorless_when_enough() {
        let cost = ManaCost::parse("{1}").unwrap();
        let pool = ManaPool::default();
        let s = vec![src(
            1,
            vec![(vec![&[C]], false, 0), (vec![&[R, G]], false, 1)],
            1.0,
        )];
        let p = solve(&req(&cost, &pool, &s)).unwrap();
        assert_eq!(p.activations[0].option, 0);
        assert_eq!(p.ability_life, 0);
    }

    fn random_instance(rng: &mut impl Rng) -> (ManaCost, ManaPool, Vec<ManaSource>) {
        let syms = [
            "{W}", "{U}", "{B}", "{R}", "{G}", "{C}", "{1}", "{2}", "{W/U}", "{B/G}", "{2/R}",
            "{G/P}", "{U/R/P}",
        ];
        let mut cost = String::new();
        for _ in 0..rng.gen_range(1..=4) {
            cost.push_str(syms[rng.gen_range(0..syms.len())]);
        }
        let cost = ManaCost::parse(&cost).unwrap();
        let mut pool = ManaPool::default();
        for _ in 0..rng.gen_range(0..=1) {
            pool.add(ManaType::ALL[rng.gen_range(0..6)], false);
        }
        let n = rng.gen_range(0..=6);
        let mut sources = vec![];
        for id in 0..n {
            // Duplicates exercise the symmetry breaking for interchangeable sources.
            if id > 0 && rng.gen_bool(0.35) {
                let mut dup: ManaSource = sources.last().cloned().unwrap();
                dup.id = id;
                sources.push(dup);
                continue;
            }
            let nopt = rng.gen_range(1..=2);
            let mut opts = vec![];
            for _ in 0..nopt {
                let nslots = if rng.gen_bool(0.2) { 2 } else { 1 };
                let mut slots = vec![];
                let same = nslots > 1 && rng.gen_bool(0.5);
                let mask = loop {
                    let m: u8 = rng.gen_range(1..64);
                    if m.count_ones() <= 3 || rng.gen_bool(0.2) {
                        break m;
                    }
                };
                for _ in 0..nslots {
                    slots.push(OutputSlot {
                        choices: ManaTypeSet(mask),
                    });
                }
                let input = if nslots == 2 && rng.gen_bool(0.3) {
                    1
                } else {
                    0
                };
                opts.push(SourceOption {
                    slots,
                    same_type: same,
                    life_cost: if rng.gen_bool(0.2) { 1 } else { 0 },
                    extra_harm: 0.0,
                    input_generic: input,
                });
            }
            sources.push(ManaSource {
                id,
                options: opts,
                base_harm: [1.0, 1.0, 3.0][rng.gen_range(0..3)],
                snow: false,
            });
        }
        (cost, pool, sources)
    }

    /// Solver must agree with brute force on feasibility and on the optimal harm value.
    #[test]
    fn matches_brute_force() {
        let mut rng = rand_chacha::ChaCha8Rng::seed_from_u64(7);
        let mut feasible_count = 0;
        for case in 0..3000 {
            let (cost, pool, sources) = random_instance(&mut rng);
            let r = req(&cost, &pool, &sources);
            let a = solve(&r).map(|p| p.harm);
            let b = brute_force_min_harm(&r);
            match (a, b) {
                (None, None) => {}
                (Some(x), Some(y)) => {
                    feasible_count += 1;
                    assert!((x - y).abs() < 1e-6, "case {case}: solver harm {x} vs brute {y}; cost {cost} pool {:?} sources {:?}", pool, sources)
                }
                _ => panic!("case {case}: feasibility mismatch solver={a:?} brute={b:?}; cost {cost} pool {:?} sources {:?}", pool, sources),
            }
        }
        assert!(
            feasible_count > 500,
            "test instances should often be feasible ({feasible_count})"
        );
    }

    /// A filter source ({1}, {T}: Add {U}{B}) needs other mana to activate.
    #[test]
    fn filter_source_needs_base_mana() {
        let pool = ManaPool::default();
        let signet = ManaSource {
            id: 1,
            options: vec![SourceOption {
                slots: vec![
                    OutputSlot {
                        choices: ManaTypeSet::of(&[U]),
                    },
                    OutputSlot {
                        choices: ManaTypeSet::of(&[B]),
                    },
                ],
                same_type: false,
                life_cost: 0,
                extra_harm: 0.0,
                input_generic: 1,
            }],
            base_harm: 1.2,
            snow: false,
        };
        let cost = ManaCost::parse("{U}").unwrap();
        assert!(
            solve(&req(&cost, &pool, std::slice::from_ref(&signet))).is_none(),
            "a signet alone cannot pay"
        );
        let island = src(2, vec![(vec![&[U]], false, 0)], 1.0);
        let cost2 = ManaCost::parse("{U}{B}").unwrap();
        let s = vec![signet.clone(), island];
        let p = solve(&req(&cost2, &pool, &s)).unwrap();
        assert_eq!(
            p.activations.len(),
            2,
            "island pays the signet, signet pays U and B"
        );
        assert_eq!(p.spent.len(), 3);
    }

    /// Many identical sources (an Urza board): solved exactly within budget.
    #[test]
    fn many_identical_sources() {
        let cost = ManaCost::parse("{7}{U}{U}").unwrap();
        let pool = ManaPool::default();
        let mut s: Vec<ManaSource> = (0..30)
            .map(|i| src(i, vec![(vec![&[C]], false, 0), (vec![&[U]], false, 0)], 1.2))
            .collect();
        s.extend((30..40).map(|i| src(i, vec![(vec![&[U]], false, 0)], 1.0)));
        let r = SolveRequest {
            cost: &cost,
            pool: &pool,
            sources: &s,
            life: 40,
            allow_phyrexian_life: true,
            node_budget: 200_000,
        };
        let p = solve(&r).unwrap();
        assert!(!p.budget_hit);
        assert_eq!(p.activations.len(), 9);
        assert!(
            p.activations.iter().filter(|a| a.source >= 30).count() == 9,
            "cheaper single-option lands used first"
        );
    }

    /// The payment returned must actually pay the cost.
    #[test]
    fn payments_are_valid() {
        let mut rng = rand_chacha::ChaCha8Rng::seed_from_u64(11);
        for _ in 0..2000 {
            let (cost, pool, sources) = random_instance(&mut rng);
            let r = req(&cost, &pool, &sources);
            if let Some(p) = solve(&r) {
                // spent units must satisfy at least one variant exactly
                let us: Vec<Unit> = p
                    .spent
                    .iter()
                    .map(|u| Unit {
                        choices: ManaTypeSet::of(&[u.ty]),
                        snow: u.snow,
                        group: u32::MAX,
                    })
                    .collect();
                let extra = input_generic_of(&r, &p);
                let ok = expand(&cost, 40, true).iter().any(|v| {
                    let v = with_extra(v, extra);
                    v.life == p.phyrexian_life
                        && v.reqs.len() + v.generic as usize == us.len()
                        && matching(&us, &v)
                });
                assert!(ok, "invalid payment {p:?} for {cost}");
                for a in &p.activations {
                    let s = sources.iter().find(|s| s.id == a.source).unwrap();
                    let o = &s.options[a.option];
                    assert_eq!(o.slots.len(), a.produced.len());
                    for (sl, t) in o.slots.iter().zip(&a.produced) {
                        assert!(sl.choices.contains(*t));
                    }
                    if o.same_type {
                        assert!(a.produced.windows(2).all(|w| w[0] == w[1]));
                    }
                }
            }
        }
    }
}
