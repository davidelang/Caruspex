//! Reading and validating vehicle pack JSON.

use std::collections::BTreeMap;

use serde_json::{Map, Value};

use super::model::*;

type R<T> = Result<T, String>;

const MAX_PACK_BYTES: usize = 1024 * 1024;

fn obj<'a>(v: &'a Value, what: &str) -> R<&'a Map<String, Value>> {
    v.as_object()
        .ok_or_else(|| format!("{what}: expected an object"))
}

fn deny_unknown(map: &Map<String, Value>, allowed: &[&str], what: &str) -> R<()> {
    for key in map.keys() {
        if !allowed.contains(&key.as_str()) {
            return Err(format!("{what}: unknown field \"{key}\""));
        }
    }
    Ok(())
}

fn string_field(map: &Map<String, Value>, key: &str, what: &str) -> R<String> {
    match map.get(key) {
        Some(Value::String(s)) => Ok(s.clone()),
        Some(_) => Err(format!("{what}: \"{key}\" must be a string")),
        None => Err(format!("{what}: missing \"{key}\"")),
    }
}

fn number(v: &Value, what: &str) -> R<f64> {
    let n = v
        .as_f64()
        .ok_or_else(|| format!("{what}: expected a number"))?;
    if !n.is_finite() {
        return Err(format!("{what}: number must be finite"));
    }
    Ok(n)
}

fn opt_number(map: &Map<String, Value>, key: &str, what: &str) -> R<Option<f64>> {
    match map.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => Ok(Some(number(v, &format!("{what}.{key}"))?)),
    }
}

fn hex_bytes(text: &str, what: &str) -> R<Vec<u8>> {
    let compact: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    if compact.is_empty()
        || !compact.len().is_multiple_of(2)
        || !compact.chars().all(|c| c.is_ascii_hexdigit())
    {
        return Err(format!("{what}: \"{text}\" is not a hex byte string"));
    }
    let mut out = Vec::new();
    let chars: Vec<char> = compact.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let byte = u8::from_str_radix(&format!("{}{}", chars[i], chars[i + 1]), 16)
            .map_err(|_| format!("{what}: bad hex"))?;
        out.push(byte);
        i += 2;
    }
    Ok(out)
}

fn header_len_ok(protocol: Protocol, digits: usize) -> bool {
    if protocol.is_can11() {
        digits == 3
    } else if protocol.is_can29() {
        digits == 8
    } else {
        digits == 6
    }
}

fn parse_header(text: &str, protocols: &[Protocol], what: &str) -> R<Vec<u8>> {
    let compact: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    if !compact.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(format!("{what}: header \"{text}\" is not hex"));
    }
    if !protocols.iter().any(|p| header_len_ok(*p, compact.len())) {
        return Err(format!(
            "{what}: header \"{text}\" has the wrong length for the protocol"
        ));
    }
    let padded = if compact.len() % 2 == 1 {
        format!("0{compact}")
    } else {
        compact
    };
    hex_bytes(&padded, what)
}

fn parse_protocol_value(v: &Value, what: &str) -> R<Protocol> {
    let text = match v {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        _ => return Err(format!("{what}: protocol must be a string")),
    };
    let n: i32 = text
        .parse()
        .map_err(|_| format!("{what}: unknown protocol \"{text}\""))?;
    Protocol::from_number(n).ok_or_else(|| format!("{what}: unknown protocol \"{text}\""))
}

fn parse_seed(v: &Value, what: &str) -> R<SeedChoice> {
    match v {
        Value::String(s) if s == "random" => Ok(SeedChoice::Random),
        Value::Number(n) => {
            if let Some(u) = n.as_u64() {
                Ok(SeedChoice::Fixed(u))
            } else {
                Err(format!(
                    "{what}: seed must be an unsigned 64-bit integer or \"random\""
                ))
            }
        }
        _ => Err(format!(
            "{what}: seed must be an unsigned 64-bit integer or \"random\""
        )),
    }
}

fn parse_encode(text: &str, what: &str) -> R<Encode> {
    Ok(match text {
        "u8" => Encode::U8,
        "u16" => Encode::U16,
        "u16*4" => Encode::U16Times4,
        "percent" => Encode::Percent,
        "i16" => Encode::I16,
        "u32" => Encode::U32,
        "ascii" => Encode::Ascii,
        _ => return Err(format!("{what}: unknown encoding \"{text}\"")),
    })
}

