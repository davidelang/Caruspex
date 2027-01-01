//! Separate calculated values for fuel used and distance driven below a tank's
//! empty reading, plus per-tank learned reserve and remaining reserve estimates
//! (issue #542).
//!
//! These values only read fuel levels and independent fuel/distance increments.
//! They never modify `[012F]`, `val{FuelRemaining}` or `val{DistanceToEmpty}`.

use std::collections::{BTreeMap, HashSet};

use crate::fuel_economy::FuelRateSource;

/// Default tank identifier for a single-tank car whose fuel level is `[012F]`.
pub const DEFAULT_TANK_ID: &str = "012F";

/// Engine speed threshold below which the engine is considered stopped, matching
/// `compute_fuel_rate` and `TripComputer::ENGINE_ON_RPM`.
pub const ENGINE_STOPPED_RPM: f64 = 300.0;

/// Three-state result of a below-empty calculation: a finite value, no data yet
/// (`-`), or an unavailable/invalid input (`#`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BelowEmptyValue {
    Value(f64),
    NoData,
    Invalid,
}

impl BelowEmptyValue {
    pub fn number(self) -> Option<f64> {
        match self {
            Self::Value(v) => Some(v),
            Self::NoData | Self::Invalid => None,
        }
    }

    pub fn is_invalid(self) -> bool {
        matches!(self, Self::Invalid)
    }

    pub fn is_no_data(self) -> bool {
        matches!(self, Self::NoData)
    }
}

/// Generic tank definition from a vehicle pack for multi-tank cars.
#[derive(Clone, Debug, PartialEq)]
pub struct TankDefinition {
    /// Stable identifier (ASCII letters, digits and `_`).
    pub id: String,
    /// Human-readable tank name.
    pub name: String,
    /// Capacity of this tank in litres.
    pub capacity_litres: f64,
}

/// Validates a tank identifier: non-empty ASCII letters, digits or `_`.
pub fn is_valid_tank_id(id: &str) -> bool {
    !id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// Validates a tank empty reading: finite and in `[0.0, 100.0)`.
pub fn is_valid_empty_reading(percent: f64) -> bool {
    percent.is_finite() && (0.0..100.0).contains(&percent)
}

/// Validates a learned reserve in litres: finite and `>= 0.0`.
pub fn is_valid_reserve_litres(litres: f64) -> bool {
    litres.is_finite() && litres >= 0.0
}

/// Per-tank Garage settings saved on `GarageCar`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TankBelowEmptySettings {
    /// Fuel-level reading (%) at which the sender reaches empty. Default 0 %.
    pub empty_reading_percent: f64,
    /// Learned reserve below empty in litres, or `None` while unknown.
    pub learned_reserve_litres: Option<f64>,
}

impl Default for TankBelowEmptySettings {
    fn default() -> Self {
        Self {
            empty_reading_percent: 0.0,
            learned_reserve_litres: None,
        }
    }
}

#[derive(Clone, Debug)]
struct Episode {
    started_at: f64,
    fuel_used_l: f64,
    distance_km: f64,
    /// Private running count of all measured fuel in this episode, kept even
    /// after a fuel gap as a lower bound for learning.
    private_learning_fuel_l: f64,
    fuel_gap: bool,
    distance_gap: bool,
    /// Set when the owner edits, resets, or restores this tank's reserve while
    /// this episode is in progress: this episode does not overwrite the manual
    /// correction when it ends.
    suppress_learning: bool,
}

