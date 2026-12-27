//! Vehicle packs behind the simulated ELM327.

use std::sync::Arc;

use caruspex_demo::pack::{VehiclePack, builtin, builtin_packs, j1850_crc};
use caruspex_demo::{DemoClock, DemoOptions, DemoSeed, DemoTransport};
use caruspex_link::Transport;
use caruspex_link::elm327::{HeaderFormat, split_messages};

struct Rig {
    clock: DemoClock,
    demo: DemoTransport,
}

impl Rig {
    fn pack(id: &str, seed: Option<DemoSeed>) -> Rig {
        let clock = DemoClock::new(0.0);
        let mut options = DemoOptions::with_clock(&clock);
        options.pack = Some(builtin(id).unwrap_or_else(|| panic!("missing pack {id}")));
        options.seed = seed;
        let mut demo = DemoTransport::new(options);
        demo.flush_input();
        Rig { clock, demo }
    }

    fn json(text: &str) -> Rig {
        let clock = DemoClock::new(0.0);
        let mut options = DemoOptions::with_clock(&clock);
        options.pack = Some(Arc::new(VehiclePack::from_json(text).expect("pack")));
        let mut demo = DemoTransport::new(options);
        demo.flush_input();
        Rig { clock, demo }
    }

    fn ask(&mut self, command: &str) -> String {
        self.demo.write(format!("{command}\r").as_bytes());
        let mut out = Vec::new();
        for _ in 0..40 {
            if out.contains(&b'>') {
                break;
            }
            out.extend(self.demo.read(50));
        }
        String::from_utf8(out).unwrap()
    }
}

#[test]
fn builtin_packs_load() {
    assert!(builtin_packs().len() >= 8);
    for pack in builtin_packs() {
        VehiclePack::from_json(pack.json).unwrap_or_else(|e| panic!("{}: {e}", pack.id));
    }
}

#[test]
fn loader_rejects_unknown_fields_and_bad_headers() {
    let err = VehiclePack::from_json(
        "{\"format\":1,\"id\":\"x\",\"protocol\":\"6\",\"units\":[],\"nope\":1}",
    )
    .unwrap_err();
    assert!(err.contains("unknown field"), "{err}");
    let err = VehiclePack::from_json(
        "{\"format\":1,\"id\":\"x\",\"protocol\":\"1\",\"units\":[{\"name\":\"a\",\"request_header\":\"7E0\",\"response_header\":\"7E8\"}]}",
    )
    .unwrap_err();
    assert!(err.contains("wrong length"), "{err}");
    let err =
        VehiclePack::from_json("{\"format\":1,\"id\":\"x\",\"protocol\":\"42\",\"units\":[]}")
            .unwrap_err();
    assert!(err.contains("unknown protocol"), "{err}");
}

#[test]
fn default_demo_still_reports_protocol_6() {
    let clock = DemoClock::new(10.0);
    let mut demo = DemoTransport::new(DemoOptions::with_clock(&clock));
    demo.flush_input();
    demo.write(b"ATE0\r");
    let _ = demo.read(50);
    demo.write(b"ATSP6\r");
    let _ = demo.read(50);
    demo.write(b"0100\r");
    let mut out = Vec::new();
    for _ in 0..20 {
        if out.contains(&b'>') {
            break;
        }
        out.extend(demo.read(50));
    }
    let text = String::from_utf8(out).unwrap();
    assert!(text.contains("41 00"), "{text}");
    demo.write(b"ATDPN\r");
    let mut out = Vec::new();
    for _ in 0..20 {
        if out.contains(&b'>') {
            break;
        }
        out.extend(demo.read(50));
    }
    let text = String::from_utf8(out).unwrap();
    assert!(text.contains('6'), "{text}");
    assert!(demo.resolved_seed().is_none());
}

