//! Commander goldfish games in the Ironsmith engine, for mtg-tester.
//!
//!   goldfish <deck.txt> <games> <seed> [opponents=3] [turn_limit=20]
//!
//! Deck file: "C 1 Name" lines for commanders, "N Name" lines for the rest.
//! The deck under test is player 0 and goes first. Opponents are passive: each has a library of
//! Wastes, never casts, attacks or blocks. A greedy pilot plays the deck: a land, then the most
//! expensive spell it can cast, repeated; activated abilities once each per turn; all creatures
//! attack the opponent with the lowest life. Free first mulligan (London rule after that).
//!
//! Output: one JSON object per game on stdout.
use ironsmith::cards::CardDefinition;
use ironsmith::decision::{DecisionMaker, LegalAction, SelectFirstDecisionMaker};
use ironsmith::decisions::context::{
    AttackersContext, BlockersContext, BooleanContext, PriorityContext, TargetsContext,
};
use ironsmith::decisions::spec::{AttackerDeclaration, BlockerDeclaration};
use ironsmith::engine::prelude::{GameState, PlayerId, TriggerQueue, Zone, execute_turn_with};
use ironsmith::game_state::Target;
use ironsmith::targeting::normalize_targets_for_requirements;
use ironsmith::{CombatState, GameLoopError};
use ironsmith_tools::{compile_definition_from_payload, default_cards_path, normalize_lookup_name};
use std::collections::{BTreeMap, BTreeSet};

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
    fn shuffle<T>(&mut self, v: &mut [T]) {
        for i in (1..v.len()).rev() {
            let j = self.below(i + 1);
            v.swap(i, j);
        }
    }
}

const ACTIONS_PER_TURN_CAP: u32 = 40;
const HARMFUL: [&str; 12] = [
    "destroy", "exile", "damage", "loses", "-1/-1", "counter target", "sacrifice", "tap target",
    "return target", "discard", "mill", "can't block",
];

#[derive(Default, serde::Serialize)]
struct GameOut {
    index: usize,
    seed: u64,
    outcome: String,
    kill_turn: Option<u32>,
    first_kill_turn: Option<u32>,
    turns: u32,
    mulligans: u32,
    opening_lands: u32,
    commander_cast_turn: Option<u32>,
    land_drops: Vec<bool>,
    mana_spent: Vec<u32>,
    damage: Vec<i32>,
    casts: BTreeMap<String, u32>,
    plays_by_card: BTreeMap<String, u32>,
    first_cast: BTreeMap<String, u32>,
    lands_by_turn: Vec<u32>,
    failure: Option<String>,
}

struct Pilot {
    me: PlayerId,
    fallback: SelectFirstDecisionMaker,
    my_turn: u32,
    turn_seen: u32,
    actions_this_turn: u32,
    activated_this_turn: BTreeSet<(u64, usize)>,
    /// Spells whose cast was cancelled this turn (could not be paid): not retried.
    failed_this_turn: BTreeSet<u64>,
    /// The play chosen last, recorded once the engine did not cancel it.
    pending: Option<Pending>,
    decisions: u32,
    started: std::time::Instant,
    out: GameOut,
}

struct Pending {
    obj: u64,
    name: String,
    mv: u32,
    land: bool,
    commander: bool,
    turn: u32,
}

impl Pilot {
    /// Record the last chosen play if it happened (the card left the hand or command zone).
    fn commit(&mut self, game: &GameState) {
        let Some(p) = self.pending.take() else {
            return;
        };
        let still_there = game
            .object(ironsmith::ids::ObjectId(p.obj))
            .map(|o| matches!(o.zone, Zone::Hand | Zone::Command))
            .unwrap_or(false);
        if still_there {
            self.failed_this_turn.insert(p.obj);
            return;
        }
        *self.out.plays_by_card.entry(p.name.clone()).or_default() += 1;
        self.out.first_cast.entry(p.name.clone()).or_insert(p.turn);
        if p.land {
            if let Some(d) = self.out.land_drops.last_mut() {
                *d = true;
            }
        } else {
            *self.out.casts.entry(p.name).or_default() += 1;
            if let Some(m) = self.out.mana_spent.last_mut() {
                *m += p.mv;
            }
            if p.commander && self.out.commander_cast_turn.is_none() {
                self.out.commander_cast_turn = Some(p.turn);
            }
        }
    }
}