#[derive(Clone, Debug, Default)]
struct TankState {
    settings: TankBelowEmptySettings,
    seen_above_empty: bool,
    /// True if the session's first valid reading of this tank was already at or
    /// below its empty reading (or settings changed while at/below empty).
    started_below_empty: bool,
    level_unavailable: bool,
    last_level: Option<(f64, f64)>,
    episode: Option<Episode>,
    /// Consecutive distinct readings above empty while engine is stopped.
    refuel_above_count: u8,
    last_refuel_time: Option<f64>,
    /// Notice for the Garage UI when empty reading / source changed mid-session
    /// and a saved reserve was kept.
    check_reserve_notice: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct IncrementKey {
    kind: u8, // 0 = fuel, 1 = distance
    prev_bits: u64,
    now_bits: u64,
}

/// Tracks below-empty fuel use, distance, and reserve learning for one car
/// during a single connection session.
#[derive(Clone, Debug)]
pub struct BelowEmptyTracker {
    /// Declared tanks in order. Empty means single-tank mode (`012F`).
    declared_tanks: Vec<TankDefinition>,
    /// True when the pack's tank definition had invalid or duplicate tank IDs.
    definition_invalid: bool,
    /// Currently feeding tank ID on a multi-tank car.
    feeding_tank: Option<String>,
    /// True when a multi-tank car reported an unknown or undeclared feeding tank.
    feeding_tank_invalid: bool,
    /// Per-tank runtime and settings state, keyed by tank ID.
    tanks: BTreeMap<String, TankState>,
    /// Last fuel-rate source seen; a change is a fuel gap for the feeding tank.
    last_fuel_source: Option<FuelRateSource>,
    /// True when the active fuel source is marked rough (`FuelRateReading.rough`).
    pub fuel_is_rough: bool,
    /// Deduplication set for increments identified by kind and sample timestamps.
    seen_increments: HashSet<IncrementKey>,
    /// On a car with several tanks, the one below-empty reading of the whole
    /// car. It starts only once every tank is at or below its empty reading.
    /// Once there is a way to tell which tank is being drawn from, this can
    /// change to per-tank readings.
    combined: CombinedState,
}

/// Session state of the single below-empty reading of a car with several tanks.
#[derive(Clone, Debug, Default)]
struct CombinedState {
    seen_above_empty: bool,
    started_below_empty: bool,
    level_unavailable: bool,
    episode: Option<Episode>,
    refuel_above_count: u8,
    last_refuel_time: Option<f64>,
}

impl Default for BelowEmptyTracker {
    fn default() -> Self {
        Self::new_single_tank()
    }
}

impl BelowEmptyTracker {
    /// Creates a tracker for a standard single-tank car (`012F`).
    pub fn new_single_tank() -> Self {
        let mut tanks = BTreeMap::new();
        tanks.insert(DEFAULT_TANK_ID.to_string(), TankState::default());
        Self {
            declared_tanks: Vec::new(),
            definition_invalid: false,
            feeding_tank: Some(DEFAULT_TANK_ID.to_string()),
            feeding_tank_invalid: false,
            tanks,
            last_fuel_source: None,
            fuel_is_rough: false,
            seen_increments: HashSet::new(),
            combined: CombinedState::default(),
        }
    }

    /// Creates a tracker from a vehicle pack's tank definitions.
    /// Rejects duplicate or invalid tank identifiers (marking `definition_invalid`).
    pub fn with_tanks(defs: Vec<TankDefinition>) -> Self {
        if defs.is_empty() {
            return Self::new_single_tank();
        }
        let mut seen = HashSet::new();
        let mut invalid = false;
        let mut tanks = BTreeMap::new();
        for def in &defs {
            if !is_valid_tank_id(&def.id) || !seen.insert(def.id.clone()) {
                invalid = true;
                break;
            }
            tanks.insert(def.id.clone(), TankState::default());
        }
        let feeding_tank = if defs.len() == 1 && !invalid {
            Some(defs[0].id.clone())
        } else {
            None
        };
        Self {
            declared_tanks: defs,
            definition_invalid: invalid,
            feeding_tank,
            feeding_tank_invalid: false,
            tanks,
            last_fuel_source: None,
            fuel_is_rough: false,
            seen_increments: HashSet::new(),
            combined: CombinedState::default(),
        }
    }

    /// True if the pack tank definition was rejected due to invalid/duplicate IDs.
    pub fn definition_invalid(&self) -> bool {
        self.definition_invalid
    }

    /// True when the car has more than one declared tank.
    pub fn is_multi_tank(&self) -> bool {
        self.declared_tanks.len() > 1
    }

    /// Tank IDs active on this car.
    pub fn tank_ids(&self) -> Vec<&str> {
        if self.declared_tanks.is_empty() {
            vec![DEFAULT_TANK_ID]
        } else {
            self.declared_tanks.iter().map(|d| d.id.as_str()).collect()
        }
    }

    /// Single tank ID when not multi-tank.
    fn single_tank_id(&self) -> &str {
        if self.declared_tanks.len() == 1 {
            &self.declared_tanks[0].id
        } else {
            DEFAULT_TANK_ID
        }
    }

    fn tank_capacity(&self, tank_id: &str, car_tank_litres: Option<f64>) -> Option<f64> {
        let cap = if self.declared_tanks.is_empty() {
            car_tank_litres
        } else {
            self.declared_tanks
                .iter()
                .find(|d| d.id == tank_id)
                .map(|d| d.capacity_litres)
        };
        cap.filter(|c| c.is_finite() && *c > 0.0)
    }

    /// Loads saved Garage settings for a tank before a session starts.
    pub fn load_tank_settings(&mut self, tank_id: &str, settings: TankBelowEmptySettings) {
        let entry = self.tanks.entry(tank_id.to_string()).or_default();
        entry.settings.empty_reading_percent =
            if is_valid_empty_reading(settings.empty_reading_percent) {
                settings.empty_reading_percent
            } else {
                0.0
            };
        entry.settings.learned_reserve_litres = settings
            .learned_reserve_litres
            .filter(|&v| is_valid_reserve_litres(v));
    }