#[test]
fn pwm_pack_connects_without_vin_and_answers_mode22_on_its_header() {
    let mut rig = Rig::pack("j1850-pwm-no-vin", Some(DemoSeed::Fixed(42)));
    rig.ask("ATE0");
    rig.ask("ATL0");
    rig.ask("ATH1");
    rig.ask("ATSP1");
    let answer = rig.ask("0100");
    assert!(
        answer.contains("41 00") || answer.contains("4100"),
        "{answer}"
    );
    let dpn = rig.ask("ATDPN");
    assert!(dpn.contains('1'), "{dpn}");
    let dp = rig.ask("ATDP");
    assert!(dp.contains("J1850 PWM"), "{dp}");
    let vin = rig.ask("0902");
    assert!(vin.contains("NO DATA"), "{vin}");
    let fuel = rig.ask("012F");
    assert!(fuel.contains("NO DATA"), "{fuel}");

    rig.ask("ATSH C410F1");
    let mode22 = rig.ask("2216C1");
    assert!(
        mode22.contains("62 16 C1") || mode22.contains("6216C1"),
        "{mode22}"
    );

    rig.ask("ATSH 616AF1");
    let missing = rig.ask("2216C1");
    assert!(missing.contains("NO DATA"), "{missing}");
}

#[test]
fn wrong_protocol_fails_like_the_adapter() {
    let mut rig = Rig::pack("j1850-pwm-no-vin", None);
    rig.ask("ATE0");
    rig.ask("ATSP6");
    let answer = rig.ask("0100");
    assert!(answer.contains("NO DATA"), "{answer}");

    let mut rig = Rig::pack("kwp-fast", None);
    rig.ask("ATE0");
    rig.ask("ATSP3");
    let answer = rig.ask("0100");
    assert!(answer.contains("BUS INIT"), "{answer}");
}

#[test]
fn legacy_lines_decode_with_split_messages() {
    let mut rig = Rig::pack("j1850-pwm-no-vin", Some(DemoSeed::Fixed(1)));
    rig.ask("ATE0");
    rig.ask("ATS0");
    rig.ask("ATH1");
    rig.ask("ATSP1");
    let answer = rig.ask("010C");
    let lines: Vec<String> = answer
        .split('\r')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty() && s != ">")
        .collect();
    let msgs = split_messages(&lines, HeaderFormat::J1850);
    assert!(!msgs.is_empty(), "{answer}");
    assert_eq!(msgs[0].source, "10");
    assert_eq!(msgs[0].bytes[0], 0x41);
    assert_eq!(msgs[0].bytes[1], 0x0C);

    let mut rig = Rig::pack("kwp-fast", None);
    rig.ask("ATE0");
    rig.ask("ATS0");
    rig.ask("ATH1");
    rig.ask("ATSP5");
    let answer = rig.ask("010C");
    assert!(answer.contains("BUS INIT: OK"), "{answer}");
    let lines: Vec<String> = answer
        .split('\r')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty() && s != ">" && !s.starts_with("BUS INIT"))
        .collect();
    let msgs = split_messages(&lines, HeaderFormat::KLine);
    assert!(!msgs.is_empty(), "{answer}");
    assert_eq!(msgs[0].bytes[0], 0x41);
}

#[test]
fn can29_replies_carry_eight_digit_ids() {
    let mut rig = Rig::pack("can29", None);
    rig.ask("ATE0");
    rig.ask("ATH1");
    rig.ask("ATSP7");
    rig.ask("ATSH 18DA10F1");
    let answer = rig.ask("0100");
    assert!(answer.contains("18DAF110"), "{answer}");
    let dpn = rig.ask("ATDPN");
    assert!(dpn.contains('7'), "{dpn}");
}

#[test]
fn multi_unit_functional_request_answers_twice() {
    let mut rig = Rig::pack("multi-ecu-legacy", None);
    rig.ask("ATE0");
    rig.ask("ATH1");
    rig.ask("ATSP2");
    let answer = rig.ask("010D");
    let lines: Vec<&str> = answer.split('\r').filter(|l| l.contains("41")).collect();
    assert!(lines.len() >= 2, "{answer}");
    assert!(answer.contains("DATA ERROR"), "{answer}");
}

