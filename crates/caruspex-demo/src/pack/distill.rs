//! Distill a recorded ELM327 dialogue into a vehicle pack.

use std::collections::{BTreeMap, BTreeSet};

/// One recorded direction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DistillDir {
    Tx,
    Rx,
    Note,
}

#[derive(Clone, Debug)]
pub struct DistillEvent {
    pub t: f64,
    pub dir: DistillDir,
    pub data: Vec<u8>,
}

/// The VIN as a shared pack may carry it: the first 11 characters, which
/// name make, model and year, stay, the last six become 000000, and the
/// check digit at position 9 is calculated again (ISO 3779).
fn anonymize_vin(vin: &str) -> Option<String> {
    let chars: Vec<char> = vin.chars().collect();
    if chars.len() != 17 {
        return None;
    }
    let mut out: Vec<char> = chars[..11].to_vec();
    out.extend(std::iter::repeat_n('0', 6));
    let value = |c: char| -> Option<u32> {
        Some(match c {
            '0'..='9' => c as u32 - '0' as u32,
            'A' | 'J' => 1,
            'B' | 'K' | 'S' => 2,
            'C' | 'L' | 'T' => 3,
            'D' | 'M' | 'U' => 4,
            'E' | 'N' | 'V' => 5,
            'F' | 'W' => 6,
            'G' | 'P' | 'X' => 7,
            'H' | 'Y' => 8,
            'R' | 'Z' => 9,
            _ => return None,
        })
    };
    const WEIGHTS: [u32; 17] = [8, 7, 6, 5, 4, 3, 2, 10, 0, 9, 8, 7, 6, 5, 4, 3, 2];
    let mut sum = 0;
    for (c, w) in out.iter().zip(WEIGHTS) {
        sum += value(*c)? * w;
    }
    let rest = sum % 11;
    out[8] = if rest == 10 {
        'X'
    } else {
        char::from_digit(rest, 10)?
    };
    Some(out.into_iter().collect())
}

/// Options of the distiller.
#[derive(Clone, Copy, Debug, Default)]
pub struct DistillOptions {
    /// Keep the VIN of the recording in the pack. By default the VIN is
    /// anonymized, because packs are meant to be shared: the first 11
    /// characters stay, the last six become 000000, and the check digit
    /// (position 9) is calculated again.
    pub include_vin: bool,
}

fn compact(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>()
        .to_ascii_uppercase()
}

fn hex_only(text: &str) -> bool {
    !text.is_empty() && text.chars().all(|c| c.is_ascii_hexdigit())
}

fn protocol_digit(text: &str) -> Option<String> {
    let digit = text.trim().trim_start_matches(['A', 'a']).chars().next()?;
    if digit.is_ascii_digit() && digit != '0' {
        Some(digit.to_string())
    } else {
        None
    }
}

fn lines_of(text: &str) -> Vec<String> {
    text.split(['\r', '\n'])
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty() && s != ">")
        .collect()
}

fn hex_bytes_of(text: &str) -> Option<Vec<u8>> {
    if !hex_only(text) || !text.len().is_multiple_of(2) {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16))
        .collect::<Result<Vec<u8>, _>>()
        .ok()
}

fn is_legacy(protocol: &str) -> bool {
    matches!(protocol, "1" | "2" | "3" | "4" | "5")
}

fn is_can29(protocol: &str) -> bool {
    matches!(protocol, "7" | "9")
}

/// One printed answer line.
struct AnswerLine {
    source: String,
    /// Some(0) for the first part of a multi-frame answer, Some(n) for a
    /// continuation, None for a single frame.
    sequence: Option<u8>,
    bytes: Vec<u8>,
}