    /// Returns the current saved settings of a tank.
    pub fn tank_settings(&self, tank_id: &str) -> TankBelowEmptySettings {
        self.tanks
            .get(tank_id)
            .map(|t| t.settings)
            .unwrap_or_default()
    }

    /// Whether the Garage should show a notice asking the owner to check the
    /// saved reserve for `tank_id`.
    pub fn check_reserve_notice(&self, tank_id: &str) -> bool {
        self.tanks
            .get(tank_id)
            .is_some_and(|t| t.check_reserve_notice)
    }

    /// Updates which tank is currently feeding the engine on a multi-tank car.
    /// If `tank_id` is `None` or not declared, attributes neither fuel nor
    /// distance to any tank and marks both a fuel and distance gap on every
    /// active episode.
    pub fn set_feeding_tank(&mut self, tank_id: Option<&str>) {
        if !self.is_multi_tank() {
            return;
        }
        match tank_id {
            Some(id) if self.tanks.contains_key(id) => {
                self.feeding_tank = Some(id.to_string());
                self.feeding_tank_invalid = false;
            }
            _ => {
                self.feeding_tank = None;
                self.feeding_tank_invalid = true;
                for tank in self.tanks.values_mut() {
                    if let Some(ep) = &mut tank.episode {
                        ep.fuel_gap = true;
                        ep.distance_gap = true;
                    }
                }
            }
        }
    }

    /// Feeds one fuel-level reading for `tank_id` (or `None` if unavailable /
    /// failed / stale). Returns `Some((tank_id, learned_reserve))` when a
    /// recognized refuel ends an episode and updates the learned reserve.
    pub fn on_fuel_level(
        &mut self,
        tank_id: &str,
        level_pct: Option<f64>,
        now_secs: f64,
        engine_rpm: Option<f64>,
    ) -> Option<(String, f64)> {
        if self.definition_invalid || !now_secs.is_finite() {
            return None;
        }
        let tank = self.tanks.get_mut(tank_id)?;
        let Some(level) = level_pct.filter(|v| v.is_finite()) else {
            tank.level_unavailable = true;
            tank.refuel_above_count = 0;
            if self.is_multi_tank() {
                self.combined.level_unavailable = true;
                self.combined.refuel_above_count = 0;
            }
            return None;
        };
        tank.level_unavailable = false;
        let empty = tank.settings.empty_reading_percent;
        let engine_stopped = engine_rpm
            .filter(|r| r.is_finite() && *r >= 0.0)
            .is_some_and(|r| r < ENGINE_STOPPED_RPM);

        let mut learned = None;

        if level > empty {
            if tank.episode.is_some() || tank.started_below_empty {
                // Only recognize refueling when engine is stopped and two
                // consecutive distinct readings are above empty.
                if engine_stopped {
                    let distinct = tank
                        .last_refuel_time
                        .is_none_or(|prev| (now_secs - prev).abs() > 1e-9);
                    if distinct {
                        tank.refuel_above_count = tank.refuel_above_count.saturating_add(1);
                        tank.last_refuel_time = Some(now_secs);
                    }
                    if tank.refuel_above_count >= 2 {
                        if let Some(ep) = tank.episode.take()
                            && let Some(res) = Self::learn_from_episode(&mut tank.settings, &ep)
                        {
                            learned = Some((tank_id.to_string(), res));
                        }
                        tank.started_below_empty = false;
                        tank.seen_above_empty = true;
                        tank.refuel_above_count = 0;
                        tank.last_refuel_time = None;
                    }
                } else {
                    // Running engine or unknown RPM: slosh / running refuel ignored.
                    tank.refuel_above_count = 0;
                    tank.last_refuel_time = None;
                }
            } else {
                tank.seen_above_empty = true;
                tank.refuel_above_count = 0;
                tank.last_refuel_time = None;
            }
        } else {
            // At or below empty reading.
            tank.refuel_above_count = 0;
            tank.last_refuel_time = None;
            if tank.episode.is_none() && !tank.started_below_empty {
                if tank.seen_above_empty {
                    tank.episode = Some(Episode {
                        started_at: now_secs,
                        fuel_used_l: 0.0,
                        distance_km: 0.0,
                        private_learning_fuel_l: 0.0,
                        fuel_gap: false,
                        distance_gap: false,
                        suppress_learning: false,
                    });
                } else {
                    // First valid reading of this session is already at or below empty.
                    tank.started_below_empty = true;
                }
            }
        }

        tank.last_level = Some((level, now_secs));
        self.update_combined(now_secs, engine_rpm);
        learned
    }