#[test]
fn disconnect_event_uses_the_demo_clock() {
    let mut rig = Rig::pack("refuel-and-disconnect", Some(DemoSeed::Fixed(7)));
    rig.ask("ATE0");
    rig.ask("ATSP6");
    rig.ask("0100");
    assert!(!rig.demo.lost());
    rig.clock.set(301.0);
    rig.ask("0100");
    assert!(rig.demo.lost());
    rig.clock.set(307.0);
    assert!(!rig.demo.lost());
}

#[test]
fn same_seed_repeats_and_crc_check_value() {
    assert_eq!(j1850_crc(b"123456789"), 0x4B);
    let mut a = Rig::pack("j1850-pwm-no-vin", Some(DemoSeed::Fixed(99)));
    let mut b = Rig::pack("j1850-pwm-no-vin", Some(DemoSeed::Fixed(99)));
    assert_eq!(a.demo.resolved_seed(), Some(99));
    assert_eq!(a.demo.resolved_seed(), b.demo.resolved_seed());
    a.ask("ATE0");
    b.ask("ATE0");
    a.ask("ATSP1");
    b.ask("ATSP1");
    a.ask("ATSH C410F1");
    b.ask("ATSH C410F1");
    assert_eq!(a.ask("2216C1"), b.ask("2216C1"));
}

#[test]
fn inline_pack_step_changes_a_value() {
    let text = r#"{
      "format": 1,
      "id": "step",
      "protocol": "6",
      "vin": null,
      "units": [{
        "name": "ECM",
        "request_header": "7E0",
        "response_header": "7E8",
        "functional": true,
        "mode01": {
          "supported": ["00", "2F"],
          "values": { "2F": { "signal": "fuel", "encode": "u8" } }
        }
      }],
      "signals": {
        "fuel": { "const": 10, "then": [ { "steps": [ { "at_s": 5, "value": 90 } ] } ] }
      }
    }"#;
    let mut rig = Rig::json(text);
    rig.ask("ATE0");
    rig.ask("ATSP6");
    let before = rig.ask("012F");
    assert!(before.contains("0A"), "{before}");
    rig.clock.set(6.0);
    let after = rig.ask("012F");
    assert!(after.contains("5A"), "{after}");
}

#[test]
fn distiller_writes_a_loadable_pack() {
    use caruspex_demo::pack::{DistillDir, DistillEvent, DistillOptions, distill};
    let events = vec![
        DistillEvent {
            t: 0.0,
            dir: DistillDir::Tx,
            data: b"ATSP1\r".to_vec(),
        },
        DistillEvent {
            t: 0.1,
            dir: DistillDir::Rx,
            data: b"OK\r".to_vec(),
        },
        DistillEvent {
            t: 0.2,
            dir: DistillDir::Tx,
            data: b"0100\r".to_vec(),
        },
        DistillEvent {
            t: 0.3,
            dir: DistillDir::Rx,
            data: b"41 00 BE 1F A8 13\r".to_vec(),
        },
        DistillEvent {
            t: 0.4,
            dir: DistillDir::Tx,
            data: b"0902\r".to_vec(),
        },
        DistillEvent {
            t: 0.5,
            dir: DistillDir::Rx,
            data: b"NO DATA\r".to_vec(),
        },
        DistillEvent {
            t: 0.6,
            dir: DistillDir::Tx,
            data: b"010C\r".to_vec(),
        },
        DistillEvent {
            t: 0.7,
            dir: DistillDir::Rx,
            data: b"41 0C 0F A0\r".to_vec(),
        },
    ];
    let (json, summary) = distill("1", &events, DistillOptions::default()).expect("distill");
    let pack = VehiclePack::from_json(&json).expect("load distilled");
    assert_eq!(pack.protocol().number(), 1);
    assert!(pack.vin.is_none());
    assert!(summary.contains("protocol 1"), "{summary}");
}

/// Parity with the cars of tools/mock_elm327.py: the mock and the pack get
/// the same commands, and the answers are compared as printed.
mod mock_parity {
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::path::PathBuf;
    use std::process::{Child, Command, Stdio};
    use std::time::{Duration, Instant};

    use caruspex_demo::{DemoClock, DemoOptions, DemoTransport};
    use caruspex_link::Transport;