fn parse_answer_line(line: &str, protocol: &str, headers: bool) -> Option<AnswerLine> {
    let upper = line.to_ascii_uppercase();
    if !headers {
        // Multi-frame answers without headers: "014" gives the length, and
        // "0:4902..." the numbered parts.
        if let Some((index, rest)) = upper.split_once(':')
            && index.len() == 1
            && let Ok(seq) = u8::from_str_radix(index, 16)
        {
            return Some(AnswerLine {
                source: String::new(),
                sequence: Some(seq),
                bytes: hex_bytes_of(&compact(rest))?,
            });
        }
        let text = compact(&upper);
        if text.len() == 3 && hex_only(&text) {
            return None;
        }
        return Some(AnswerLine {
            source: String::new(),
            sequence: None,
            bytes: hex_bytes_of(&text)?,
        });
    }
    let text = compact(&upper);
    if is_legacy(protocol) {
        // Three header bytes, data, checksum.
        let bytes = hex_bytes_of(&text)?;
        if bytes.len() < 5 {
            return None;
        }
        let mut data = bytes[3..].to_vec();
        data.pop();
        return Some(AnswerLine {
            source: format!("{:02X}", bytes[2]),
            sequence: None,
            bytes: data,
        });
    }
    let id_len = if is_can29(protocol) { 8 } else { 3 };
    if text.len() <= id_len {
        return None;
    }
    let source = text[..id_len].to_string();
    if !hex_only(&source) {
        return None;
    }
    let frame = hex_bytes_of(&text[id_len..])?;
    let pci = *frame.first()?;
    match pci >> 4 {
        0 => {
            let len = (pci & 0x0F) as usize;
            if len == 0 || frame.len() < 1 + len {
                return None;
            }
            Some(AnswerLine {
                source,
                sequence: None,
                bytes: frame[1..1 + len].to_vec(),
            })
        }
        1 => Some(AnswerLine {
            source,
            sequence: Some(0),
            bytes: frame.get(2..)?.to_vec(),
        }),
        2 => Some(AnswerLine {
            source,
            sequence: Some(pci & 0x0F),
            bytes: frame[1..].to_vec(),
        }),
        _ => None,
    }
}

/// Joins the lines of one response into one payload per sender.
fn payloads(lines: &[String], protocol: &str, headers: bool) -> Vec<(String, Vec<u8>)> {
    let mut out: Vec<(String, Vec<u8>, bool)> = Vec::new();
    for line in lines {
        let Some(parsed) = parse_answer_line(line, protocol, headers) else {
            continue;
        };
        match parsed.sequence {
            Some(n) if n > 0 => {
                if let Some((_, bytes, open)) = out
                    .iter_mut()
                    .rev()
                    .find(|(source, _, _)| *source == parsed.source)
                    && *open
                {
                    bytes.extend(parsed.bytes);
                }
            }
            Some(_) => out.push((parsed.source, parsed.bytes, true)),
            None => out.push((parsed.source, parsed.bytes, false)),
        }
    }
    out.into_iter()
        .map(|(source, bytes, _)| (source, bytes))
        .collect()
}

/// One request and the answer lines that followed it.
struct Exchange {
    command: String,
    header: String,
    headers_on: bool,
    lines: Vec<String>,
}

/// Pairs requests with their answers and follows the header settings.
fn exchanges(events: &[DistillEvent]) -> (Vec<Exchange>, Option<String>) {
    let mut header = String::new();
    let mut headers_on = false;
    let mut protocol = None;
    let mut pending: Option<String> = None;
    let mut out: Vec<Exchange> = Vec::new();
    // The exchange that still receives answer lines, until the next request.
    let mut open: Option<usize> = None;
    for event in events {
        match event.dir {
            DistillDir::Tx => {
                let cmd = compact(&String::from_utf8_lossy(&event.data));
                open = None;
                if cmd.is_empty() {
                    continue;
                }
                pending = Some(cmd);
            }
            DistillDir::Rx => {
                let text = String::from_utf8_lossy(&event.data);
                let Some(cmd) = pending.clone() else {
                    if let Some(index) = open {
                        out[index].lines.extend(lines_of(&text));
                    }
                    continue;
                };
                let mut lines = lines_of(&text);
                if lines.first().is_some_and(|first| compact(first) == cmd) {
                    lines.remove(0);
                    if lines.is_empty() && !text.contains('>') {
                        // Only the echo so far; the answer follows.
                        continue;
                    }
                }
                if let Some(rest) = cmd.strip_prefix("ATSH") {
                    header = rest.to_string();
                }
                if let Some(rest) = cmd.strip_prefix("ATH") {
                    headers_on = rest == "1";
                }
                if cmd == "ATD" || cmd == "ATZ" || cmd == "ATWS" {
                    headers_on = false;
                    header.clear();
                }
                if let Some(rest) = cmd
                    .strip_prefix("ATSP")
                    .or_else(|| cmd.strip_prefix("ATTP"))
                    && let Some(digit) = protocol_digit(rest)
                {
                    protocol = Some(digit);
                }
                pending = None;
                if cmd.starts_with("AT") || cmd.starts_with("ST") {
                    continue;
                }
                out.push(Exchange {
                    command: cmd,
                    header: header.clone(),
                    headers_on,
                    lines,
                });
                open = Some(out.len() - 1);
            }
            DistillDir::Note => {}
        }
    }
    (out, protocol)
}

