//! The runtime of a vehicle pack: requests, signals and events.

use std::collections::BTreeMap;
use std::sync::Arc;

use super::model::*;
use super::random::{derive, unit_at};
use super::signal::{SignalCtx, encode_value, eval_named};
use crate::codec::{put_dtc, support_mask};

#[derive(Clone, Debug)]
pub enum Source {
    Can11(u16),
    Can29(u32),
    Legacy([u8; 3]),
}

#[derive(Clone, Debug)]
pub struct BusReply {
    pub source: Source,
    pub payload: Vec<u8>,
    pub delay_ms: f64,
    pub collision: Option<Collision>,
    pub raw_lines: Option<Vec<String>>,
}

#[derive(Clone, Debug)]
struct UnitState {
    stored: Vec<String>,
    pending: Vec<String>,
    permanent: Vec<String>,
    silent_until: f64,
    delay_ms: f64,
    /// Mode 04 was received: a fixed PID 01 value then shows MIL off and
    /// no stored codes, as the fault memory is empty.
    cleared: bool,
}

#[derive(Clone, Debug)]
struct EventState {
    fired: u32,
    last_fire: f64,
    done: bool,
    draws: u64,
    seed: u64,
}

#[derive(Clone, Debug)]
pub struct PackRuntime {
    pub pack: Arc<VehiclePack>,
    pub seed: u64,
    pub request_count: u64,
    units: Vec<UnitState>,
    events: Vec<EventState>,
    overrides: BTreeMap<String, f64>,
    sequences: BTreeMap<String, usize>,
    processed_second: i64,
    pub disconnected_until: f64,
    pub cable_off: bool,
    pub pending_raw: Vec<String>,
    pub opened_protocol: Option<Protocol>,
    pub bus_init_sent: bool,
    engine_start: f64,
}

impl PackRuntime {
    pub fn new(pack: Arc<VehiclePack>, seed: u64, engine_start: f64) -> Self {
        let units = pack
            .units
            .iter()
            .map(|u| UnitState {
                stored: u.dtcs.stored.clone(),
                pending: u.dtcs.pending.clone(),
                permanent: u.dtcs.permanent.clone(),
                silent_until: f64::NEG_INFINITY,
                delay_ms: 0.0,
                cleared: false,
            })
            .collect();
        let events = pack
            .events
            .iter()
            .enumerate()
            .map(|(i, _)| EventState {
                fired: 0,
                last_fire: f64::NEG_INFINITY,
                done: false,
                draws: 0,
                seed: derive(seed, "event", &pack.id, i),
            })
            .collect();
        PackRuntime {
            pack,
            seed,
            request_count: 0,
            units,
            events,
            overrides: BTreeMap::new(),
            sequences: BTreeMap::new(),
            processed_second: 0,
            disconnected_until: f64::NEG_INFINITY,
            cable_off: false,
            pending_raw: Vec::new(),
            opened_protocol: None,
            bus_init_sent: false,
            engine_start,
        }
    }

    pub fn lost(&mut self, t: f64) -> bool {
        self.advance_time(t);
        self.cable_off || t < self.disconnected_until
    }