    struct Mock {
        child: Child,
        stream: TcpStream,
    }

    impl Mock {
        fn start(can: bool) -> Mock {
            let port = TcpListener::bind("127.0.0.1:0")
                .expect("free port")
                .local_addr()
                .expect("port")
                .port();
            let script: PathBuf = [
                env!("CARGO_MANIFEST_DIR"),
                "..",
                "..",
                "tools",
                "mock_elm327.py",
            ]
            .iter()
            .collect();
            let mut command = Command::new("python3");
            command
                .arg(&script)
                .arg("--port")
                .arg(port.to_string())
                .stdout(Stdio::null());
            if can {
                command.arg("--can");
            }
            let child = command
                .spawn()
                .expect("python3 starts tools/mock_elm327.py");
            let deadline = Instant::now() + Duration::from_secs(20);
            let stream = loop {
                match TcpStream::connect(("127.0.0.1", port)) {
                    Ok(stream) => break stream,
                    Err(error) => {
                        assert!(
                            Instant::now() < deadline,
                            "mock_elm327.py did not start: {error}"
                        );
                        std::thread::sleep(Duration::from_millis(50));
                    }
                }
            };
            stream
                .set_read_timeout(Some(Duration::from_secs(60)))
                .expect("timeout");
            let mut mock = Mock { child, stream };
            mock.read_reply();
            mock
        }

        fn read_reply(&mut self) -> String {
            let mut out = Vec::new();
            let mut byte = [0u8; 1];
            while !out.ends_with(b">") {
                let n = match self.stream.read(&mut byte) {
                    // A read timeout ends as WouldBlock on some systems.
                    Err(error)
                        if matches!(
                            error.kind(),
                            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                        ) =>
                    {
                        panic!("mock_elm327.py gave no prompt within the read timeout")
                    }
                    other => other.expect("mock reply"),
                };
                assert!(n > 0, "mock closed the connection");
                out.push(byte[0]);
            }
            String::from_utf8(out).expect("ascii")
        }

        fn ask(&mut self, command: &str) -> String {
            self.stream
                .write_all(format!("{command}\r").as_bytes())
                .expect("send");
            self.read_reply()
        }
    }

    impl Drop for Mock {
        fn drop(&mut self) {
            if let Err(error) = self.child.kill() {
                eprintln!("stopping mock_elm327.py: {error}");
            }
            if let Err(error) = self.child.wait() {
                eprintln!("waiting for mock_elm327.py: {error}");
            }
        }
    }

    struct Pack {
        demo: DemoTransport,
        _clock: DemoClock,
    }

    impl Pack {
        fn start(id: &str) -> Pack {
            let clock = DemoClock::new(0.0);
            let mut options = DemoOptions::with_clock(&clock);
            options.pack = Some(caruspex_demo::builtin(id).expect("built-in pack"));
            let mut demo = DemoTransport::new(options);
            demo.flush_input();
            Pack {
                demo,
                _clock: clock,
            }
        }

        fn ask(&mut self, command: &str) -> String {
            self.demo.write(format!("{command}\r").as_bytes());
            let mut out = Vec::new();
            for _ in 0..40 {
                if out.contains(&b'>') {
                    break;
                }
                out.extend(self.demo.read(50));
            }
            String::from_utf8(out).expect("ascii")
        }
    }

    /// Answer lines without echo, prompt, SEARCHING and spaces.
    fn lines(reply: &str, command: &str) -> Vec<String> {
        reply
            .split('\r')
            .map(|line| line.replace(' ', "").trim().to_string())
            .filter(|line| {
                !line.is_empty() && line != ">" && line != command && line != "SEARCHING..."
            })
            .collect()
    }