#[derive(Default)]
struct UnitOut {
    supported: BTreeSet<u8>,
    values: BTreeMap<u8, Vec<Vec<u8>>>,
    requests: Vec<(String, String, String)>,
    vin: Option<String>,
}

fn hex_text(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02X}")).collect()
}

fn number_of(bytes: &[u8]) -> u64 {
    bytes.iter().take(8).fold(0u64, |n, b| (n << 8) | *b as u64)
}

/// Data bytes of a mode 01 PID (SAE J1979), for splitting answers to
/// requests that ask for several PIDs at once.
fn mode01_length(pid: u8) -> Option<usize> {
    Some(match pid {
        0x01 | 0x12 | 0x13 | 0x1D | 0x51 => 4,
        0x04 | 0x05 | 0x06 | 0x07 | 0x08 | 0x09 | 0x0A | 0x0B | 0x0D | 0x0E | 0x0F | 0x11
        | 0x2C | 0x2D | 0x2E | 0x2F | 0x30 | 0x33 | 0x45 | 0x46 | 0x47 | 0x48 | 0x49 | 0x4A
        | 0x4B | 0x4C | 0x5A | 0x5B | 0x5C => 1,
        0x00 | 0x02 | 0x03 | 0x0C | 0x10 | 0x1C | 0x1E | 0x1F | 0x21 | 0x22 | 0x23 | 0x31
        | 0x32 | 0x3C | 0x3D | 0x3E | 0x3F | 0x42 | 0x43 | 0x44 | 0x4D | 0x4E | 0x50 | 0x52
        | 0x53 | 0x54 | 0x59 => 2,
        0x14..=0x1B => 2,
        0x24..=0x2B => 4,
        0x34..=0x3B => 4,
        0xA6 => 4,
        _ => return None,
    })
}