fn parse_collision(v: &Value, what: &str) -> R<Collision> {
    match v.as_str() {
        Some("data_error") => Ok(Collision::DataError),
        Some("garbled") => Ok(Collision::Garbled),
        Some("duplicate") => Ok(Collision::Duplicate),
        _ => Err(format!(
            "{what}: collision must be \"data_error\", \"garbled\" or \"duplicate\""
        )),
    }
}

fn parse_reply(v: &Value, what: &str) -> R<Reply> {
    if let Some(s) = v.as_str() {
        return match s {
            "no_data" => Ok(Reply::NoData),
            "none" => Ok(Reply::None),
            _ => Err(format!("{what}: unknown reply \"{s}\"")),
        };
    }
    let map = obj(v, what)?;
    deny_unknown(
        map,
        &[
            "bytes", "prefix", "signal", "encode", "negative", "lines", "sequence", "repeat",
        ],
        what,
    )?;
    if let Some(b) = map.get("bytes") {
        let s = b
            .as_str()
            .ok_or_else(|| format!("{what}: bytes must be a string"))?;
        return Ok(Reply::Bytes(hex_bytes(s, what)?));
    }
    if let Some(n) = map.get("negative") {
        let s = n
            .as_str()
            .ok_or_else(|| format!("{what}: negative must be a string"))?;
        return Ok(Reply::Negative(hex_bytes(s, what)?));
    }
    if let Some(lines) = map.get("lines") {
        let arr = lines
            .as_array()
            .ok_or_else(|| format!("{what}: lines must be an array"))?;
        let mut out = Vec::new();
        for line in arr {
            out.push(
                line.as_str()
                    .ok_or_else(|| format!("{what}: lines must be strings"))?
                    .to_string(),
            );
        }
        return Ok(Reply::Lines(out));
    }
    if let Some(seq) = map.get("sequence") {
        let arr = seq
            .as_array()
            .ok_or_else(|| format!("{what}: sequence must be an array"))?;
        let mut replies = Vec::new();
        for (i, item) in arr.iter().enumerate() {
            replies.push(parse_reply(item, &format!("{what}.sequence[{i}]"))?);
        }
        let repeat = map.get("repeat").and_then(|v| v.as_bool()).unwrap_or(true);
        return Ok(Reply::Sequence { replies, repeat });
    }
    if map.contains_key("signal") || map.contains_key("prefix") {
        let signal = string_field(map, "signal", what)?;
        let prefix = match map.get("prefix") {
            Some(Value::String(s)) => hex_bytes(s, what)?,
            None => Vec::new(),
            _ => return Err(format!("{what}: prefix must be a string")),
        };
        let encode = match map.get("encode") {
            Some(Value::String(s)) => parse_encode(s, what)?,
            None => Encode::U16,
            _ => return Err(format!("{what}: encode must be a string")),
        };
        return Ok(Reply::Signal {
            prefix,
            signal,
            encode,
        });
    }
    Err(format!("{what}: reply has no known form"))
}

fn parse_points(v: &Value, what: &str) -> R<Vec<(f64, f64)>> {
    let arr = v
        .as_array()
        .ok_or_else(|| format!("{what}: points must be an array"))?;
    if arr.len() < 2 {
        return Err(format!("{what}: a curve needs at least two points"));
    }
    let mut points = Vec::new();
    for (i, p) in arr.iter().enumerate() {
        let pair = p
            .as_array()
            .ok_or_else(|| format!("{what}: point {i} must be [x, y]"))?;
        if pair.len() != 2 {
            return Err(format!("{what}: point {i} must be [x, y]"));
        }
        points.push((
            number(&pair[0], &format!("{what}[{i}]"))?,
            number(&pair[1], &format!("{what}[{i}]"))?,
        ));
    }
    Ok(points)
}

fn parse_steps(v: &Value, what: &str) -> R<Vec<(f64, f64)>> {
    let arr = v
        .as_array()
        .ok_or_else(|| format!("{what}: steps must be an array"))?;
    let mut steps = Vec::new();
    for (i, p) in arr.iter().enumerate() {
        let m = obj(p, &format!("{what}[{i}]"))?;
        deny_unknown(m, &["at_s", "value"], &format!("{what}[{i}]"))?;
        let at = m
            .get("at_s")
            .ok_or_else(|| format!("{what}[{i}]: missing at_s"))?;
        let value = m
            .get("value")
            .ok_or_else(|| format!("{what}[{i}]: missing value"))?;
        steps.push((
            number(at, &format!("{what}[{i}].at_s"))?,
            number(value, &format!("{what}[{i}].value"))?,
        ));
    }
    Ok(steps)
}