impl Pilot {
    fn name(game: &GameState, id: ironsmith::ids::ObjectId) -> String {
        game.object(id).map(|o| o.name.to_string()).unwrap_or_default()
    }
    fn mv(game: &GameState, id: ironsmith::ids::ObjectId) -> u32 {
        game.object(id)
            .and_then(|o| o.mana_cost.as_ref().map(|c| c.mana_value()))
            .unwrap_or(0)
    }
    fn harmful(game: &GameState, source: ironsmith::ids::ObjectId) -> bool {
        let text = game
            .object(source)
            .map(|o| o.compiled_card_text.to_lowercase())
            .unwrap_or_default();
        HARMFUL.iter().any(|w| text.contains(w))
    }
    fn mine(&self, game: &GameState, t: &Target) -> bool {
        match t {
            Target::Player(p) => *p == self.me,
            Target::Object(o) => game.object(*o).map(|x| x.owner == self.me).unwrap_or(false),
        }
    }
}

impl DecisionMaker for Pilot {
    fn on_action_cancelled(&mut self, _game: &GameState, _reason: &str) {
        if let Some(p) = self.pending.take() {
            self.failed_this_turn.insert(p.obj);
        }
    }

    fn decide_priority(&mut self, game: &GameState, ctx: &PriorityContext) -> LegalAction {
        self.commit(game);
        self.decisions += 1;
        // Runaway guard: after 4000 decisions or a minute, only pass (the game is flagged).
        if self.decisions > 4000 || self.started.elapsed().as_secs() > 60 {
            if self.out.failure.is_none() {
                self.out.failure = Some("runaway game: pilot stopped acting".into());
            }
            return pass_or_first(ctx);
        }
        if ctx.player != self.me || game.turn.active_player != self.me {
            return pass_or_first(ctx);
        }
        if game.turn.turn_number != self.turn_seen {
            self.turn_seen = game.turn.turn_number;
            self.actions_this_turn = 0;
            self.activated_this_turn.clear();
            self.failed_this_turn.clear();
        }
        use ironsmith::game_state::Phase;
        let main = matches!(game.turn.phase, Phase::FirstMain | Phase::NextMain);
        if !main || !game.stack_is_empty() || self.actions_this_turn >= ACTIONS_PER_TURN_CAP {
            return pass_or_first(ctx);
        }
        let t = self.my_turn;
        let proven: Vec<LegalAction> = match &ctx.payment_proven_actions {
            Some(v) => v.clone(),
            None => ctx.actions.iter().cloned().collect(),
        };
        // A land first.
        let ok = |id: &ironsmith::ids::ObjectId| !self.failed_this_turn.contains(&(id.0 as u64));
        if let Some(a) = proven
            .iter()
            .find(|a| matches!(a, LegalAction::PlayLand { land_id } if ok(land_id)))
        {
            if let LegalAction::PlayLand { land_id } = a {
                self.pending = Some(Pending {
                    obj: land_id.0 as u64,
                    name: Self::name(game, *land_id),
                    mv: 0,
                    land: true,
                    commander: false,
                    turn: t,
                });
            }
            self.actions_this_turn += 1;
            return a.clone();
        }
        // The most expensive castable spell.
        let best = proven
            .iter()
            .filter_map(|a| match a {
                LegalAction::CastSpell { spell_id, .. } if ok(spell_id) => {
                    Some((Self::mv(game, *spell_id), a))
                }
                _ => None,
            })
            .max_by_key(|x| x.0);
        if let Some((mv, a)) = best {
            if let LegalAction::CastSpell { spell_id, from_zone, .. } = a {
                self.pending = Some(Pending {
                    obj: spell_id.0 as u64,
                    name: Self::name(game, *spell_id),
                    mv,
                    land: false,
                    commander: *from_zone == Zone::Command,
                    turn: t,
                });
            }
            self.actions_this_turn += 1;
            return a.clone();
        }
        // Each non-mana activated ability once per turn.
        for a in &proven {
            if let LegalAction::ActivateAbility { source, ability_index } = a {
                let key = (source.0 as u64, *ability_index);
                if self.activated_this_turn.insert(key) {
                    self.actions_this_turn += 1;
                    return a.clone();
                }
            }
        }
        pass_or_first(ctx)
    }

