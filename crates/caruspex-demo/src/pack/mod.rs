//! Vehicle packs: JSON descriptions of a vehicle behind the simulated ELM327.

mod distill;
mod load;
mod model;
pub mod random;
mod signal;
mod vehicle;

use std::path::Path;
use std::sync::Arc;

pub use distill::{DistillDir, DistillEvent, DistillOptions, distill};
pub use model::{Collision, DemoSeed, Protocol, SeedChoice, VehiclePack};
pub use vehicle::{BusReply, PackRuntime, Source};

/// A built-in pack shipped with the program.
pub struct BuiltinPack {
    pub id: &'static str,
    pub json: &'static str,
}

const BUILTIN: &[BuiltinPack] = &[
    BuiltinPack {
        id: "j1850-pwm-no-vin",
        json: include_str!("../../packs/j1850-pwm-no-vin.json"),
    },
    BuiltinPack {
        id: "j1850-vpw",
        json: include_str!("../../packs/j1850-vpw.json"),
    },
    BuiltinPack {
        id: "iso9141-no-vin",
        json: include_str!("../../packs/iso9141-no-vin.json"),
    },
    BuiltinPack {
        id: "kwp-fast",
        json: include_str!("../../packs/kwp-fast.json"),
    },
    BuiltinPack {
        id: "can29",
        json: include_str!("../../packs/can29.json"),
    },
    BuiltinPack {
        id: "multi-ecu-legacy",
        json: include_str!("../../packs/multi-ecu-legacy.json"),
    },
    BuiltinPack {
        id: "refuel-and-disconnect",
        json: include_str!("../../packs/refuel-and-disconnect.json"),
    },
    BuiltinPack {
        id: "intermittent-faults",
        json: include_str!("../../packs/intermittent-faults.json"),
    },
    BuiltinPack {
        id: "mock-kwp-a2",
        json: include_str!("../../packs/mock-kwp-a2.json"),
    },
    BuiltinPack {
        id: "mock-can11",
        json: include_str!("../../packs/mock-can11.json"),
    },
];

impl VehiclePack {
    /// Reads a pack from JSON text.
    pub fn from_json(text: &str) -> Result<VehiclePack, String> {
        load::parse_pack(text)
    }

    /// Reads a pack from a file.
    pub fn from_path(path: impl AsRef<Path>) -> Result<VehiclePack, String> {
        let path = path.as_ref();
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        load::parse_pack(&text).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// Loads a built-in pack by id, or a pack file when `id_or_path` is a path.
    pub fn load(id_or_path: &str) -> Result<Arc<VehiclePack>, String> {
        if let Some(pack) = builtin_checked(id_or_path) {
            return pack;
        }
        Ok(Arc::new(VehiclePack::from_path(id_or_path)?))
    }
}

/// The built-in packs.
pub fn builtin_packs() -> &'static [BuiltinPack] {
    BUILTIN
}

/// A built-in pack by id. None when no built-in pack has this id; a
/// built-in pack that does not load is an error, not a missing pack.
pub fn builtin(id: &str) -> Option<Arc<VehiclePack>> {
    match builtin_checked(id) {
        Some(Ok(pack)) => Some(pack),
        Some(Err(_)) | None => None,
    }
}

/// A built-in pack by id, with the loader error when it does not load.
pub fn builtin_checked(id: &str) -> Option<Result<Arc<VehiclePack>, String>> {
    let found = BUILTIN.iter().find(|p| p.id == id)?;
    Some(
        VehiclePack::from_json(found.json)
            .map(Arc::new)
            .map_err(|e| format!("built-in pack {id}: {e}")),
    )
}

/// Resolves the seed of a run.
///
/// Precedence: `cli`, then `ui`, then `CARUSPEX_DEMO_SEED`, then the pack,
/// then the seed derived from the pack id.
pub fn resolve_seed(
    pack: &VehiclePack,
    cli: Option<DemoSeed>,
    ui: Option<DemoSeed>,
) -> Result<u64, String> {
    resolve_seed_with_env(pack, cli, ui, std::env::var("CARUSPEX_DEMO_SEED"))
}

/// [`resolve_seed`] with the value of `CARUSPEX_DEMO_SEED` given by the
/// caller, so tests do not have to change the process environment.
pub fn resolve_seed_with_env(
    pack: &VehiclePack,
    cli: Option<DemoSeed>,
    ui: Option<DemoSeed>,
    env_var: Result<String, std::env::VarError>,
) -> Result<u64, String> {
    // The environment is only consulted when neither the command line nor
    // the app chose a seed, so an invalid value there does not matter then.
    let env_var = if cli.is_some() || ui.is_some() {
        Err(std::env::VarError::NotPresent)
    } else {
        env_var
    };
    let env = match env_var {
        Ok(text) if !text.is_empty() => Some(DemoSeed::parse(&text)?),
        Ok(_) | Err(std::env::VarError::NotPresent) => None,
        Err(std::env::VarError::NotUnicode(_)) => {
            return Err("CARUSPEX_DEMO_SEED is not valid text".to_string());
        }
    };
    let choice = if let Some(seed) = cli {
        seed
    } else if let Some(seed) = ui {
        seed
    } else if let Some(seed) = env {
        seed
    } else {
        match pack.default_seed() {
            SeedChoice::Fixed(n) => DemoSeed::Fixed(n),
            SeedChoice::Random => DemoSeed::Random,
        }
    };
    Ok(match choice {
        DemoSeed::Fixed(n) => n,
        DemoSeed::Random => random::os_seed(),
    })
}

/// SAE J1850 CRC-8 (polynomial 0x1D, init 0xFF, xorout 0xFF).
pub fn j1850_crc(data: &[u8]) -> u8 {
    let mut crc = 0xFFu8;
    for &b in data {
        crc ^= b;
        for _ in 0..8 {
            if crc & 0x80 != 0 {
                crc = (crc << 1) ^ 0x1D;
            } else {
                crc <<= 1;
            }
        }
    }
    crc ^ 0xFF
}

/// K-line checksum: the sum of the bytes modulo 256.
pub fn kline_checksum(data: &[u8]) -> u8 {
    data.iter().fold(0u8, |a, b| a.wrapping_add(*b))
}