    /// CAN frames with headers are padded to eight bytes; mock_elm327.py pads
    /// with CC, the demo adapter with AA. The padding is not part of the
    /// answer, so both are written as 00 before comparing. Continuation
    /// frames do not say how much padding they have, so only single frames
    /// and the last frame of a multi-frame answer (followed by no further
    /// frame of the same sender) are unpadded; full frames have no padding.
    fn unpad(lines: Vec<String>, can: bool, headers: bool) -> Vec<String> {
        if !can || !headers {
            return lines;
        }
        let parsed: Vec<Option<(String, Vec<String>)>> = lines
            .iter()
            .map(|line| {
                if line.len() != 3 + 16 {
                    return None;
                }
                let (head, frame) = line.split_at(3);
                let bytes = (0..8)
                    .map(|i| frame[2 * i..2 * i + 2].to_string())
                    .collect();
                Some((head.to_string(), bytes))
            })
            .collect();
        let mut out = Vec::new();
        for (i, item) in parsed.iter().enumerate() {
            let Some((head, bytes)) = item else {
                out.push(lines[i].clone());
                continue;
            };
            let pci = u8::from_str_radix(&bytes[0], 16).expect("PCI");
            let next_continues = parsed.get(i + 1).is_some_and(|next| {
                next.as_ref().is_some_and(|(next_head, next_bytes)| {
                    next_head == head
                        && u8::from_str_radix(&next_bytes[0], 16).is_ok_and(|p| p >> 4 == 2)
                })
            });
            let used = match pci >> 4 {
                0 => Some(1 + (pci & 0x0F) as usize),
                2 if !next_continues => None,
                _ => Some(8),
            };
            let mut bytes = bytes.clone();
            match used {
                Some(used) => {
                    for b in bytes.iter_mut().skip(used) {
                        if b == "CC" || b == "AA" {
                            *b = "00".to_string();
                        }
                    }
                }
                None => {
                    // Last continuation frame: trailing padding bytes.
                    for b in bytes.iter_mut().skip(1).rev() {
                        if b == "CC" || b == "AA" {
                            *b = "00".to_string();
                        } else {
                            break;
                        }
                    }
                }
            }
            out.push(format!("{head}{}", bytes.concat()));
        }
        out
    }

    const SETUP: [&str; 5] = ["ATE0", "ATL0", "ATS0", "ATH0", "ATSP0"];

    fn compare(can: bool, pack_id: &str, commands: &[&str]) -> Vec<String> {
        let mut mock = Mock::start(can);
        let mut pack = Pack::start(pack_id);
        for c in SETUP {
            mock.ask(c);
            pack.ask(c);
        }
        let mut differences = Vec::new();
        let mut headers = false;
        for c in commands {
            if *c == "ATH1" {
                headers = true;
            } else if *c == "ATH0" || *c == "ATD" || *c == "ATZ" {
                headers = false;
            }
            let a = unpad(lines(&mock.ask(c), c), can, headers);
            let b = unpad(lines(&pack.ask(c), c), can, headers);
            if *c == "ATDPN" {
                // The demo adapter marks automatic protocol search with a
                // leading A, as ELM327 v1.0 and later do; mock_elm327.py
                // prints the protocol number only.
                let a: Vec<String> = a
                    .iter()
                    .map(|l| l.trim_start_matches('A').to_string())
                    .collect();
                let b: Vec<String> = b
                    .iter()
                    .map(|l| l.trim_start_matches('A').to_string())
                    .collect();
                if a != b {
                    differences.push(format!("{c}: mock {a:?}, pack {b:?}"));
                }
                continue;
            }
            if *c == "ATDP" {
                // Same protocol, different wording: mock_elm327.py prints
                // "ISO 14230-4 KWP FAST" and no "AUTO, " prefix.
                let strip = |l: &String| l.trim_start_matches("AUTO,").replace(['(', ')'], "");
                let a: Vec<String> = a.iter().map(strip).collect();
                let b: Vec<String> = b.iter().map(strip).collect();
                if a != b {
                    differences.push(format!("{c}: mock {a:?}, pack {b:?}"));
                }
                continue;
            }
            if a != b {
                differences.push(format!("{c}: mock {a:?}, pack {b:?}"));
            }
        }
        differences
    }

    const COMMON: [&str; 24] = [
        "0100", "ATDPN", "ATDP", "0120", "0140", "0160", "0101", "0103", "0104", "010C", "010D",
        "012F", "01A6", "0108", "03", "07", "0A", "0900", "0902", "0904", "0906", "090A", "0202",
        "020C",
    ];