    fn decide_attackers(&mut self, game: &GameState, ctx: &AttackersContext) -> Vec<AttackerDeclaration> {
        if game.turn.active_player != self.me {
            return vec![];
        }
        // All in on the opponent with the lowest life still in the game.
        let mut out = vec![];
        for o in &ctx.attacker_options {
            let target = o
                .valid_targets
                .iter()
                .filter(|t| matches!(t, ironsmith::combat_state::AttackTarget::Player(_)))
                .min_by_key(|t| match t {
                    ironsmith::combat_state::AttackTarget::Player(p) => {
                        game.player(*p).map(|pl| pl.life).unwrap_or(i32::MAX)
                    }
                    _ => i32::MAX,
                })
                .or_else(|| o.valid_targets.first());
            if let Some(target) = target {
                out.push(AttackerDeclaration { creature: o.creature, target: target.clone() });
            }
        }
        out
    }

    fn decide_blockers(&mut self, _game: &GameState, _ctx: &BlockersContext) -> Vec<BlockerDeclaration> {
        vec![]
    }

    fn decide_targets(&mut self, game: &GameState, ctx: &TargetsContext) -> Vec<Target> {
        let harmful = Self::harmful(game, ctx.source);
        let mut proposed = vec![];
        for r in &ctx.requirements {
            let want_mine = !harmful
                || r.description.contains("you control")
                || r.description.contains("you own");
            let mut pool = r.legal_targets.clone();
            pool.sort_by_key(|t| if self.mine(game, t) == want_mine { 0 } else { 1 });
            let n = r.max_targets.unwrap_or(1).max(r.min_targets).min(pool.len());
            proposed.extend(pool.into_iter().take(n));
        }
        normalize_targets_for_requirements(&ctx.requirements, proposed)
            .unwrap_or_else(|| self.fallback.decide_targets(game, ctx))
    }

    fn decide_boolean(&mut self, _game: &GameState, ctx: &BooleanContext) -> bool {
        ctx.can_accept
    }

    fn decide_number(&mut self, _game: &GameState, ctx: &ironsmith::decisions::context::NumberContext) -> u32 {
        // X: as large as is plausible (the engine bounds it by what can be paid).
        ctx.max.min(ctx.min.max(20))
    }

    fn decide_objects(&mut self, game: &GameState, ctx: &ironsmith::decisions::context::SelectObjectsContext) -> Vec<ironsmith::ids::ObjectId> {
        self.fallback.decide_objects(game, ctx)
    }
    fn decide_options(&mut self, game: &GameState, ctx: &ironsmith::decisions::context::SelectOptionsContext) -> Vec<usize> {
        self.fallback.decide_options(game, ctx)
    }
    fn decide_order(&mut self, game: &GameState, ctx: &ironsmith::decisions::context::OrderContext) -> Vec<ironsmith::ids::ObjectId> {
        self.fallback.decide_order(game, ctx)
    }
    fn decide_distribute(&mut self, game: &GameState, ctx: &ironsmith::decisions::context::DistributeContext) -> Vec<(Target, u32)> {
        self.fallback.decide_distribute(game, ctx)
    }
    fn decide_colors(&mut self, game: &GameState, ctx: &ironsmith::decisions::context::ColorsContext) -> Vec<ironsmith::color::Color> {
        self.fallback.decide_colors(game, ctx)
    }
    fn decide_counters(&mut self, game: &GameState, ctx: &ironsmith::decisions::context::CountersContext) -> Vec<(ironsmith::object::CounterType, u32)> {
        self.fallback.decide_counters(game, ctx)
    }
    fn decide_partition(&mut self, game: &GameState, ctx: &ironsmith::decisions::context::PartitionContext) -> Vec<ironsmith::ids::ObjectId> {
        self.fallback.decide_partition(game, ctx)
    }
    fn decide_proliferate(&mut self, game: &GameState, ctx: &ironsmith::decisions::context::ProliferateContext) -> ironsmith::decisions::specs::ProliferateResponse {
        self.fallback.decide_proliferate(game, ctx)
    }
}

fn pass_or_first(ctx: &PriorityContext) -> LegalAction {
    if ctx.actions.iter().any(|a| matches!(a, LegalAction::PassPriority)) {
        LegalAction::PassPriority
    } else {
        ctx.actions.first().cloned().unwrap_or(LegalAction::PassPriority)
    }
}