    /// Updates the single below-empty reading of a car with several tanks.
    /// It starts only once every declared tank is at or below its empty
    /// reading, and ends when an engine-stopped refuel is recognized, with the
    /// same rule as one tank. Once there is a way to tell which tank is being
    /// drawn from, this can change to per-tank readings.
    fn update_combined(&mut self, now_secs: f64, engine_rpm: Option<f64>) {
        if !self.is_multi_tank() {
            return;
        }
        let mut all_below = true;
        for def in &self.declared_tanks {
            let Some(tank) = self.tanks.get(&def.id) else {
                self.combined.level_unavailable = true;
                return;
            };
            let Some((level, _)) = tank.last_level else {
                self.combined.level_unavailable = true;
                return;
            };
            if tank.level_unavailable {
                self.combined.level_unavailable = true;
                self.combined.refuel_above_count = 0;
                return;
            }
            if level > tank.settings.empty_reading_percent {
                all_below = false;
            }
        }
        let c = &mut self.combined;
        c.level_unavailable = false;
        let engine_stopped = engine_rpm
            .filter(|r| r.is_finite() && *r >= 0.0)
            .is_some_and(|r| r < ENGINE_STOPPED_RPM);
        if !all_below {
            if c.episode.is_some() || c.started_below_empty {
                if engine_stopped {
                    let distinct = c
                        .last_refuel_time
                        .is_none_or(|prev| (now_secs - prev).abs() > 1e-9);
                    if distinct {
                        c.refuel_above_count = c.refuel_above_count.saturating_add(1);
                        c.last_refuel_time = Some(now_secs);
                    }
                    if c.refuel_above_count >= 2 {
                        c.episode = None;
                        c.started_below_empty = false;
                        c.seen_above_empty = true;
                        c.refuel_above_count = 0;
                        c.last_refuel_time = None;
                    }
                } else {
                    c.refuel_above_count = 0;
                    c.last_refuel_time = None;
                }
            } else {
                c.seen_above_empty = true;
                c.refuel_above_count = 0;
                c.last_refuel_time = None;
            }
        } else {
            c.refuel_above_count = 0;
            c.last_refuel_time = None;
            if c.episode.is_none() && !c.started_below_empty {
                if c.seen_above_empty {
                    c.episode = Some(Episode {
                        started_at: now_secs,
                        fuel_used_l: 0.0,
                        distance_km: 0.0,
                        private_learning_fuel_l: 0.0,
                        fuel_gap: false,
                        distance_gap: false,
                        suppress_learning: false,
                    });
                } else {
                    c.started_below_empty = true;
                }
            }
        }
    }

    /// Feeds one independent fuel increment (litres) over `[prev_secs, now_secs]`.
    pub fn on_fuel_increment(
        &mut self,
        prev_secs: f64,
        now_secs: f64,
        delta_l: f64,
        source: FuelRateSource,
        rough: bool,
    ) {
        if self.definition_invalid
            || !prev_secs.is_finite()
            || !now_secs.is_finite()
            || !delta_l.is_finite()
            || delta_l < 0.0
            || now_secs <= prev_secs
        {
            return;
        }
        self.fuel_is_rough = rough;
        // Changing the source of fuel consumption is a fuel gap for the feeding
        // tank's episode, or for every episode if the feeding tank is unknown.
        if let Some(prev_src) = self.last_fuel_source
            && prev_src != source
        {
            self.on_fuel_gap();
        }
        self.last_fuel_source = Some(source);

        let key = IncrementKey {
            kind: 0,
            prev_bits: prev_secs.to_bits(),
            now_bits: now_secs.to_bits(),
        };
        if !self.seen_increments.insert(key) {
            return;
        }
        if self.is_multi_tank()
            && let Some(ep) = &mut self.combined.episode
        {
            let part = Self::portion_after(prev_secs, now_secs, ep.started_at, delta_l);
            if part > 0.0 {
                ep.private_learning_fuel_l += part;
                if !ep.fuel_gap {
                    ep.fuel_used_l += part;
                }
            }
        }
        if self.feeding_tank_invalid {
            return;
        }
        let Some(feeding_id) = self.feeding_tank.clone() else {
            return;
        };
        let Some(tank) = self.tanks.get_mut(&feeding_id) else {
            return;
        };
        let Some(ep) = &mut tank.episode else {
            return;
        };
        let part = Self::portion_after(prev_secs, now_secs, ep.started_at, delta_l);
        if part > 0.0 {
            ep.private_learning_fuel_l += part;
            if !ep.fuel_gap {
                ep.fuel_used_l += part;
            }
        }
    }