    #[test]
    fn mock_can11_pack_answers_like_mock_elm327() {
        let mut commands: Vec<&str> = COMMON.to_vec();
        commands.extend([
            "0600", "0601", "0621", "06A1", "0270", "027F", "0908", "ATH1", "0100", "010C", "03",
            "0902", "0904", "090A", "0101", "04", "03", "0101", "07",
        ]);
        let differences = compare(true, "mock-can11", &commands);
        assert!(differences.is_empty(), "{}", differences.join("\n"));
    }

    #[test]
    fn wrong_protocol_gets_no_answer_on_mock_can11_and_its_pack() {
        // mock_elm327.py answers NO DATA on a protocol the car does not
        // speak; the demo adapter answers BUS INIT: ERROR for KWP fast, as
        // an ELM327 does when the bus init fails. Both refuse the request.
        let mut mock = Mock::start(true);
        let mut pack = Pack::start("mock-can11");
        for c in SETUP {
            mock.ask(c);
            pack.ask(c);
        }
        mock.ask("0100");
        pack.ask("0100");
        mock.ask("ATSP5");
        pack.ask("ATSP5");
        assert_eq!(lines(&mock.ask("0100"), "0100"), ["NODATA"]);
        assert_eq!(lines(&pack.ask("0100"), "0100"), ["BUSINIT:ERROR"]);
    }

    #[test]
    fn mock_kwp_a2_pack_answers_like_mock_elm327() {
        let mut commands: Vec<&str> = COMMON.to_vec();
        commands.extend([
            "0600", "0601", "0602", "0621", "0631", "050101", "050102", "050201", "0270", "ATH1",
            "0100", "010C", "03", "0902", "0904", "090A", "0101", "04", "03", "0101", "07",
        ]);
        let differences = compare(false, "mock-kwp-a2", &commands);
        assert!(differences.is_empty(), "{}", differences.join("\n"));
    }
}

#[test]
fn reset_restores_the_default_pack_header() {
    let mut rig = Rig::pack("j1850-pwm-no-vin", Some(DemoSeed::Fixed(42)));
    rig.ask("ATE0");
    rig.ask("ATSP1");
    rig.ask("ATSH C410F1");
    let on_header = rig.ask("2216C1");
    assert!(
        on_header.contains("62 16 C1") || on_header.contains("6216C1"),
        "{on_header}"
    );
    rig.ask("ATD");
    let after_reset = rig.ask("2216C1");
    assert!(after_reset.contains("NO DATA"), "{after_reset}");
}

#[test]
fn invalid_environment_seed_is_reported() {
    use caruspex_demo::pack::resolve_seed_with_env;
    let pack = builtin("j1850-pwm-no-vin").expect("pack");
    let bad = || Ok("not-a-seed".to_string());
    let error = resolve_seed_with_env(&pack, None, None, bad()).expect_err("invalid seed");
    assert!(error.contains("invalid seed"), "{error}");
    let error = resolve_seed_with_env(
        &pack,
        None,
        None,
        Err(std::env::VarError::NotUnicode("x".into())),
    )
    .expect_err("seed that is not text");
    assert!(error.contains("not valid text"), "{error}");
    // An explicit seed wins over the environment, so it is not consulted.
    assert_eq!(
        resolve_seed_with_env(&pack, Some(DemoSeed::Fixed(99)), None, bad()),
        Ok(99)
    );
    assert_eq!(
        resolve_seed_with_env(&pack, None, Some(DemoSeed::Fixed(7)), bad()),
        Ok(7)
    );
    assert_eq!(
        resolve_seed_with_env(&pack, None, None, Ok("42".to_string())),
        Ok(42)
    );
}

#[test]
fn kline_header_length_follows_the_payload() {
    let mut rig = Rig::pack("mock-kwp-a2", None);
    rig.ask("ATE0");
    rig.ask("ATH1");
    rig.ask("ATS0");
    rig.ask("ATSP5");
    let answer = rig.ask("0100");
    assert!(answer.contains("86F1104100BE3FB813"), "{answer}");
    let vin_like = rig.ask("0904");
    assert!(vin_like.contains("92F1104904"), "{vin_like}");
}

