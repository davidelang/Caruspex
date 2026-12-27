//! Vehicle packs behind the simulated adapter.

use super::*;
use crate::pack::{BusReply, PackRuntime, Protocol, Source, j1850_crc, kline_checksum};

impl Impl {
    pub(super) fn pack_active(&self) -> bool {
        self.pack.is_some()
    }

    fn pack_protocol(&self) -> Protocol {
        if let Some(runtime) = &self.pack
            && let Some(opened) = runtime.opened_protocol
        {
            return opened;
        }
        if let Some(runtime) = &self.pack {
            if let Some(p) = Protocol::from_number(self.protocol)
                && runtime.pack.protocols.contains(&p)
            {
                return p;
            }
            return runtime.pack.protocol();
        }
        Protocol::Can11_500
    }

    pub(super) fn pack_shown_protocol(&self) -> i32 {
        if self.active {
            self.pack_protocol().number()
        } else {
            self.protocol
        }
    }

    pub(crate) fn pack_lost(&mut self) -> bool {
        let t = self.now();
        if let Some(runtime) = &mut self.pack {
            return runtime.lost(t);
        }
        false
    }

    pub(super) fn pack_set_header(&mut self, digits: &str) -> bool {
        if self.pack.is_none() {
            return false;
        }
        let protocol = self.pack_protocol();
        let ok = if protocol.is_can11() {
            digits.len() == 3 || digits.len() == 6
        } else if protocol.is_can29() {
            digits.len() == 8
        } else {
            digits.len() == 6
        };
        if !ok {
            // Keep the previous header; the command itself is still accepted
            // the way the adapter accepts it.
            return true;
        }
        let padded = if digits.len() % 2 == 1 {
            format!("0{digits}")
        } else {
            digits.to_string()
        };
        let mut bytes = Vec::new();
        let chars: Vec<char> = padded.chars().collect();
        let mut i = 0;
        while i + 1 < chars.len() {
            let hi = hex_value(chars[i]);
            let lo = hex_value(chars[i + 1]);
            bytes.push((hi * 16 + lo) as u8);
            i += 2;
        }
        if protocol.is_can11() && digits.len() == 6 && bytes.len() == 3 {
            let value = ((bytes[1] as u16) << 8) | bytes[2] as u16;
            let value = value & 0x7FF;
            bytes = vec![(value >> 8) as u8, value as u8];
        }
        if protocol.is_can11() && bytes.len() == 2 {
            let value = (((bytes[0] as u16) << 8) | bytes[1] as u16) & 0x7FF;
            bytes = vec![(value >> 8) as u8, value as u8];
        }
        self.pack_header = bytes;
        self.pack_header_set = true;
        true
    }

    fn pack_request_header(&self, protocol: Protocol) -> Vec<u8> {
        if self.pack_header_set {
            return self.pack_header.clone();
        }
        if protocol.is_can11() {
            return vec![0x07, 0xDF];
        }
        protocol.functional_header()
    }

    fn failure_for(protocol: i32) -> Response {
        match protocol {
            3 | 4 => Response::new(&["BUS INIT: ...ERROR"], 300.0),
            5 => Response::new(&["BUS INIT: ERROR"], 200.0),
            8 | 9 | 11 | 12 => Response::new(&["CAN ERROR"], 150.0),
            _ => Response::new(&["NO DATA"], 120.0),
        }
    }

    pub(super) fn pack_obd_request(&mut self, hex: &str) -> Response {
        let mut hex = hex.to_string();
        let mut response = Response::empty();
        let mut count_hint = 0;
        if hex.len() % 2 == 1 {
            if !self.supports(V13) {
                return self.unknown();
            }
            count_hint = hex_value(hex.chars().last().unwrap_or('0'));
            if count_hint == 0 {
                return self.unknown();
            }
            hex.pop();
        }
        let mut data: Bytes = Vec::new();
        let digits: Vec<char> = hex.chars().collect();
        let mut i = 0;
        while i + 1 < digits.len() {
            data.push((hex_value(digits[i]) * 16 + hex_value(digits[i + 1])) as u8);
            i += 2;
        }

        let protocols = self
            .pack
            .as_ref()
            .map(|r| r.pack.protocols.clone())
            .unwrap_or_default();
        if !self.active {
            if self.auto_search {
                response.lines.push("SEARCHING...".to_string());
                response.delay_ms += 80.0;
                if let Some(runtime) = &mut self.pack {
                    runtime.opened_protocol = Some(protocols[0]);
                }
                self.active = true;
            } else if let Some(wanted) = Protocol::from_number(self.protocol)
                && protocols.contains(&wanted)
            {
                if let Some(runtime) = &mut self.pack {
                    runtime.opened_protocol = Some(wanted);
                }
                self.active = true;
            } else {
                return Self::failure_for(self.protocol);
            }
        }

        let protocol = self.pack_protocol();
        if protocol.is_can11() && self.auto_format && !data.is_empty() {
            // Requests are sent without PCI when auto formatting is on.
        }
        if !self.auto_format && protocol.is_can11() || !self.auto_format && protocol.is_can29() {
            let length = data.first().map_or(0, |&b| b as usize);
            if !(1..=7).contains(&length) || length + 1 > data.len() {
                return Response::new(&["?"], 2.0);
            }
            data = data[1..1 + length].to_vec();
        }
        if data.is_empty() {
            return Response::new(&["?"], 2.0);
        }

        let header = self.pack_request_header(protocol);
        let t = self.now();
        let replies = if let Some(runtime) = &mut self.pack {
            runtime.request(protocol, &header, &data, t)
        } else {
            Vec::new()
        };
        let raw_pending = if let Some(runtime) = &mut self.pack {
            std::mem::take(&mut runtime.pending_raw)
        } else {
            Vec::new()
        };
        let had_raw = !raw_pending.is_empty();
        response.lines.extend(raw_pending);

        let bus_init = self.pack.as_ref().is_some_and(|r| r.pack.bus_init);
        let already = self.pack.as_ref().is_some_and(|r| r.bus_init_sent);
        if protocol.is_kline() && bus_init && self.headers && !already {
            response.lines.push("BUS INIT: OK".to_string());
            if let Some(runtime) = &mut self.pack {
                runtime.bus_init_sent = true;
            }
        }

        if replies.is_empty() {
            // SEARCHING... may already be in the lines; the request still
            // ends with NO DATA when no unit answers it.
            if !had_raw {
                response.lines.push("NO DATA".to_string());
            }
            response.delay_ms += 40.0;
            return response;
        }

        for (index, reply) in replies.iter().enumerate() {
            if count_hint > 0 && index >= count_hint as usize {
                break;
            }
            self.format_pack_reply(protocol, reply, &mut response.lines);
            response.delay_ms += reply.delay_ms;
        }
        response.delay_ms += 8.0;
        response
    }

