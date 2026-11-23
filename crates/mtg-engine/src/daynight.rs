//! Day and night (rule 726) and the classic werewolf transform conditions.
use crate::state::*;

impl GameState {
    /// Turn bookkeeping before the per-turn counters reset: remember last turn's spells and
    /// apply the day/night change for the new turn (726.3a).
    pub(crate) fn dn_turn_start(&mut self, prev_active: PlayerId) {
        self.spells_last_turn_total = self.players.iter().map(|p| p.spells_cast_this_turn).sum();
        self.spells_last_turn_max = self
            .players
            .iter()
            .map(|p| p.spells_cast_this_turn)
            .max()
            .unwrap_or(0);
        if self.turn.number <= 1 {
            return;
        }
        let n = self.player(prev_active).spells_cast_this_turn;
        match self.day {
            Some(true) if n == 0 => self.dn_set(false),
            Some(false) if n >= 2 => self.dn_set(true),
            _ => {}
        }
    }

    /// It becomes day (`true`) or night: daybound permanents transform to their nightbound face
    /// at night and back during the day.
    pub(crate) fn dn_set(&mut self, day: bool) {
        self.day = Some(day);
        for id in self.zones.battlefield.clone() {
            let f = self.face_of(id);
            if (day && f.kx.nightbound) || (!day && f.kx.daybound) {
                self.kx_set_state(id, false);
            }
        }
    }

    /// A permanent entered: with a daybound permanent around and no day/night yet, it becomes
    /// day (726.2); a daybound permanent entering at night enters transformed.
    pub(crate) fn dn_enter(&mut self, id: ObjectId) {
        let f = self.face_of(id);
        if !f.kx.daybound {
            return;
        }
        match self.day {
            None => self.day = Some(true),
            Some(false) => self.kx_set_state(id, false),
            Some(true) => {}
        }
    }
}