    /// Feeds one independent distance increment (km) over `[prev_secs, now_secs]`.
    pub fn on_distance_increment(&mut self, prev_secs: f64, now_secs: f64, delta_km: f64) {
        if self.definition_invalid
            || !prev_secs.is_finite()
            || !now_secs.is_finite()
            || !delta_km.is_finite()
            || delta_km < 0.0
            || now_secs <= prev_secs
        {
            return;
        }
        let key = IncrementKey {
            kind: 1,
            prev_bits: prev_secs.to_bits(),
            now_bits: now_secs.to_bits(),
        };
        if !self.seen_increments.insert(key) {
            return;
        }
        if self.is_multi_tank()
            && let Some(ep) = &mut self.combined.episode
        {
            let part = Self::portion_after(prev_secs, now_secs, ep.started_at, delta_km);
            if part > 0.0 && !ep.distance_gap {
                ep.distance_km += part;
            }
        }
        if self.feeding_tank_invalid {
            return;
        }
        let Some(feeding_id) = self.feeding_tank.clone() else {
            return;
        };
        let Some(tank) = self.tanks.get_mut(&feeding_id) else {
            return;
        };
        let Some(ep) = &mut tank.episode else {
            return;
        };
        let part = Self::portion_after(prev_secs, now_secs, ep.started_at, delta_km);
        if part > 0.0 && !ep.distance_gap {
            ep.distance_km += part;
        }
    }

    /// Reports a fuel-consumption gap for the currently feeding tank (or every
    /// active episode if the feeding tank is unknown).
    pub fn on_fuel_gap(&mut self) {
        if let Some(ep) = &mut self.combined.episode {
            ep.fuel_gap = true;
        }
        if self.feeding_tank_invalid || self.feeding_tank.is_none() {
            for tank in self.tanks.values_mut() {
                if let Some(ep) = &mut tank.episode {
                    ep.fuel_gap = true;
                }
            }
            return;
        }
        if let Some(id) = &self.feeding_tank
            && let Some(tank) = self.tanks.get_mut(id)
            && let Some(ep) = &mut tank.episode
        {
            ep.fuel_gap = true;
        }
    }

    /// Reports a distance gap for the currently feeding tank (or every active
    /// episode if the feeding tank is unknown).
    pub fn on_distance_gap(&mut self) {
        if let Some(ep) = &mut self.combined.episode {
            ep.distance_gap = true;
        }
        if self.feeding_tank_invalid || self.feeding_tank.is_none() {
            for tank in self.tanks.values_mut() {
                if let Some(ep) = &mut tank.episode {
                    ep.distance_gap = true;
                }
            }
            return;
        }
        if let Some(id) = &self.feeding_tank
            && let Some(tank) = self.tanks.get_mut(id)
            && let Some(ep) = &mut tank.episode
        {
            ep.distance_gap = true;
        }
    }

    /// Called when a tank's empty reading, fuel-level source, or override chain
    /// changes during a session. Discards any active episode without learning,
    /// keeps the saved reserve, and sets `check_reserve_notice` if a reserve
    /// was saved.
    pub fn on_tank_config_changed(&mut self, tank_id: &str, new_empty_reading_percent: f64) {
        let Some(tank) = self.tanks.get_mut(tank_id) else {
            return;
        };
        if is_valid_empty_reading(new_empty_reading_percent) {
            tank.settings.empty_reading_percent = new_empty_reading_percent;
        }
        tank.episode = None;
        tank.refuel_above_count = 0;
        tank.last_refuel_time = None;
        if tank.settings.learned_reserve_litres.is_some() {
            tank.check_reserve_notice = true;
        }
        if let Some((level, _)) = tank.last_level {
            if level <= tank.settings.empty_reading_percent {
                tank.started_below_empty = true;
                tank.seen_above_empty = false;
            } else {
                tank.started_below_empty = false;
                tank.seen_above_empty = true;
            }
        } else {
            tank.started_below_empty = false;
            tank.seen_above_empty = false;
        }
    }

    /// Applies a manual edit, reset (`None`), or backup restore of one tank's
    /// learned reserve. Updates estimates immediately, leaves counts unchanged,
    /// and suppresses learning for any episode currently in progress on that
    /// tank.
    pub fn correct_reserve(&mut self, tank_id: &str, new_reserve: Option<f64>) {
        let entry = self.tanks.entry(tank_id.to_string()).or_default();
        entry.settings.learned_reserve_litres = new_reserve.filter(|&v| is_valid_reserve_litres(v));
        entry.check_reserve_notice = false;
        if let Some(ep) = &mut entry.episode {
            ep.suppress_learning = true;
        }
    }