/// Opening hand: free first mulligan, then London (put the most expensive nonlands on the
/// bottom). Works on the library order before the game starts.
fn opening(order: &mut Vec<usize>, lib: &[CardDefinition], rng: &mut Rng) -> (u32, u32) {
    let good = |o: &[usize]| {
        let lands = o.iter().take(7).filter(|&&i| lib[i].card.is_land()).count();
        (2..=5).contains(&lands)
    };
    let mut mulls = 0u32;
    while !good(order) && mulls < 3 {
        mulls += 1;
        rng.shuffle(order);
    }
    // London: after the free one, bottom (mulls - 1) cards from the seven.
    let bottom = mulls.saturating_sub(1) as usize;
    if bottom > 0 {
        let mut hand: Vec<usize> = order[..7].to_vec();
        hand.sort_by_key(|&i| {
            let c = &lib[i].card;
            (!c.is_land(), c.mana_value())
        });
        let keep: Vec<usize> = hand[..7 - bottom].to_vec();
        let put: Vec<usize> = hand[7 - bottom..].to_vec();
        let rest: Vec<usize> = order[7..].to_vec();
        *order = keep.into_iter().chain(rest).chain(put).collect();
    }
    let lands = order
        .iter()
        .take(7usize.saturating_sub(bottom))
        .filter(|&&i| lib[i].card.is_land())
        .count() as u32;
    (mulls, lands)
}

fn play_game(
    index: usize,
    seed: u64,
    commanders: &[CardDefinition],
    library: &[CardDefinition],
    wastes: &CardDefinition,
    opponents: usize,
    turn_limit: u32,
) -> GameOut {
    let mut rng = Rng(seed);
    let names: Vec<String> = (0..=opponents)
        .map(|i| if i == 0 { "You".into() } else { format!("Opponent {i}") })
        .collect();
    let mut game = GameState::new(names, 40);
    let me = PlayerId::from_index(0);
    let mut order: Vec<usize> = (0..library.len()).collect();
    rng.shuffle(&mut order);
    let (mulligans, opening_lands) = opening(&mut order, library, &mut rng);
    let bottom = mulligans.saturating_sub(1);
    // Libraries are created bottom-first? Create in order and draw from the top as the engine
    // defines it: the bench creates in shuffled order and draws 7, so we do the same.
    for &i in &order {
        game.create_object_from_definition(&library[i], me, Zone::Library);
    }
    for c in commanders {
        let id = game.create_object_from_definition(c, me, Zone::Command);
        game.set_as_commander(id, me);
    }
    for p in 1..=opponents {
        for _ in 0..80 {
            game.create_object_from_definition(wastes, PlayerId::from_index(p as u8), Zone::Library);
        }
    }
    game.draw_cards(me, 7 - bottom as usize);
    for p in 1..=opponents {
        game.draw_cards(PlayerId::from_index(p as u8), 7);
    }
    let mut pilot = Pilot {
        me,
        fallback: SelectFirstDecisionMaker,
        my_turn: 0,
        turn_seen: u32::MAX,
        actions_this_turn: 0,
        activated_this_turn: BTreeSet::new(),
        failed_this_turn: BTreeSet::new(),
        pending: None,
        decisions: 0,
        started: std::time::Instant::now(),
        out: GameOut {
            index,
            seed,
            mulligans,
            opening_lands,
            ..Default::default()
        },
    };
    let mut combat = CombatState::default();
    let mut queue = TriggerQueue::new();
    let mut first_kill: Option<u32> = None;
    let mut outcome = "turn_limit";
    loop {
        let alive = |g: &GameState| (1..=opponents).filter(|&p| g.player(PlayerId::from_index(p as u8)).map(|x| x.is_in_game()).unwrap_or(false)).count();
        if alive(&game) == 0 {
            outcome = "kill";
            pilot.out.kill_turn = Some(pilot.my_turn);
            break;
        }
        if game.player(me).map(|p| !p.is_in_game()).unwrap_or(true) {
            outcome = "loss";
            break;
        }
        let my = game.turn.active_player == me;
        if my {
            if pilot.my_turn >= turn_limit {
                break;
            }
            pilot.my_turn += 1;
            pilot.out.land_drops.push(false);
            pilot.out.mana_spent.push(0);
            pilot.out.damage.push(0);
        }
        let opp_life: i32 = (1..=opponents)
            .filter_map(|p| game.player(PlayerId::from_index(p as u8)))
            .filter(|p| p.is_in_game())
            .map(|p| p.life.max(0))
            .sum();
        let before = alive(&game);
        let res = execute_turn_with(&mut game, &mut combat, &mut queue, &mut pilot);
        let after_life: i32 = (1..=opponents)
            .filter_map(|p| game.player(PlayerId::from_index(p as u8)))
            .filter(|p| p.is_in_game())
            .map(|p| p.life.max(0))
            .sum();
        if my {
            if let Some(d) = pilot.out.damage.last_mut() {
                *d += (opp_life - after_life).max(0);
            }
            let lands = game
                .battlefield
                .iter()
                .filter(|&&id| game.object(id).map(|o| o.owner == me && o.card_types.contains(&ironsmith::types::CardType::Land)).unwrap_or(false))
                .count() as u32;
            pilot.out.lands_by_turn.push(lands);
        }
        if alive(&game) < before && first_kill.is_none() {
            first_kill = Some(pilot.my_turn);
        }
        match res {
            Ok(()) => {}
            Err(GameLoopError::GameOver) => continue,
            Err(e) => {
                pilot.out.failure = Some(e.to_string());
                outcome = "cap";
                break;
            }
        }
        let next = PlayerId::from_index(((game.turn.active_player.index() + 1) % game.players.len()) as u8);
        game.turn.active_player = next;
        game.turn.priority_player = Some(next);
        game.turn.turn_number += 1;
        if let Some(player) = game.player_mut(next) {
            player.begin_turn();
        }
    }
    pilot.commit(&game);
    pilot.out.outcome = outcome.into();
    pilot.out.first_kill_turn = first_kill;
    pilot.out.turns = pilot.my_turn;
    pilot.out
}