/// Builds a pack JSON from recorded events.
pub fn distill(
    protocol_id: &str,
    events: &[DistillEvent],
    options: DistillOptions,
) -> Result<(String, String), String> {
    let (exchanges, from_commands) = exchanges(events);
    let protocol = from_commands
        .or_else(|| protocol_digit(protocol_id))
        .ok_or_else(|| {
            "the recording does not say which protocol was used (no protocol id and no ATSP)"
                .to_string()
        })?;

    let mut units: BTreeMap<String, UnitOut> = BTreeMap::new();
    let mut seen = 0usize;
    for exchange in &exchanges {
        let cmd = &exchange.command;
        if !hex_only(cmd) {
            continue;
        }
        let mut answers = payloads(&exchange.lines, &protocol, exchange.headers_on);
        if answers.is_empty() {
            continue;
        }
        seen += 1;
        if !exchange.headers_on {
            // Without headers the senders are not printed. Several single
            // frames in one answer come from several units, in a fixed order.
            for (index, (source, _)) in answers.iter_mut().enumerate() {
                *source = format!("#{index}");
            }
        }
        for (source, bytes) in answers {
            if bytes.is_empty() {
                continue;
            }
            let unit = units.entry(source).or_default();
            if cmd.starts_with("01") && cmd.len() >= 4 && cmd.len().is_multiple_of(2) {
                let pids: Vec<u8> = (2..cmd.len())
                    .step_by(2)
                    .filter_map(|i| u8::from_str_radix(&cmd[i..i + 2], 16).ok())
                    .collect();
                // 41, then PID and data for each PID; a unit answers with one
                // 41, and some cars repeat the 41 before every PID.
                if bytes[0] != 0x41 {
                    continue;
                }
                let mut rest = &bytes[1..];
                while !rest.is_empty() {
                    if rest[0] == 0x41 && rest.len() >= 2 && pids.contains(&rest[1]) {
                        rest = &rest[1..];
                    }
                    let pid = rest[0];
                    if !pids.contains(&pid) {
                        break;
                    }
                    rest = &rest[1..];
                    if pid.is_multiple_of(0x20) {
                        if rest.len() < 4 {
                            break;
                        }
                        let mask = u32::from_be_bytes([rest[0], rest[1], rest[2], rest[3]]);
                        for bit in 0..31 {
                            if mask & (1 << (31 - bit)) != 0 {
                                unit.supported.insert(pid.wrapping_add(bit as u8 + 1));
                            }
                        }
                        rest = &rest[4..];
                        continue;
                    }
                    let Some(len) = mode01_length(pid) else {
                        // Unknown length: the rest cannot be split safely.
                        if pids.len() == 1 {
                            unit.values.entry(pid).or_default().push(rest.to_vec());
                            unit.supported.insert(pid);
                        }
                        break;
                    };
                    if rest.len() < len {
                        break;
                    }
                    unit.values
                        .entry(pid)
                        .or_default()
                        .push(rest[..len].to_vec());
                    unit.supported.insert(pid);
                    rest = &rest[len..];
                }
                continue;
            }
            if cmd == "0902" {
                let text: String = bytes
                    .iter()
                    .copied()
                    .filter(|b| b.is_ascii_alphanumeric())
                    .map(|b| b as char)
                    .collect();
                if bytes.first() == Some(&0x49) && text.len() >= 17 {
                    unit.vin = Some(text[text.len() - 17..].to_string());
                }
                continue;
            }
            if !cmd.starts_with("01") {
                unit.requests
                    .push((exchange.header.clone(), cmd.clone(), hex_text(&bytes)));
            }
        }
    }

    let recorded_vin = units.values().find_map(|u| u.vin.clone());
    let vin = match &recorded_vin {
        Some(v) if options.include_vin => Some(v.clone()),
        Some(v) => anonymize_vin(v),
        None => None,
    };

    let mut signals = Vec::new();
    let mut unit_json = Vec::new();
    for (index, (source, unit)) in units.iter().enumerate() {
        let count = index + 1;
        let printed = if source.starts_with('#') {
            ""
        } else {
            source.as_str()
        };
        let (req_h, rsp_h) = unit_headers(&protocol, printed, count);
        let mut supported: Vec<String> =
            unit.supported.iter().map(|p| format!("{p:02X}")).collect();
        supported.insert(0, "00".to_string());
        supported.dedup();
        let supported_json = supported
            .iter()
            .map(|p| format!("\"{p}\""))
            .collect::<Vec<_>>()
            .join(", ");
        let mut value_json = Vec::new();
        for (pid, samples) in &unit.values {
            let reply = if samples.iter().all(|s| s == &samples[0]) || samples[0].len() > 8 {
                format!("{{ \"bytes\": \"{}\" }}", hex_text(&samples[0]))
            } else {
                let name = format!("u{count}_pid_{pid:02X}");
                let encode = match samples[0].len() {
                    1 => "u8",
                    2 => "u16",
                    _ => "u32",
                };
                let values = samples
                    .iter()
                    .map(|s| number_of(s).to_string())
                    .collect::<Vec<_>>()
                    .join(", ");
                signals.push(format!(
                    "    \"{name}\": {{ \"sequence\": [{values}], \"repeat\": false }}"
                ));
                format!("{{ \"signal\": \"{name}\", \"encode\": \"{encode}\" }}")
            };
            value_json.push(format!("          \"{pid:02X}\": {reply}"));
        }
        let mut request_json = Vec::new();
        let mut done = BTreeSet::new();
        for (hdr, req, _) in &unit.requests {
            if !done.insert(format!("{hdr}:{req}")) {
                continue;
            }
            let replies: Vec<&String> = unit
                .requests
                .iter()
                .filter(|(h, r, _)| h == hdr && r == req)
                .map(|(_, _, reply)| reply)
                .collect();
            let body = if replies.iter().all(|r| *r == replies[0]) {
                format!("{{ \"bytes\": \"{}\" }}", replies[0])
            } else {
                let items = replies
                    .iter()
                    .map(|r| format!("{{ \"bytes\": \"{r}\" }}"))
                    .collect::<Vec<_>>()
                    .join(", ");
                format!("{{ \"sequence\": [{items}], \"repeat\": false }}")
            };
            if hdr.is_empty() {
                request_json.push(format!(
                    "        {{ \"request\": \"{req}\", \"reply\": {body} }}"
                ));
            } else {
                request_json.push(format!(
                    "        {{ \"request\": \"{req}\", \"header\": \"{hdr}\", \"reply\": {body} }}"
                ));
            }
        }
        let mut text = format!(
            "    {{\n      \"name\": \"ECU{count}\",\n      \"request_header\": \"{req_h}\",\n      \"response_header\": \"{rsp_h}\",\n      \"functional\": true,\n      \"mode01\": {{\n        \"supported\": [{supported_json}],\n        \"values\": {{{nl}{values}{nl}        }}\n      }}",
            nl = if value_json.is_empty() { "" } else { "\n" },
            values = value_json.join(",\n"),
        );
        if !request_json.is_empty() {
            text.push_str(&format!(
                ",\n      \"requests\": [\n{}\n      ]",
                request_json.join(",\n")
            ));
        }
        text.push_str("\n    }");
        unit_json.push(text);
    }
    if unit_json.is_empty() {
        return Err("the recording contains no answered OBD request".to_string());
    }
    let signals_json = if signals.is_empty() {
        String::new()
    } else {
        format!(",\n  \"signals\": {{\n{}\n  }}", signals.join(",\n"))
    };
    let vin_json = match &vin {
        Some(v) => format!("\"{v}\""),
        None => "null".to_string(),
    };
    let json = format!(
        "{{\n  \"format\": 1,\n  \"id\": \"from-recording\",\n  \"name\": {{ \"en\": \"From recording\" }},\n  \"protocol\": \"{protocol}\",\n  \"vin\": {vin_json},\n  \"units\": [\n{}\n  ]{signals_json}\n}}\n",
        unit_json.join(",\n")
    );
    let values: usize = units.values().map(|u| u.values.len()).sum();
    let requests: usize = units.values().map(|u| u.requests.len()).sum();
    let summary = format!(
        "protocol {protocol}, vin {}, {values} mode 01 values, {requests} other requests, {seen} answers seen",
        match (&recorded_vin, &vin) {
            (None, _) => "none",
            (Some(_), Some(_)) if options.include_vin => "present",
            (Some(_), Some(_)) => "anonymized",
            (Some(_), None) => "left out (not 17 characters)",
        }
    );
    super::VehiclePack::from_json(&json)
        .map_err(|e| format!("distilled pack does not load: {e}"))?;
    Ok((json, summary))
}