fn opt_seed(map: &Map<String, Value>, what: &str) -> R<Option<u64>> {
    match map.get("seed") {
        None => Ok(None),
        Some(Value::Number(n)) => n
            .as_u64()
            .map(Some)
            .ok_or_else(|| format!("{what}: seed must be an unsigned 64-bit integer")),
        Some(_) => Err(format!("{what}: seed must be an unsigned 64-bit integer")),
    }
}

fn parse_modifier(v: &Value, what: &str) -> R<Modifier> {
    let map = obj(v, what)?;
    if let Some(c) = map.get("curve") {
        let cm = obj(c, what)?;
        let points = parse_points(
            cm.get("points")
                .ok_or_else(|| format!("{what}: curve needs points"))?,
            what,
        )?;
        let step = cm.get("interp").and_then(|v| v.as_str()) == Some("step");
        return Ok(Modifier::Curve { points, step });
    }
    if let Some(n) = map.get("noise") {
        let nm = obj(n, what)?;
        let amplitude = number(
            nm.get("amplitude")
                .ok_or_else(|| format!("{what}: noise needs amplitude"))?,
            what,
        )?;
        return Ok(Modifier::Noise {
            amplitude,
            seed: opt_seed(nm, what)?,
        });
    }
    if let Some(s) = map.get("slosh") {
        let sm = obj(s, what)?;
        return Ok(Modifier::Slosh {
            amplitude: number(
                sm.get("amplitude")
                    .ok_or_else(|| format!("{what}: slosh needs amplitude"))?,
                what,
            )?,
            period_s: opt_number(sm, "period_s", what)?.unwrap_or(2.5),
            seed: opt_seed(sm, what)?,
            damping: opt_number(sm, "damping", what)?.unwrap_or(0.0),
        });
    }
    if let Some(s) = map.get("steps") {
        return Ok(Modifier::Steps {
            steps: parse_steps(s, what)?,
        });
    }
    if let Some(c) = map.get("clamp") {
        let arr = c
            .as_array()
            .ok_or_else(|| format!("{what}: clamp must be [min, max]"))?;
        if arr.len() != 2 {
            return Err(format!("{what}: clamp must be [min, max]"));
        }
        return Ok(Modifier::Clamp(
            number(&arr[0], what)?,
            number(&arr[1], what)?,
        ));
    }
    if let Some(q) = map.get("quantize") {
        return Ok(Modifier::Quantize(number(q, what)?));
    }
    Err(format!("{what}: unknown modifier"))
}