    /// Ends the current session (disconnect, car switch, or normal close).
    /// Learns from every active episode when `persist_learning` is true (false
    /// during replay) and discards all session in-memory state.
    pub fn end_session(&mut self, persist_learning: bool) -> Vec<(String, f64)> {
        let mut learned = Vec::new();
        for (id, tank) in &mut self.tanks {
            if persist_learning
                && let Some(ep) = tank.episode.take()
                && let Some(res) = Self::learn_from_episode(&mut tank.settings, &ep)
            {
                learned.push((id.clone(), res));
            } else {
                tank.episode = None;
            }
            tank.seen_above_empty = false;
            tank.started_below_empty = false;
            tank.level_unavailable = false;
            tank.last_level = None;
            tank.refuel_above_count = 0;
            tank.last_refuel_time = None;
        }
        self.last_fuel_source = None;
        self.feeding_tank_invalid = false;
        self.seen_increments.clear();
        self.combined = CombinedState::default();
        if self.is_multi_tank() {
            self.feeding_tank = None;
        }
        learned
    }

    fn portion_after(prev: f64, now: f64, started_at: f64, delta: f64) -> f64 {
        if now <= started_at || delta <= 0.0 {
            return 0.0;
        }
        if prev >= started_at {
            return delta;
        }
        let span = now - prev;
        if span <= 0.0 {
            return 0.0;
        }
        delta * ((now - started_at) / span)
    }

    fn learn_from_episode(settings: &mut TankBelowEmptySettings, ep: &Episode) -> Option<f64> {
        if ep.suppress_learning || !ep.private_learning_fuel_l.is_finite() {
            return None;
        }
        let measured = ep.private_learning_fuel_l.max(0.0);
        match settings.learned_reserve_litres {
            Some(saved) => {
                if measured > saved {
                    settings.learned_reserve_litres = Some(measured);
                    Some(measured)
                } else {
                    None
                }
            }
            None => {
                if measured > 0.0 {
                    settings.learned_reserve_litres = Some(measured);
                    Some(measured)
                } else {
                    None
                }
            }
        }
    }

    // --- Single-tank evaluation helpers ---

    fn eval_tank_fuel_below_empty(&self, tank_id: &str) -> BelowEmptyValue {
        if self.definition_invalid || self.feeding_tank_invalid {
            return BelowEmptyValue::Invalid;
        }
        let Some(tank) = self.tanks.get(tank_id) else {
            return BelowEmptyValue::Invalid;
        };
        if tank.level_unavailable || tank.started_below_empty {
            return BelowEmptyValue::Invalid;
        }
        if let Some(ep) = &tank.episode {
            if ep.fuel_gap {
                return BelowEmptyValue::Invalid;
            }
            return BelowEmptyValue::Value(if ep.fuel_used_l == 0.0 {
                0.0
            } else {
                -ep.fuel_used_l
            });
        }
        if tank.seen_above_empty {
            BelowEmptyValue::Value(0.0)
        } else {
            BelowEmptyValue::NoData
        }
    }

    fn eval_tank_fuel_below_empty_percent(
        &self,
        tank_id: &str,
        car_tank_litres: Option<f64>,
    ) -> BelowEmptyValue {
        let Some(cap) = self.tank_capacity(tank_id, car_tank_litres) else {
            return BelowEmptyValue::Invalid;
        };
        match self.eval_tank_fuel_below_empty(tank_id) {
            BelowEmptyValue::Value(fuel) => BelowEmptyValue::Value(fuel * 100.0 / cap),
            other => other,
        }
    }

    fn eval_tank_distance_below_empty(&self, tank_id: &str) -> BelowEmptyValue {
        if self.definition_invalid || self.feeding_tank_invalid {
            return BelowEmptyValue::Invalid;
        }
        let Some(tank) = self.tanks.get(tank_id) else {
            return BelowEmptyValue::Invalid;
        };
        if tank.level_unavailable || tank.started_below_empty {
            return BelowEmptyValue::Invalid;
        }
        if let Some(ep) = &tank.episode {
            if ep.distance_gap {
                return BelowEmptyValue::Invalid;
            }
            return BelowEmptyValue::Value(ep.distance_km);
        }
        if tank.seen_above_empty {
            BelowEmptyValue::Value(0.0)
        } else {
            BelowEmptyValue::NoData
        }
    }

    fn eval_tank_reserve(&self, tank_id: &str) -> BelowEmptyValue {
        if self.definition_invalid {
            return BelowEmptyValue::Invalid;
        }
        let Some(tank) = self.tanks.get(tank_id) else {
            return BelowEmptyValue::Invalid;
        };
        match tank.settings.learned_reserve_litres {
            Some(r) if is_valid_reserve_litres(r) => BelowEmptyValue::Value(r),
            _ => BelowEmptyValue::Invalid,
        }
    }