fn main() {
    std::thread::Builder::new()
        .stack_size(256 * 1024 * 1024)
        .spawn(run)
        .unwrap()
        .join()
        .unwrap();
}

fn run() {
    let a: Vec<String> = std::env::args().collect();
    let deck = std::fs::read_to_string(&a[1]).expect("deck file");
    let games: usize = a.get(2).and_then(|s| s.parse().ok()).unwrap_or(10);
    let seed: u64 = a.get(3).and_then(|s| s.parse().ok()).unwrap_or(1);
    let opponents: usize = a.get(4).and_then(|s| s.parse().ok()).unwrap_or(3);
    let turn_limit: u32 = a.get(5).and_then(|s| s.parse().ok()).unwrap_or(20);
    ironsmith::game_loop::set_priority_analysis_bounded(true);
    let (mut cmd_names, mut lib_names) = (vec![], vec![]);
    for line in deck.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if let Some(rest) = line.strip_prefix("C ") {
            let (_, n) = rest.split_once(' ').unwrap();
            cmd_names.push(n.to_string());
        } else if let Some(rest) = line.strip_prefix("N ") {
            let (k, n) = rest.split_once(' ').unwrap();
            for _ in 0..k.parse::<usize>().unwrap() {
                lib_names.push(n.to_string());
            }
        }
    }
    let mut names: BTreeSet<String> = cmd_names.iter().chain(&lib_names).cloned().collect();
    names.insert("Wastes".into());
    let names: Vec<String> = names.into_iter().collect();
    let payloads = ironsmith_tools::load_card_payloads_by_names(default_cards_path().to_str().unwrap(), &names)
        .expect("load card payloads");
    let mut defs: BTreeMap<String, CardDefinition> = BTreeMap::new();
    let mut failed = vec![];
    for n in &names {
        let key = normalize_lookup_name(n.split(" // ").next().unwrap_or(n));
        match payloads
            .get(&normalize_lookup_name(n))
            .or_else(|| payloads.get(&key))
            .and_then(|p| p.first())
            .ok_or_else(|| "no payload".to_string())
            .and_then(compile_definition_from_payload)
        {
            Ok(d) => {
                defs.insert(n.clone(), d);
            }
            Err(e) => failed.push(format!("{n}: {e}")),
        }
    }
    if !failed.is_empty() {
        eprintln!("uncompiled: {}", failed.join("; "));
        println!("{}", serde_json::json!({"error": "uncompiled cards", "cards": failed}));
        std::process::exit(2);
    }
    let commanders: Vec<CardDefinition> = cmd_names.iter().map(|n| defs[n].clone()).collect();
    let library: Vec<CardDefinition> = lib_names.iter().map(|n| defs[n].clone()).collect();
    let wastes = defs["Wastes"].clone();
    let mut seeder = Rng(seed);
    for i in 0..games {
        let s = seeder.next();
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            play_game(i, s, &commanders, &library, &wastes, opponents, turn_limit)
        }));
        let out = r.unwrap_or_else(|_| GameOut {
            index: i,
            seed: s,
            outcome: "cap".into(),
            failure: Some("engine panic".into()),
            ..Default::default()
        });
        println!("{}", serde_json::to_string(&out).unwrap());
    }
}