fn parse_signal(v: &Value, what: &str) -> R<Signal> {
    if let Some(n) = v.as_f64() {
        return Ok(Signal::Const(n));
    }
    let map = obj(v, what)?;
    deny_unknown(
        map,
        &[
            "const", "builtin", "ramp", "curve", "noise", "slosh", "steps", "base", "sequence",
            "repeat", "hold", "then", "clamp", "quantize",
        ],
        what,
    )?;
    let mut base = if let Some(c) = map.get("const") {
        Signal::Const(number(c, what)?)
    } else if let Some(b) = map.get("builtin") {
        let name = b
            .as_str()
            .ok_or_else(|| format!("{what}: builtin must be a string"))?;
        Signal::Builtin(name.to_string())
    } else if let Some(r) = map.get("ramp") {
        let rm = obj(r, what)?;
        deny_unknown(rm, &["from", "to", "seconds", "repeat"], what)?;
        Signal::Ramp {
            from: number(
                rm.get("from")
                    .ok_or_else(|| format!("{what}: ramp needs from"))?,
                what,
            )?,
            to: number(
                rm.get("to")
                    .ok_or_else(|| format!("{what}: ramp needs to"))?,
                what,
            )?,
            seconds: number(
                rm.get("seconds")
                    .ok_or_else(|| format!("{what}: ramp needs seconds"))?,
                what,
            )?,
            repeat: rm.get("repeat").and_then(|v| v.as_bool()).unwrap_or(false),
        }
    } else if let Some(c) = map.get("curve") {
        let cm = obj(c, what)?;
        deny_unknown(cm, &["input", "points", "interp"], what)?;
        Signal::Curve {
            input: string_field(cm, "input", what)?,
            points: parse_points(
                cm.get("points")
                    .ok_or_else(|| format!("{what}: curve needs points"))?,
                what,
            )?,
            step: cm.get("interp").and_then(|v| v.as_str()) == Some("step"),
        }
    } else if let Some(n) = map.get("noise") {
        let nm = obj(n, what)?;
        Signal::Noise {
            input: nm
                .get("input")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string()),
            amplitude: number(
                nm.get("amplitude")
                    .ok_or_else(|| format!("{what}: noise needs amplitude"))?,
                what,
            )?,
            seed: opt_seed(nm, what)?,
        }
    } else if let Some(s) = map.get("slosh") {
        let sm = obj(s, what)?;
        Signal::Slosh {
            input: sm
                .get("input")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string()),
            amplitude: number(
                sm.get("amplitude")
                    .ok_or_else(|| format!("{what}: slosh needs amplitude"))?,
                what,
            )?,
            period_s: opt_number(sm, "period_s", what)?.unwrap_or(2.5),
            seed: opt_seed(sm, what)?,
            damping: opt_number(sm, "damping", what)?.unwrap_or(0.0),
        }
    } else if let Some(s) = map.get("steps") {
        let base = match map.get("base") {
            None => None,
            Some(Value::String(name)) => Some(Box::new(SignalOrName::Name(name.clone()))),
            Some(n @ Value::Number(_)) => Some(Box::new(SignalOrName::Signal(Signal::Const(
                number(n, &format!("{what}.base"))?,
            )))),
            Some(other) => Some(Box::new(SignalOrName::Signal(parse_signal(other, what)?))),
        };
        Signal::Steps {
            base,
            steps: parse_steps(s, what)?,
        }
    } else if let Some(s) = map.get("sequence") {
        let arr = s
            .as_array()
            .ok_or_else(|| format!("{what}: sequence must be an array"))?;
        let mut values = Vec::new();
        for item in arr {
            values.push(number(item, what)?);
        }
        Signal::Sequence {
            values,
            repeat: map.get("repeat").and_then(|v| v.as_bool()).unwrap_or(true),
        }
    } else if let Some(h) = map.get("hold") {
        let hm = obj(h, what)?;
        Signal::Hold {
            signal: string_field(hm, "signal", what)?,
            seconds: number(
                hm.get("seconds")
                    .ok_or_else(|| format!("{what}: hold needs seconds"))?,
                what,
            )?,
        }
    } else if map.contains_key("then") || map.contains_key("clamp") || map.contains_key("quantize")
    {
        Signal::Const(0.0)
    } else {
        return Err(format!("{what}: unknown signal form"));
    };

    let mut then = Vec::new();
    if let Some(t) = map.get("then") {
        let arr = t
            .as_array()
            .ok_or_else(|| format!("{what}: then must be an array"))?;
        for (i, item) in arr.iter().enumerate() {
            then.push(parse_modifier(item, &format!("{what}.then[{i}]"))?);
        }
    }
    let clamp = match map.get("clamp") {
        Some(c) => {
            let arr = c
                .as_array()
                .ok_or_else(|| format!("{what}: clamp must be [min, max]"))?;
            if arr.len() != 2 {
                return Err(format!("{what}: clamp must be [min, max]"));
            }
            Some((number(&arr[0], what)?, number(&arr[1], what)?))
        }
        None => None,
    };
    let quantize = opt_number(map, "quantize", what)?;
    if !then.is_empty() || clamp.is_some() || quantize.is_some() {
        base = Signal::Chain {
            base: Box::new(base),
            then,
            clamp,
            quantize,
        };
    }
    Ok(base)
}

fn parse_dtc_code(v: &Value, what: &str) -> R<String> {
    let s = v
        .as_str()
        .ok_or_else(|| format!("{what}: DTC must be a string"))?;
    let ok = s.len() == 5
        && matches!(s.as_bytes()[0], b'P' | b'C' | b'B' | b'U')
        && s[1..].chars().all(|c| c.is_ascii_hexdigit());
    if !ok {
        return Err(format!("{what}: \"{s}\" is not a DTC"));
    }
    Ok(s.to_ascii_uppercase())
}

