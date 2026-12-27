//! Evaluating pack signals as functions of time, request count and seed.

use std::collections::BTreeMap;

use super::model::*;
use super::random::{derive, unit_at};
use crate::sim::simulate;

pub(super) struct SignalCtx<'a> {
    pub t: f64,
    pub request_count: u64,
    pub seed: u64,
    pub engine_start: f64,
    pub overrides: &'a BTreeMap<String, f64>,
    pub signals: &'a BTreeMap<String, Signal>,
}

fn builtin(name: &str, t: f64, engine_start: f64) -> f64 {
    let s = simulate(t, engine_start);
    let key = name.strip_prefix("drive_cycle.").unwrap_or(name);
    match key {
        "rpm" => s.rpm,
        "speed" => s.speed,
        "coolant" => s.coolant,
        "fuel_level" => s.fuel_level,
        "load" => s.load,
        "throttle" => s.throttle_abs,
        "iat" => s.iat,
        "maf" => s.maf,
        "map" => s.map,
        "oil" => s.oil,
        "battery" => s.battery,
        "fuel_rate" => s.fuel_rate,
        "odometer" => s.odometer,
        "distance_km" => s.distance_km,
        _ => 0.0,
    }
}

fn interp(points: &[(f64, f64)], x: f64, step: bool) -> f64 {
    if x <= points[0].0 {
        return points[0].1;
    }
    if x >= points[points.len() - 1].0 {
        return points[points.len() - 1].1;
    }
    for pair in points.windows(2) {
        let (x0, y0) = pair[0];
        let (x1, y1) = pair[1];
        if x >= x0 && x <= x1 {
            if step || (x1 - x0).abs() < f64::EPSILON {
                return y0;
            }
            let f = (x - x0) / (x1 - x0);
            return y0 + (y1 - y0) * f;
        }
    }
    points[points.len() - 1].1
}

fn noise_value(amplitude: f64, seed: u64, t: f64, request_count: u64) -> f64 {
    let counter = request_count.wrapping_mul(1_000_003) ^ ((t * 1000.0).floor() as i64 as u64);
    (unit_at(seed, counter) * 2.0 - 1.0) * amplitude
}

fn slosh_value(amplitude: f64, period_s: f64, damping: f64, seed: u64, t: f64) -> f64 {
    let phase = unit_at(seed, 0) * std::f64::consts::TAU;
    let period = if period_s.abs() < 1e-9 { 1.0 } else { period_s };
    let decay = if damping > 0.0 {
        (-damping * t.max(0.0)).exp()
    } else {
        1.0
    };
    amplitude * decay * (std::f64::consts::TAU * t / period + phase).sin()
}

fn stream_seed(ctx: &SignalCtx, name: &str, position: usize, explicit: Option<u64>) -> u64 {
    explicit.unwrap_or_else(|| derive(ctx.seed, "signal", name, position))
}

pub(super) fn eval_named(name: &str, ctx: &SignalCtx, depth: usize) -> f64 {
    if depth > 16 {
        return 0.0;
    }
    if let Some(v) = ctx.overrides.get(name) {
        return *v;
    }
    match ctx.signals.get(name) {
        Some(signal) => eval_signal(signal, name, 0, ctx, depth + 1),
        None => 0.0,
    }
}

fn eval_input(input: &Option<String>, ctx: &SignalCtx, depth: usize, current: f64) -> f64 {
    match input {
        Some(other) => eval_named(other, ctx, depth + 1),
        None => current,
    }
}