#[test]
fn loader_rejects_unknown_builtins_and_signal_cycles() {
    let err = VehiclePack::from_json(
        r#"{"format":1,"id":"x","protocol":"6","units":[],"signals":{"a":{"builtin":"drive_cycle.nope"}}}"#,
    )
    .unwrap_err();
    assert!(err.contains("unknown builtin"), "{err}");
    let err = VehiclePack::from_json(
        r#"{"format":1,"id":"x","protocol":"6","units":[],"signals":{"a":{"curve":{"input":"b","points":[[0,0],[1,1]]}},"b":{"curve":{"input":"a","points":[[0,0],[1,1]]}}}}"#,
    )
    .unwrap_err();
    assert!(err.contains("cycle"), "{err}");
}

#[test]
fn distiller_reads_multiframe_vin_and_anonymizes_it_by_default() {
    use caruspex_demo::pack::{DistillDir, DistillEvent, DistillOptions, distill};
    let tx = |t: f64, s: &str| DistillEvent {
        t,
        dir: DistillDir::Tx,
        data: format!("{s}\r").into_bytes(),
    };
    let rx = |t: f64, s: &str| DistillEvent {
        t,
        dir: DistillDir::Rx,
        data: s.as_bytes().to_vec(),
    };
    let events = vec![
        tx(0.0, "ATE0"),
        rx(0.1, "ATE0\rOK\r\r>"),
        tx(0.2, "ATSP6"),
        rx(0.3, "OK\r\r>"),
        tx(0.4, "0902"),
        rx(
            0.5,
            "014\r0:490201594358\r1:4445313543374D\r2:43303438323137\r\r>",
        ),
        tx(0.6, "0103040506070C"),
        rx(0.7, "00F\r0:410302000454\r1:057F068A07960C\r2:2374\r\r>"),
    ];
    let (json, _) = distill("", &events, DistillOptions::default()).expect("distill");
    let pack = VehiclePack::from_json(&json).expect("load");
    // YCXDE15C7MC048217 becomes YCXDE15C?MC000000 with a new check digit.
    assert_eq!(pack.vin.as_deref(), Some("YCXDE15C6MC000000"), "{json}");
    assert_eq!(pack.protocol().number(), 6);
    for pid in ["\"03\"", "\"04\"", "\"05\"", "\"06\"", "\"07\"", "\"0C\""] {
        assert!(json.contains(pid), "{pid} missing in {json}");
    }
    let (json, _) = distill("", &events, DistillOptions { include_vin: true }).expect("distill");
    let pack = VehiclePack::from_json(&json).expect("load");
    assert_eq!(pack.vin.as_deref(), Some("YCXDE15C7MC048217"), "{json}");
}

#[test]
fn anonymized_vin_gets_a_valid_check_digit() {
    use caruspex_demo::pack::{DistillDir, DistillEvent, DistillOptions, distill};
    // 1HGCM82633A004352 has check digit 3.
    let vin_hex: String = "1HGCM82633A004352"
        .bytes()
        .map(|b| format!("{b:02X}"))
        .collect();
    let events = vec![
        DistillEvent {
            t: 0.0,
            dir: DistillDir::Tx,
            data: b"ATSP6\r".to_vec(),
        },
        DistillEvent {
            t: 0.1,
            dir: DistillDir::Rx,
            data: b"OK\r\r>".to_vec(),
        },
        DistillEvent {
            t: 0.2,
            dir: DistillDir::Tx,
            data: b"0902\r".to_vec(),
        },
        DistillEvent {
            t: 0.3,
            dir: DistillDir::Rx,
            data: format!("490201{vin_hex}\r\r>").into_bytes(),
        },
    ];
    let (json, summary) = distill("", &events, DistillOptions::default()).expect("distill");
    let pack = VehiclePack::from_json(&json).expect("load");
    assert_eq!(pack.vin.as_deref(), Some("1HGCM82673A000000"), "{json}");
    assert!(summary.contains("anonymized"), "{summary}");
}