fn parse_dtcs(v: &Value, what: &str) -> R<Dtcs> {
    let map = obj(v, what)?;
    deny_unknown(map, &["stored", "pending", "permanent"], what)?;
    let mut dtcs = Dtcs::default();
    for (key, slot) in [
        ("stored", &mut dtcs.stored),
        ("pending", &mut dtcs.pending),
        ("permanent", &mut dtcs.permanent),
    ] {
        if let Some(list) = map.get(key) {
            let arr = list
                .as_array()
                .ok_or_else(|| format!("{what}.{key}: expected an array"))?;
            for item in arr {
                slot.push(parse_dtc_code(item, &format!("{what}.{key}"))?);
            }
        }
    }
    Ok(dtcs)
}

fn pid_byte(v: &Value, what: &str) -> R<u8> {
    let s = v
        .as_str()
        .ok_or_else(|| format!("{what}: PID must be a hex string"))?;
    u8::from_str_radix(s, 16).map_err(|_| format!("{what}: \"{s}\" is not a PID"))
}

fn parse_unit(v: &Value, protocols: &[Protocol], index: usize) -> R<Unit> {
    let what = format!("units[{index}]");
    let map = obj(v, &what)?;
    deny_unknown(
        map,
        &[
            "name",
            "request_header",
            "response_header",
            "functional",
            "mode01",
            "requests",
            "dtcs",
            "collision",
        ],
        &what,
    )?;
    let name = string_field(map, "name", &what)?;
    let request_header = parse_header(
        &string_field(map, "request_header", &what)?,
        protocols,
        &format!("{what}.request_header"),
    )?;
    let response_header = parse_header(
        &string_field(map, "response_header", &what)?,
        protocols,
        &format!("{what}.response_header"),
    )?;
    let functional = map
        .get("functional")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let mut mode01 = Mode01::default();
    if let Some(m) = map.get("mode01") {
        let mm = obj(m, &format!("{what}.mode01"))?;
        deny_unknown(
            mm,
            &["supported", "no_data", "values"],
            &format!("{what}.mode01"),
        )?;
        if let Some(list) = mm.get("supported") {
            let arr = list
                .as_array()
                .ok_or_else(|| format!("{what}.mode01.supported: expected an array"))?;
            for item in arr {
                mode01
                    .supported
                    .push(pid_byte(item, &format!("{what}.mode01.supported"))?);
            }
        }
        if let Some(list) = mm.get("no_data") {
            let arr = list
                .as_array()
                .ok_or_else(|| format!("{what}.mode01.no_data: expected an array"))?;
            for item in arr {
                mode01
                    .no_data
                    .push(pid_byte(item, &format!("{what}.mode01.no_data"))?);
            }
        }
        if let Some(values) = mm.get("values") {
            let vm = obj(values, &format!("{what}.mode01.values"))?;
            for (key, reply) in vm {
                let pid = u8::from_str_radix(key, 16)
                    .map_err(|_| format!("{what}.mode01.values: \"{key}\" is not a PID"))?;
                mode01.values.insert(
                    pid,
                    parse_reply(reply, &format!("{what}.mode01.values.{key}"))?,
                );
            }
        }
    }
    let mut requests = Vec::new();
    if let Some(list) = map.get("requests") {
        let arr = list
            .as_array()
            .ok_or_else(|| format!("{what}.requests: expected an array"))?;
        for (i, item) in arr.iter().enumerate() {
            let rw = format!("{what}.requests[{i}]");
            let rm = obj(item, &rw)?;
            deny_unknown(rm, &["request", "header", "reply", "collision"], &rw)?;
            let request = hex_bytes(&string_field(rm, "request", &rw)?, &rw)?;
            let header = match rm.get("header") {
                Some(Value::String(s)) => Some(parse_header(s, protocols, &rw)?),
                None => None,
                _ => return Err(format!("{rw}: header must be a string")),
            };
            let reply = parse_reply(
                rm.get("reply")
                    .ok_or_else(|| format!("{rw}: missing reply"))?,
                &rw,
            )?;
            let collision = match rm.get("collision") {
                Some(c) => Some(parse_collision(c, &rw)?),
                None => None,
            };
            requests.push(RequestRule {
                request,
                header,
                reply,
                collision,
            });
        }
    }
    let dtcs = match map.get("dtcs") {
        Some(d) => parse_dtcs(d, &format!("{what}.dtcs"))?,
        None => Dtcs::default(),
    };
    let collision = match map.get("collision") {
        Some(c) => Some(parse_collision(c, &what)?),
        None => None,
    };
    Ok(Unit {
        name,
        request_header,
        response_header,
        functional,
        mode01,
        requests,
        dtcs,
        collision,
    })
}