pub(super) fn eval_signal(
    signal: &Signal,
    name: &str,
    position: usize,
    ctx: &SignalCtx,
    depth: usize,
) -> f64 {
    if depth > 16 {
        return 0.0;
    }
    match signal {
        Signal::Const(v) => *v,
        Signal::Builtin(b) => builtin(b, ctx.t, ctx.engine_start),
        Signal::Ramp {
            from,
            to,
            seconds,
            repeat,
        } => {
            if *seconds <= 0.0 {
                return *to;
            }
            let mut x = ctx.t / seconds;
            if *repeat {
                x = x.rem_euclid(1.0);
            } else {
                x = x.clamp(0.0, 1.0);
            }
            from + (to - from) * x
        }
        Signal::Curve {
            input,
            points,
            step,
        } => {
            let x = eval_named(input, ctx, depth + 1);
            interp(points, x, *step)
        }
        Signal::Noise {
            input,
            amplitude,
            seed,
        } => {
            let base = eval_input(input, ctx, depth, 0.0);
            base + noise_value(
                *amplitude,
                stream_seed(ctx, name, position, *seed),
                ctx.t,
                ctx.request_count,
            )
        }
        Signal::Slosh {
            input,
            amplitude,
            period_s,
            seed,
            damping,
        } => {
            let base = eval_input(input, ctx, depth, 0.0);
            base + slosh_value(
                *amplitude,
                *period_s,
                *damping,
                stream_seed(ctx, name, position, *seed),
                ctx.t,
            )
        }
        Signal::Steps { base, steps } => {
            let mut value = match base {
                Some(b) => match b.as_ref() {
                    SignalOrName::Name(n) => eval_named(n, ctx, depth + 1),
                    SignalOrName::Signal(s) => eval_signal(s, name, position, ctx, depth + 1),
                },
                None => 0.0,
            };
            for (at, v) in steps {
                if ctx.t >= *at {
                    value = *v;
                }
            }
            value
        }
        Signal::Sequence { values, repeat } => {
            if values.is_empty() {
                return 0.0;
            }
            let i = ctx.request_count as usize;
            if *repeat {
                values[i % values.len()]
            } else {
                values[i.min(values.len() - 1)]
            }
        }
        Signal::Hold { signal, seconds } => {
            let period = if *seconds <= 0.0 { 1.0 } else { *seconds };
            let held_t = (ctx.t / period).floor() * period;
            let held = SignalCtx {
                t: held_t,
                request_count: ctx.request_count,
                seed: ctx.seed,
                engine_start: ctx.engine_start,
                overrides: ctx.overrides,
                signals: ctx.signals,
            };
            eval_named(signal, &held, depth + 1)
        }
        Signal::Chain {
            base,
            then,
            clamp,
            quantize,
        } => {
            let mut value = eval_signal(base, name, position, ctx, depth + 1);
            for (i, modifier) in then.iter().enumerate() {
                value = apply_modifier(modifier, value, name, i + 1, ctx);
            }
            if let Some((lo, hi)) = clamp {
                value = value.clamp(*lo, *hi);
            }
            if let Some(step) = quantize
                && *step > 0.0
            {
                value = (value / step).round() * step;
            }
            value
        }
    }
}

fn apply_modifier(
    modifier: &Modifier,
    value: f64,
    name: &str,
    position: usize,
    ctx: &SignalCtx,
) -> f64 {
    match modifier {
        Modifier::Curve { points, step } => interp(points, value, *step),
        Modifier::Noise { amplitude, seed } => {
            value
                + noise_value(
                    *amplitude,
                    stream_seed(ctx, name, position, *seed),
                    ctx.t,
                    ctx.request_count,
                )
        }
        Modifier::Slosh {
            amplitude,
            period_s,
            seed,
            damping,
        } => {
            value
                + slosh_value(
                    *amplitude,
                    *period_s,
                    *damping,
                    stream_seed(ctx, name, position, *seed),
                    ctx.t,
                )
        }
        Modifier::Steps { steps } => {
            let mut v = value;
            for (at, next) in steps {
                if ctx.t >= *at {
                    v = *next;
                }
            }
            v
        }
        Modifier::Clamp(lo, hi) => value.clamp(*lo, *hi),
        Modifier::Quantize(step) => {
            if *step > 0.0 {
                (value / step).round() * step
            } else {
                value
            }
        }
    }
}

pub(super) fn encode_value(value: f64, encode: Encode) -> Vec<u8> {
    let round = |v: f64| v.round();
    match encode {
        Encode::U8 => vec![round(value).clamp(0.0, 255.0) as u8],
        Encode::U16 => {
            let v = round(value).clamp(0.0, 65535.0) as u32;
            vec![(v >> 8) as u8, v as u8]
        }
        Encode::U16Times4 => {
            let v = round(value * 4.0).clamp(0.0, 65535.0) as u32;
            vec![(v >> 8) as u8, v as u8]
        }
        Encode::Percent => vec![round(value * 255.0 / 100.0).clamp(0.0, 255.0) as u8],
        Encode::I16 => {
            let v = round(value).clamp(-32768.0, 32767.0) as i32 as u16;
            vec![(v >> 8) as u8, v as u8]
        }
        Encode::U32 => {
            let v = round(value).clamp(0.0, 4_294_967_295.0) as u64;
            vec![(v >> 24) as u8, (v >> 16) as u8, (v >> 8) as u8, v as u8]
        }
        Encode::Ascii => round(value).to_string().into_bytes(),
    }
}