    fn eval_tank_reserve_remaining(&self, tank_id: &str) -> BelowEmptyValue {
        if self.definition_invalid || self.feeding_tank_invalid {
            return BelowEmptyValue::Invalid;
        }
        let Some(tank) = self.tanks.get(tank_id) else {
            return BelowEmptyValue::Invalid;
        };
        if tank.level_unavailable || tank.started_below_empty {
            return BelowEmptyValue::Invalid;
        }
        let Some(ep) = &tank.episode else {
            // While above empty and no episode has started, remaining-reserve
            // estimates show no data (-) unless reserve is invalid/unknown?
            // Spec: "While the level is above the empty reading and no episode
            // has started, the three counts of that tank are 0, and its two
            // remaining-reserve estimates show no data (-) until the crossing."
            return BelowEmptyValue::NoData;
        };
        if ep.fuel_gap {
            return BelowEmptyValue::Invalid;
        }
        let Some(reserve) = tank.settings.learned_reserve_litres else {
            return BelowEmptyValue::Invalid;
        };
        let remaining = (reserve - ep.fuel_used_l).max(0.0);
        BelowEmptyValue::Value(remaining)
    }

    fn eval_distance_from_remaining(
        remaining: BelowEmptyValue,
        economy_km_per_l: Option<f64>,
    ) -> BelowEmptyValue {
        match remaining {
            BelowEmptyValue::Invalid => BelowEmptyValue::Invalid,
            BelowEmptyValue::NoData => {
                // If economy is explicitly negative (invalid), Invalid wins over NoData.
                if let Some(e) = economy_km_per_l
                    && (e.is_nan() || e < 0.0)
                {
                    return BelowEmptyValue::Invalid;
                }
                BelowEmptyValue::NoData
            }
            BelowEmptyValue::Value(rem) => {
                let Some(econ) = economy_km_per_l else {
                    return BelowEmptyValue::Invalid;
                };
                if econ.is_nan() || econ < 0.0 {
                    return BelowEmptyValue::Invalid;
                }
                if econ.is_infinite() {
                    // Positive infinite economy (fuel cut-off): 0 km when no
                    // reserve remains, otherwise invalid (#) because there is
                    // no finite distance.
                    if rem == 0.0 {
                        return BelowEmptyValue::Value(0.0);
                    }
                    return BelowEmptyValue::Invalid;
                }
                BelowEmptyValue::Value((rem * econ).max(0.0))
            }
        }
    }

    // --- Public evaluators (single tank, named tank, or unsuffixed total) ---

    /// Evaluates `val{FuelBelowEmpty}` (or `val{FuelBelowEmpty:<tank>}`).
    pub fn fuel_below_empty(&self, tank_id: Option<&str>) -> BelowEmptyValue {
        if let Some(id) = tank_id {
            return self.eval_tank_fuel_below_empty(id);
        }
        if !self.is_multi_tank() {
            return self.eval_tank_fuel_below_empty(self.single_tank_id());
        }
        self.eval_combined_fuel_below_empty()
    }

    /// The single below-empty fuel reading of a car with several tanks. It
    /// starts only once every tank is at or below its empty reading. Once
    /// there is a way to tell which tank is being drawn from, this can change.
    fn eval_combined_fuel_below_empty(&self) -> BelowEmptyValue {
        if self.definition_invalid {
            return BelowEmptyValue::Invalid;
        }
        let c = &self.combined;
        if c.level_unavailable || c.started_below_empty {
            return BelowEmptyValue::Invalid;
        }
        if let Some(ep) = &c.episode {
            if ep.fuel_gap {
                return BelowEmptyValue::Invalid;
            }
            return BelowEmptyValue::Value(if ep.fuel_used_l == 0.0 {
                0.0
            } else {
                -ep.fuel_used_l
            });
        }
        if c.seen_above_empty {
            BelowEmptyValue::Value(0.0)
        } else {
            BelowEmptyValue::NoData
        }
    }

    /// Evaluates `val{FuelBelowEmptyPercent}` (or `val{FuelBelowEmptyPercent:<tank>}`).
    pub fn fuel_below_empty_percent(
        &self,
        tank_id: Option<&str>,
        car_tank_litres: Option<f64>,
    ) -> BelowEmptyValue {
        if let Some(id) = tank_id {
            return self.eval_tank_fuel_below_empty_percent(id, car_tank_litres);
        }
        if !self.is_multi_tank() {
            return self.eval_tank_fuel_below_empty_percent(self.single_tank_id(), car_tank_litres);
        }
        if self.definition_invalid {
            return BelowEmptyValue::Invalid;
        }
        let mut total_cap = 0.0;
        for d in &self.declared_tanks {
            if !d.capacity_litres.is_finite() || d.capacity_litres <= 0.0 {
                return BelowEmptyValue::Invalid;
            }
            total_cap += d.capacity_litres;
        }
        if total_cap <= 0.0 {
            return BelowEmptyValue::Invalid;
        }
        match self.fuel_below_empty(None) {
            BelowEmptyValue::Value(total_fuel) => {
                BelowEmptyValue::Value(total_fuel * 100.0 / total_cap)
            }
            other => other,
        }
    }