fn parse_event(v: &Value, index: usize) -> R<Event> {
    let what = format!("events[{index}]");
    let map = obj(v, &what)?;
    deny_unknown(
        map,
        &[
            "at_s",
            "at_request",
            "chance_per_request",
            "rate_per_minute",
            "cooldown_s",
            "max_times",
            "after_s",
            "before_s",
            "disconnect",
            "cable_off",
            "dtc",
            "silence",
            "delay",
            "set_signal",
            "raw_line",
        ],
        &what,
    )?;
    let mut triggers = Vec::new();
    if let Some(v) = map.get("at_s") {
        triggers.push(Trigger::AtS(number(v, &what)?));
    }
    if let Some(v) = map.get("at_request") {
        let n = number(v, &what)?;
        if n < 0.0 {
            return Err(format!("{what}: at_request must not be negative"));
        }
        triggers.push(Trigger::AtRequest(n as u64));
    }
    if let Some(v) = map.get("chance_per_request") {
        let p = number(v, &what)?;
        if !(0.0..=1.0).contains(&p) {
            return Err(format!(
                "{what}: chance_per_request must be between 0 and 1"
            ));
        }
        triggers.push(Trigger::ChancePerRequest(p));
    }
    if let Some(v) = map.get("rate_per_minute") {
        let r = number(v, &what)?;
        if r < 0.0 {
            return Err(format!("{what}: rate_per_minute must not be negative"));
        }
        triggers.push(Trigger::RatePerMinute(r));
    }
    if triggers.len() != 1 {
        return Err(format!(
            "{what}: an event needs exactly one trigger (at_s, at_request, chance_per_request or rate_per_minute)"
        ));
    }
    let trigger = triggers.remove(0);
    let probabilistic = matches!(
        trigger,
        Trigger::ChancePerRequest(_) | Trigger::RatePerMinute(_)
    );
    let has_limits = ["cooldown_s", "max_times", "after_s", "before_s"]
        .iter()
        .any(|k| map.contains_key(*k));
    if has_limits && !probabilistic {
        return Err(format!(
            "{what}: cooldown_s, max_times, after_s and before_s are only for probabilistic triggers"
        ));
    }
    let cooldown_s = opt_number(map, "cooldown_s", &what)?.unwrap_or(0.0);
    if cooldown_s < 0.0 {
        return Err(format!("{what}: cooldown_s must not be negative"));
    }
    let max_times = match map.get("max_times") {
        None => None,
        Some(v) => {
            let n = number(v, &what)?;
            if n < 1.0 || n.fract() != 0.0 {
                return Err(format!("{what}: max_times must be a positive integer"));
            }
            Some(n as u32)
        }
    };
    let after_s = opt_number(map, "after_s", &what)?.unwrap_or(f64::NEG_INFINITY);
    let before_s = opt_number(map, "before_s", &what)?.unwrap_or(f64::INFINITY);
    if before_s <= after_s {
        return Err(format!("{what}: before_s must be after after_s"));
    }

    let mut actions = Vec::new();
    if let Some(d) = map.get("disconnect") {
        let dm = obj(d, &what)?;
        let seconds = number(
            dm.get("seconds")
                .ok_or_else(|| format!("{what}: disconnect needs seconds"))?,
            &what,
        )?;
        actions.push(Action::Disconnect { seconds });
    }
    if map.get("cable_off").and_then(|v| v.as_bool()) == Some(true) {
        actions.push(Action::CableOff);
    }
    if let Some(d) = map.get("dtc") {
        let dm = obj(d, &what)?;
        deny_unknown(dm, &["unit", "add_stored", "add_pending", "remove"], &what)?;
        let unit = string_field(dm, "unit", &what)?;
        let code = |key: &str| -> R<Option<String>> {
            match dm.get(key) {
                None => Ok(None),
                Some(v) => Ok(Some(parse_dtc_code(v, &what)?)),
            }
        };
        actions.push(Action::Dtc {
            unit,
            add_stored: code("add_stored")?,
            add_pending: code("add_pending")?,
            remove: code("remove")?,
        });
    }
    if let Some(s) = map.get("silence") {
        let sm = obj(s, &what)?;
        actions.push(Action::Silence {
            unit: string_field(sm, "unit", &what)?,
            seconds: number(
                sm.get("seconds")
                    .ok_or_else(|| format!("{what}: silence needs seconds"))?,
                &what,
            )?,
        });
    }
    if let Some(d) = map.get("delay") {
        let dm = obj(d, &what)?;
        actions.push(Action::Delay {
            unit: string_field(dm, "unit", &what)?,
            ms: number(
                dm.get("ms")
                    .ok_or_else(|| format!("{what}: delay needs ms"))?,
                &what,
            )?,
        });
    }
    if let Some(s) = map.get("set_signal") {
        let sm = obj(s, &what)?;
        actions.push(Action::SetSignal {
            signal: string_field(sm, "signal", &what)?,
            value: number(
                sm.get("value")
                    .ok_or_else(|| format!("{what}: set_signal needs value"))?,
                &what,
            )?,
        });
    }
    if let Some(r) = map.get("raw_line") {
        let s = r
            .as_str()
            .ok_or_else(|| format!("{what}: raw_line must be a string"))?;
        actions.push(Action::RawLine(s.to_string()));
    }
    if actions.len() != 1 {
        return Err(format!("{what}: an event needs exactly one action"));
    }
    Ok(Event {
        trigger,
        action: actions.remove(0),
        cooldown_s,
        max_times,
        after_s,
        before_s,
    })
}