    fn format_pack_reply(&self, protocol: Protocol, reply: &BusReply, lines: &mut Vec<String>) {
        if let Some(raw) = &reply.raw_lines {
            lines.extend(raw.iter().cloned());
            return;
        }
        let gap = if self.spaces { " " } else { "" };
        match &reply.source {
            Source::Legacy(header) => {
                let mut frame = header.to_vec();
                // ISO 9141-2 and KWP2000 with physical or functional
                // addressing (first byte 0x8X or 0xCX) carry the number of
                // data bytes in the low six bits of the first header byte.
                if protocol.is_kline() && matches!(header[0] & 0xC0, 0x80 | 0xC0) {
                    frame[0] = (header[0] & 0xC0) | (reply.payload.len() as u8 & 0x3F);
                }
                frame.extend_from_slice(&reply.payload);
                let check = if protocol.is_j1850() {
                    j1850_crc(&frame)
                } else {
                    kline_checksum(&frame)
                };
                frame.push(check);
                let mut line = if self.headers {
                    self.byte_text(&frame)
                } else {
                    self.byte_text(&reply.payload)
                };
                if reply.collision == Some(crate::pack::Collision::DataError) {
                    line.push_str(" <DATA ERROR");
                }
                lines.push(line.trim_end().to_string());
                if reply.collision == Some(crate::pack::Collision::Duplicate)
                    && let Some(last) = lines.last().cloned()
                {
                    lines.push(last);
                }
                if reply.collision == Some(crate::pack::Collision::Garbled)
                    && let Some(last) = lines.last_mut()
                {
                    garble(last);
                }
            }
            Source::Can11(id) => {
                let formatted = Reply {
                    id: *id as i32,
                    payload: reply.payload.clone(),
                };
                let before = lines.len();
                self.format_reply(&formatted, lines);
                if lines.len() > before {
                    mark_collision(reply.collision, lines, before);
                }
            }
            Source::Can29(id) => {
                let frames = iso_tp_frames(&reply.payload);
                let before = lines.len();
                if self.headers || !self.auto_format {
                    let prefix = if self.headers {
                        format!("{id:08X}{gap}")
                    } else {
                        String::new()
                    };
                    for frame in &frames {
                        lines.push(prefix.clone() + &self.byte_text(frame));
                    }
                } else if frames.len() == 1 {
                    lines.push(self.byte_text(&reply.payload));
                } else {
                    let formatted = Reply {
                        id: 0,
                        payload: reply.payload.clone(),
                    };
                    self.format_reply(&formatted, lines);
                }
                if lines.len() > before {
                    mark_collision(reply.collision, lines, before);
                }
            }
        }
    }

    pub(super) fn pack_battery(&self) -> Option<f64> {
        self.pack.as_ref().map(|r| r.pack.battery_volts)
    }
}

/// Marks the lines of one CAN answer as a collision of the given kind.
fn mark_collision(
    collision: Option<crate::pack::Collision>,
    lines: &mut Vec<String>,
    before: usize,
) {
    match collision {
        Some(crate::pack::Collision::DataError) => {
            if let Some(last) = lines.last_mut() {
                last.push_str(" <DATA ERROR");
            }
        }
        Some(crate::pack::Collision::Duplicate) => {
            let copy = lines[before..].to_vec();
            lines.extend(copy);
        }
        Some(crate::pack::Collision::Garbled) => {
            for line in &mut lines[before..] {
                garble(line);
            }
        }
        None => {}
    }
}

/// A garbled answer: every second hex digit could not be read and is
/// printed as "?".
fn garble(line: &mut String) {
    let mut seen = 0;
    *line = line
        .chars()
        .map(|c| {
            if c.is_ascii_hexdigit() {
                seen += 1;
                if seen % 2 == 0 { '?' } else { c }
            } else {
                c
            }
        })
        .collect();
}

pub(super) fn new_runtime(
    pack: std::sync::Arc<crate::pack::VehiclePack>,
    seed: u64,
    engine_start: f64,
) -> PackRuntime {
    PackRuntime::new(pack, seed, engine_start)
}