    /// Evaluates `val{DistanceBelowEmpty}` (or `val{DistanceBelowEmpty:<tank>}`).
    pub fn distance_below_empty(&self, tank_id: Option<&str>) -> BelowEmptyValue {
        if let Some(id) = tank_id {
            return self.eval_tank_distance_below_empty(id);
        }
        if !self.is_multi_tank() {
            return self.eval_tank_distance_below_empty(self.single_tank_id());
        }
        if self.definition_invalid {
            return BelowEmptyValue::Invalid;
        }
        let c = &self.combined;
        if c.level_unavailable || c.started_below_empty {
            return BelowEmptyValue::Invalid;
        }
        if let Some(ep) = &c.episode {
            if ep.distance_gap {
                return BelowEmptyValue::Invalid;
            }
            return BelowEmptyValue::Value(ep.distance_km);
        }
        if c.seen_above_empty {
            BelowEmptyValue::Value(0.0)
        } else {
            BelowEmptyValue::NoData
        }
    }

    /// Evaluates `val{FuelReserveBelowEmpty}` (or `val{FuelReserveBelowEmpty:<tank>}`).
    pub fn fuel_reserve_below_empty(&self, tank_id: Option<&str>) -> BelowEmptyValue {
        if let Some(id) = tank_id {
            return self.eval_tank_reserve(id);
        }
        if !self.is_multi_tank() {
            return self.eval_tank_reserve(self.single_tank_id());
        }
        Self::sum_values(
            self.declared_tanks
                .iter()
                .map(|d| self.eval_tank_reserve(&d.id)),
        )
    }

    /// Evaluates `val{FuelReserveRemainingBelowEmpty}` (or with `:<tank>`).
    pub fn fuel_reserve_remaining_below_empty(&self, tank_id: Option<&str>) -> BelowEmptyValue {
        if let Some(id) = tank_id {
            return self.eval_tank_reserve_remaining(id);
        }
        if !self.is_multi_tank() {
            return self.eval_tank_reserve_remaining(self.single_tank_id());
        }
        // Several tanks: one reading, which starts only once every tank is at
        // or below its empty reading. The reserve is the sum of the learned
        // reserves of all tanks. Once there is a way to tell which tank is
        // being drawn from, this can change.
        if self.definition_invalid {
            return BelowEmptyValue::Invalid;
        }
        let c = &self.combined;
        if c.level_unavailable || c.started_below_empty {
            return BelowEmptyValue::Invalid;
        }
        let Some(ep) = &c.episode else {
            return BelowEmptyValue::NoData;
        };
        if ep.fuel_gap {
            return BelowEmptyValue::Invalid;
        }
        let mut reserve = 0.0;
        for d in &self.declared_tanks {
            match self
                .tanks
                .get(&d.id)
                .and_then(|t| t.settings.learned_reserve_litres)
            {
                Some(r) if is_valid_reserve_litres(r) => reserve += r,
                _ => return BelowEmptyValue::Invalid,
            }
        }
        BelowEmptyValue::Value((reserve - ep.fuel_used_l).max(0.0))
    }

    /// Evaluates `val{DistanceReserveRemainingBelowEmpty}` (or with `:<tank>`).
    pub fn distance_reserve_remaining_below_empty(
        &self,
        tank_id: Option<&str>,
        economy_km_per_l: Option<f64>,
    ) -> BelowEmptyValue {
        let remaining = self.fuel_reserve_remaining_below_empty(tank_id);
        Self::eval_distance_from_remaining(remaining, economy_km_per_l)
    }

    fn sum_values(iter: impl Iterator<Item = BelowEmptyValue>) -> BelowEmptyValue {
        let mut sum = 0.0;
        let mut any_no_data = false;
        for v in iter {
            match v {
                BelowEmptyValue::Invalid => return BelowEmptyValue::Invalid,
                BelowEmptyValue::NoData => any_no_data = true,
                BelowEmptyValue::Value(x) => sum += x,
            }
        }
        if any_no_data {
            BelowEmptyValue::NoData
        } else {
            BelowEmptyValue::Value(sum)
        }
    }
}