fn collect_signal_refs(signal: &Signal, out: &mut Vec<String>) {
    match signal {
        Signal::Curve { input, .. } => out.push(input.clone()),
        Signal::Noise {
            input: Some(input), ..
        }
        | Signal::Slosh {
            input: Some(input), ..
        } => out.push(input.clone()),
        Signal::Hold { signal, .. } => out.push(signal.clone()),
        Signal::Steps {
            base: Some(base), ..
        } => match base.as_ref() {
            SignalOrName::Name(name) => out.push(name.clone()),
            SignalOrName::Signal(s) => collect_signal_refs(s, out),
        },
        Signal::Chain { base, .. } => collect_signal_refs(base, out),
        _ => {}
    }
}

fn collect_reply_refs(reply: &Reply, out: &mut Vec<String>) {
    match reply {
        Reply::Signal { signal, .. } => out.push(signal.clone()),
        Reply::Sequence { replies, .. } => {
            for r in replies {
                collect_reply_refs(r, out);
            }
        }
        _ => {}
    }
}

const BUILTINS: &[&str] = &[
    "rpm",
    "speed",
    "coolant",
    "fuel_level",
    "load",
    "throttle",
    "iat",
    "maf",
    "map",
    "oil",
    "battery",
    "fuel_rate",
    "odometer",
    "distance_km",
];

fn builtin_name(signal: &Signal) -> Option<&str> {
    match signal {
        Signal::Builtin(name) => Some(name.strip_prefix("drive_cycle.").unwrap_or(name)),
        Signal::Chain { base, .. } => builtin_name(base),
        _ => None,
    }
}

fn check_signal_cycle(
    name: &str,
    signals: &BTreeMap<String, Signal>,
    path: &mut Vec<String>,
) -> R<()> {
    if path.iter().any(|seen| seen == name) {
        path.push(name.to_string());
        return Err(format!("signals form a cycle: {}", path.join(" -> ")));
    }
    let Some(signal) = signals.get(name) else {
        return Ok(());
    };
    path.push(name.to_string());
    let mut refs = Vec::new();
    collect_signal_refs(signal, &mut refs);
    for next in refs {
        check_signal_cycle(&next, signals, path)?;
    }
    path.pop();
    Ok(())
}