fn unit_headers(protocol: &str, source: &str, count: usize) -> (String, String) {
    if is_legacy(protocol) {
        let functional = match protocol {
            "1" => "616AF1",
            "2" | "3" => "686AF1",
            _ => "C133F1",
        };
        let responder = if source.len() == 2 {
            source.to_string()
        } else {
            format!("{:02X}", 0x0F + count)
        };
        let prefix = if protocol == "1" {
            "416B"
        } else if matches!(protocol, "4" | "5") {
            "83F1"
        } else {
            "486B"
        };
        (functional.to_string(), format!("{prefix}{responder}"))
    } else if is_can29(protocol) {
        let rsp = if source.len() == 8 {
            source.to_string()
        } else {
            "18DAF110".to_string()
        };
        let req = if rsp.starts_with("18DAF1") {
            format!("18DA{}F1", &rsp[6..8])
        } else {
            "18DB33F1".to_string()
        };
        (req, rsp)
    } else {
        let rsp = if source.len() == 3 {
            source.to_string()
        } else {
            format!("7E{}", 7 + count)
        };
        let req = u16::from_str_radix(&rsp, 16)
            .map(|id| format!("{:03X}", id.wrapping_sub(8) & 0x7FF))
            .unwrap_or_else(|_| "7DF".to_string());
        (req, rsp)
    }
}