    fn ctx(&self, t: f64) -> SignalCtx<'_> {
        SignalCtx {
            t,
            request_count: self.request_count,
            seed: self.seed,
            engine_start: self.engine_start,
            overrides: &self.overrides,
            signals: &self.pack.signals,
        }
    }

    pub fn signal(&self, name: &str, t: f64) -> f64 {
        eval_named(name, &self.ctx(t), 0)
    }

    fn unit_index(&self, name: &str) -> Option<usize> {
        self.pack.units.iter().position(|u| u.name == name)
    }

    fn apply(&mut self, index: usize, t: f64) {
        let action = self.pack.events[index].action.clone();
        match action {
            Action::Disconnect { seconds } => {
                self.disconnected_until = t + seconds;
            }
            Action::CableOff => self.cable_off = true,
            Action::Dtc {
                unit,
                add_stored,
                add_pending,
                remove,
            } => {
                if let Some(i) = self.unit_index(&unit) {
                    let state = &mut self.units[i];
                    if let Some(code) = add_stored
                        && !state.stored.contains(&code)
                    {
                        state.stored.push(code);
                    }
                    if let Some(code) = add_pending
                        && !state.pending.contains(&code)
                    {
                        state.pending.push(code);
                    }
                    if let Some(code) = remove {
                        state.stored.retain(|c| c != &code);
                        state.pending.retain(|c| c != &code);
                    }
                }
            }
            Action::Silence { unit, seconds } => {
                if let Some(i) = self.unit_index(&unit) {
                    self.units[i].silent_until = t + seconds;
                }
            }
            Action::Delay { unit, ms } => {
                if let Some(i) = self.unit_index(&unit) {
                    self.units[i].delay_ms = ms;
                }
            }
            Action::SetSignal { signal, value } => {
                self.overrides.insert(signal, value);
            }
            Action::RawLine(line) => self.pending_raw.push(line),
        }
        let state = &mut self.events[index];
        state.fired += 1;
        state.last_fire = t;
        if let Some(max) = self.pack.events[index].max_times
            && state.fired >= max
        {
            state.done = true;
        }
    }

    fn eligible(&self, index: usize, t: f64) -> bool {
        let event = &self.pack.events[index];
        let state = &self.events[index];
        if state.done {
            return false;
        }
        if t < event.after_s || t >= event.before_s {
            return false;
        }
        if state.fired > 0 && t < state.last_fire + event.cooldown_s {
            return false;
        }
        true
    }

    fn draw(&mut self, index: usize) -> f64 {
        let state = &mut self.events[index];
        let value = unit_at(state.seed, state.draws);
        state.draws += 1;
        value
    }

    /// Process one-second ticks up to time `t`.
    pub fn advance_time(&mut self, t: f64) {
        let target = t.floor() as i64;
        while self.processed_second < target {
            self.processed_second += 1;
            let tick_t = self.processed_second as f64;
            self.fire_deterministic_time(tick_t);
            for i in 0..self.pack.events.len() {
                if let Trigger::RatePerMinute(rate) = self.pack.events[i].trigger {
                    let p = 1.0 - (-rate / 60.0).exp();
                    let roll = self.draw(i);
                    if roll < p && self.eligible(i, tick_t) {
                        self.apply(i, tick_t);
                    }
                }
            }
        }
        self.fire_deterministic_time(t);
    }

    fn fire_deterministic_time(&mut self, t: f64) {
        for i in 0..self.pack.events.len() {
            if let Trigger::AtS(at) = self.pack.events[i].trigger
                && !self.events[i].done
                && t >= at
            {
                self.apply(i, t);
                self.events[i].done = true;
            }
        }
    }

    fn on_request(&mut self, t: f64) {
        self.advance_time(t);
        self.request_count += 1;
        let count = self.request_count;
        for i in 0..self.pack.events.len() {
            if let Trigger::AtRequest(at) = self.pack.events[i].trigger
                && !self.events[i].done
                && count >= at
            {
                self.apply(i, t);
                self.events[i].done = true;
            }
        }
        for i in 0..self.pack.events.len() {
            if let Trigger::ChancePerRequest(p) = self.pack.events[i].trigger {
                let roll = self.draw(i);
                if roll < p && self.eligible(i, t) {
                    self.apply(i, t);
                }
            }
        }
    }

    fn next_sequence(&mut self, key: &str, len: usize, repeat: bool) -> Option<usize> {
        if len == 0 {
            return None;
        }
        let slot = self.sequences.entry(key.to_string()).or_insert(0);
        let index = *slot;
        if index >= len {
            if repeat {
                *slot = 1;
                return Some(0);
            }
            return Some(len - 1);
        }
        *slot = index + 1;
        Some(index)
    }

    fn render_reply(&mut self, reply: &Reply, key: &str, t: f64) -> Option<Vec<u8>> {
        match reply {
            Reply::Bytes(b) | Reply::Negative(b) => Some(b.clone()),
            Reply::NoData | Reply::None => None,
            Reply::Lines(_) => Some(Vec::new()),
            Reply::Signal {
                prefix,
                signal,
                encode,
            } => {
                let value = self.signal(signal, t);
                let mut out = prefix.clone();
                out.extend(encode_value(value, *encode));
                Some(out)
            }
            Reply::Sequence { replies, repeat } => {
                let index = self.next_sequence(key, replies.len(), *repeat)?;
                let chosen = replies[index].clone();
                self.render_reply(&chosen, &format!("{key}/{index}"), t)
            }
        }
    }

    fn source_of(&self, protocol: Protocol, unit: &Unit) -> Source {
        if protocol.is_legacy() {
            let mut h = [0u8; 3];
            for (i, b) in unit.response_header.iter().take(3).enumerate() {
                h[i] = *b;
            }
            Source::Legacy(h)
        } else if protocol.is_can29() {
            let mut id = 0u32;
            for b in &unit.response_header {
                id = (id << 8) | *b as u32;
            }
            Source::Can29(id)
        } else {
            let mut id = 0u16;
            for b in &unit.response_header {
                id = (id << 8) | *b as u16;
            }
            Source::Can11(id & 0x7FF)
        }
    }

    fn header_matches(stored: &[u8], wanted: &[u8]) -> bool {
        if stored == wanted {
            return true;
        }
        // CAN 11 bit headers are compared on the low 11 bits.
        if stored.len() == 2 && wanted.len() == 2 {
            let a = (((stored[0] as u16) << 8) | stored[1] as u16) & 0x7FF;
            let b = (((wanted[0] as u16) << 8) | wanted[1] as u16) & 0x7FF;
            return a == b;
        }
        false
    }

    fn is_functional(&self, protocol: Protocol, header: &[u8]) -> bool {
        let functional = protocol.functional_header();
        if Self::header_matches(header, &functional) {
            return true;
        }
        // The adapter starts with 7DF. On a legacy bus that still means the
        // functional request until ATSH selects something else.
        protocol.is_legacy() && header == [0x07, 0xDF]
    }

    /// Answer one diagnostic request.
    pub fn request(
        &mut self,
        protocol: Protocol,
        header: &[u8],
        data: &[u8],
        t: f64,
    ) -> Vec<BusReply> {
        self.on_request(t);
        if data.is_empty() {
            return Vec::new();
        }
        let functional = self.is_functional(protocol, header);
        let mut replies = Vec::new();
        for i in 0..self.pack.units.len() {
            if t < self.units[i].silent_until {
                continue;
            }
            let unit = self.pack.units[i].clone();
            let addressed = Self::header_matches(header, &unit.request_header);
            let rule_header = unit.requests.iter().any(|rule| {
                rule.header
                    .as_ref()
                    .is_some_and(|wanted| Self::header_matches(header, wanted))
            });
            let hears = addressed || rule_header || (functional && unit.functional);
            if !hears {
                continue;
            }
            if let Some(reply) = self.answer_unit(i, &unit, protocol, header, data, t) {
                replies.push(reply);
            }
        }
        replies
    }

    fn answer_unit(
        &mut self,
        index: usize,
        unit: &Unit,
        protocol: Protocol,
        header: &[u8],
        data: &[u8],
        t: f64,
    ) -> Option<BusReply> {
        let physical = Self::header_matches(header, &unit.request_header);
        let delay = self.units[index].delay_ms;
        let source = self.source_of(protocol, unit);
        let collision = unit.collision;

        // A request that is defined only for another header is not answered
        // here, not even with a negative response.
        let defined_elsewhere = unit.requests.iter().any(|rule| {
            rule.request == data
                && rule
                    .header
                    .as_ref()
                    .is_some_and(|wanted| !Self::header_matches(header, wanted))
        });
        let defined_here = unit.requests.iter().any(|rule| {
            rule.request == data
                && rule
                    .header
                    .as_ref()
                    .is_none_or(|wanted| Self::header_matches(header, wanted))
        });
        if defined_elsewhere && !defined_here {
            return None;
        }

        // Explicit request rules first.
        for (ri, rule) in unit.requests.iter().enumerate() {
            if rule.request != data {
                continue;
            }
            if let Some(wanted) = &rule.header
                && !Self::header_matches(header, wanted)
            {
                continue;
            }
            if matches!(rule.reply, Reply::None) {
                return None;
            }
            if let Reply::Lines(lines) = &rule.reply {
                return Some(BusReply {
                    source,
                    payload: Vec::new(),
                    delay_ms: delay,
                    collision: rule.collision.or(collision),
                    raw_lines: Some(lines.clone()),
                });
            }
            let key = format!("{}:{ri}", unit.name);
            let payload = self.render_reply(&rule.reply, &key, t)?;
            return Some(BusReply {
                source,
                payload,
                delay_ms: delay,
                collision: rule.collision.or(collision),
                raw_lines: None,
            });
        }

        let payload = self.standard(index, unit, data, t, physical)?;
        Some(BusReply {
            source,
            payload,
            delay_ms: delay,
            collision,
            raw_lines: None,
        })
    }

    fn standard(
        &mut self,
        index: usize,
        unit: &Unit,
        data: &[u8],
        t: f64,
        physical: bool,
    ) -> Option<Vec<u8>> {
        match data[0] {
            0x01 => self.mode01(index, unit, data, t),
            0x03 => Some(code_list(
                0x43,
                &self.units[index].stored,
                !self.pack.protocol().is_legacy(),
            )),
            0x07 => Some(code_list(
                0x47,
                &self.units[index].pending,
                !self.pack.protocol().is_legacy(),
            )),
            0x0A => Some(code_list(
                0x4A,
                &self.units[index].permanent,
                !self.pack.protocol().is_legacy(),
            )),
            0x04 => {
                self.units[index].stored.clear();
                self.units[index].pending.clear();
                self.units[index].cleared = true;
                Some(vec![0x44])
            }
            0x09 => self.mode09(data),
            _ => {
                if physical {
                    Some(vec![0x7F, data[0], 0x11])
                } else {
                    None
                }
            }
        }
    }

    fn mode09(&self, data: &[u8]) -> Option<Vec<u8>> {
        if data.len() < 2 {
            return None;
        }
        match data[1] {
            0x00 => {
                let ids: Vec<i32> = if self.pack.vin.is_some() {
                    vec![0x02]
                } else {
                    Vec::new()
                };
                let mut out = vec![0x49, 0x00];
                out.extend(support_mask(&ids, 0));
                Some(out)
            }
            0x02 => {
                let vin = self.pack.vin.as_ref()?;
                let mut out = vec![0x49, 0x02, 0x01];
                out.extend(vin.as_bytes());
                Some(out)
            }
            _ => None,
        }
    }

    fn mode01(&mut self, index: usize, unit: &Unit, data: &[u8], t: f64) -> Option<Vec<u8>> {
        if data.len() < 2 {
            return None;
        }
        let pid = data[1];
        let supported: Vec<i32> = unit.mode01.supported.iter().map(|p| *p as i32).collect();
        if pid.is_multiple_of(0x20) {
            if pid != 0 && !supported.iter().any(|p| *p > pid as i32) {
                return None;
            }
            let mut out = vec![0x41, pid];
            out.extend(support_mask(&supported, pid as i32));
            return Some(out);
        }
        if !unit.mode01.supported.contains(&pid) || unit.mode01.no_data.contains(&pid) {
            return None;
        }
        if pid == 0x01 && !unit.mode01.values.contains_key(&pid) {
            let stored = &self.units[index].stored;
            let mil = if stored.is_empty() { 0 } else { 0x80 };
            return Some(vec![0x41, 0x01, mil | stored.len() as u8, 0x07, 0xE5, 0x00]);
        }
        let reply = unit.mode01.values.get(&pid)?.clone();
        let key = format!("{}:01:{pid:02X}", unit.name);
        let mut body = self.render_reply(&reply, &key, t)?;
        if pid == 0x01
            && self.units[index].cleared
            && matches!(reply, Reply::Bytes(_))
            && let Some(first) = body.first_mut()
        {
            // MIL off, stored DTC count 0.
            *first = 0;
        }
        let mut out = vec![0x41, pid];
        out.extend(body);
        Some(out)
    }
}

fn code_list(sid: u8, codes: &[String], with_count: bool) -> Vec<u8> {
    let mut out = vec![sid];
    if with_count {
        out.push(codes.len() as u8);
    }
    for code in codes {
        put_dtc(&mut out, code);
    }
    if !with_count {
        while out.len() < 7 {
            out.push(0);
        }
    }
    out
}