/// Loads a pack from JSON text.
pub(super) fn parse_pack(text: &str) -> R<VehiclePack> {
    if text.len() > MAX_PACK_BYTES {
        return Err("pack file is larger than 1 MB".to_string());
    }
    let value: Value = serde_json::from_str(text).map_err(|e| format!("pack JSON: {e}"))?;
    let map = obj(&value, "pack")?;
    deny_unknown(
        map,
        &[
            "format",
            "id",
            "name",
            "seed",
            "protocol",
            "protocols",
            "battery_volts",
            "vin",
            "bus_init",
            "units",
            "signals",
            "events",
        ],
        "pack",
    )?;
    match map.get("format") {
        Some(Value::Number(n)) if n.as_i64() == Some(1) => {}
        Some(_) => return Err("pack: \"format\" must be 1".to_string()),
        None => return Err("pack: missing \"format\"".to_string()),
    }
    let id = string_field(map, "id", "pack")?;
    let mut name = BTreeMap::new();
    if let Some(n) = map.get("name") {
        let nm = obj(n, "pack.name")?;
        for (k, v) in nm {
            let s = v
                .as_str()
                .ok_or_else(|| format!("pack.name.{k}: expected a string"))?;
            name.insert(k.clone(), s.to_string());
        }
    }
    let seed = match map.get("seed") {
        None => None,
        Some(v) => Some(parse_seed(v, "pack")?),
    };
    let mut protocols = Vec::new();
    if let Some(p) = map.get("protocol") {
        protocols.push(parse_protocol_value(p, "pack.protocol")?);
    }
    if let Some(p) = map.get("protocols") {
        let arr = p
            .as_array()
            .ok_or_else(|| "pack.protocols: expected an array".to_string())?;
        for item in arr {
            protocols.push(parse_protocol_value(item, "pack.protocols")?);
        }
    }
    if protocols.is_empty() {
        return Err("pack: missing \"protocol\"".to_string());
    }
    let battery_volts = opt_number(map, "battery_volts", "pack")?.unwrap_or(12.6);
    let vin = match map.get("vin") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => {
            if s.len() != 17 {
                return Err("pack.vin: a VIN has 17 characters".to_string());
            }
            Some(s.clone())
        }
        Some(_) => return Err("pack.vin: expected a string or null".to_string()),
    };
    let bus_init = map
        .get("bus_init")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let mut units = Vec::new();
    let list = map
        .get("units")
        .and_then(|v| v.as_array())
        .ok_or_else(|| "pack: missing \"units\"".to_string())?;
    for (i, item) in list.iter().enumerate() {
        units.push(parse_unit(item, &protocols, i)?);
    }
    let mut signals = BTreeMap::new();
    if let Some(s) = map.get("signals") {
        let sm = obj(s, "pack.signals")?;
        for (key, value) in sm {
            signals.insert(key.clone(), parse_signal(value, &format!("signals.{key}"))?);
        }
    }
    let mut events = Vec::new();
    if let Some(e) = map.get("events") {
        let arr = e
            .as_array()
            .ok_or_else(|| "pack.events: expected an array".to_string())?;
        for (i, item) in arr.iter().enumerate() {
            events.push(parse_event(item, i)?);
        }
    }

    let mut refs = Vec::new();
    for signal in signals.values() {
        collect_signal_refs(signal, &mut refs);
    }
    for unit in &units {
        for reply in unit.mode01.values.values() {
            collect_reply_refs(reply, &mut refs);
        }
        for rule in &unit.requests {
            collect_reply_refs(&rule.reply, &mut refs);
        }
    }
    for name in refs {
        if !signals.contains_key(&name) {
            return Err(format!("unknown signal \"{name}\""));
        }
    }
    for (name, signal) in &signals {
        if let Some(builtin) = builtin_name(signal)
            && !BUILTINS.contains(&builtin)
        {
            return Err(format!("signals.{name}: unknown builtin \"{builtin}\""));
        }
    }
    for name in signals.keys() {
        let mut path = Vec::new();
        check_signal_cycle(name, &signals, &mut path)?;
    }
    for event in &events {
        match &event.action {
            Action::Dtc { unit, .. }
            | Action::Silence { unit, .. }
            | Action::Delay { unit, .. }
                if !units.iter().any(|u| &u.name == unit) =>
            {
                return Err(format!("event names unknown unit \"{unit}\""));
            }
            Action::SetSignal { signal, .. } if !signals.contains_key(signal) => {
                return Err(format!("event names unknown signal \"{signal}\""));
            }
            _ => {}
        }
    }

    Ok(VehiclePack {
        id,
        name,
        seed,
        protocols,
        battery_volts,
        vin,
        bus_init,
        units,
        signals,
        events,
    })
}
