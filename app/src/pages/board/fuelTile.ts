// Helpers for the combined fuel tile (normal [012F] + below-empty + calibration
// trusted range) and the DTE tile's below-empty reserve mode (issue #542).
import type { CalibrationCurveConfig, GarageFuelSource, LiveRow } from "../../api";
import {
  DISTANCE_RESERVE_REMAINING_BELOW_EMPTY_KEY,
  DISTANCE_TO_EMPTY_KEY,
  FUEL_BELOW_EMPTY_KEY,
  FUEL_BELOW_EMPTY_PERCENT_KEY,
} from "../../state/derivedValues";

export const COMBINED_FUEL_REF = "tile:fuel-below-empty";
export const FUEL_LEVEL_PID = 0x2f;

/** Maps a calibration curve's trusted range (in sensor x units) into the tile's
 *  display units (%). Returns null when the mapping is ambiguous (never guesses). */
export function resolveTrustedRangeDisplay(
  config: CalibrationCurveConfig,
  lookupTables?: Record<string, [number, number][]>,
): readonly [number, number] | null {
  const range = config.trustedRange;
  if (!range || range.length !== 2) return null;
  const [tmin, tmax] = range;
  if (!Number.isFinite(tmin) || !Number.isFinite(tmax) || tmin >= tmax) return null;

  const xUnit = config.x.unit.trim();
  const outUnit = config.outputUnit.trim();
  const pts = lookupTables?.[config.name];

  if (!pts || pts.length < 2) {
    // Without a lookup table, only a sensor already in % maps unambiguously.
    return xUnit === "%" ? [tmin, tmax] : null;
  }

  // With a lookup table, output must be % (or empty) and the table must be monotonic.
  if (outUnit !== "%" && outUnit !== "") return null;
  const sorted = [...pts].filter(([x, y]) => Number.isFinite(x) && Number.isFinite(y)).sort((a, b) => a[0] - b[0]);
  if (sorted.length < 2) return null;

  let nonDecreasing = true;
  let nonIncreasing = true;
  for (let i = 1; i < sorted.length; i++) {
    if (sorted[i]![1] < sorted[i - 1]![1]) nonDecreasing = false;
    if (sorted[i]![1] > sorted[i - 1]![1]) nonIncreasing = false;
  }
  if (!nonDecreasing && !nonIncreasing) return null;

  const interp = (x: number): number => {
    if (x <= sorted[0]![0]) return sorted[0]![1];
    const last = sorted[sorted.length - 1]!;
    if (x >= last[0]) return last[1];
    for (let i = 1; i < sorted.length; i++) {
      const [x0, y0] = sorted[i - 1]!;
      const [x1, y1] = sorted[i]!;
      if (x <= x1) {
        const span = x1 - x0;
        return span <= 0 ? y0 : y0 + ((x - x0) / span) * (y1 - y0);
      }
    }
    return last[1];
  };

  const y0 = interp(tmin);
  const y1 = interp(tmax);
  const lo = Math.min(y0, y1);
  const hi = Math.max(y0, y1);
  return lo < hi ? [lo, hi] : null;
}

/** Finds the active fuel-level calibration curve's trusted range in display units (%). */
export function findFuelTrustedRange(
  curves: readonly CalibrationCurveConfig[],
  fuelSource?: GarageFuelSource,
  lookupTables?: Record<string, [number, number][]>,
): readonly [number, number] | null {
  const wantedReq = (fuelSource && !fuelSource.standard && fuelSource.request ? fuelSource.request : "012F")
    .trim()
    .toUpperCase();
  const match =
    curves.find((c) => c.x.request.trim().toUpperCase() === wantedReq && c.trustedRange) ??
    curves.find((c) => c.name === "fuel_level" && c.trustedRange);
  return match ? resolveTrustedRangeDisplay(match, lookupTables) : null;
}

export type CombinedFuelState =
  | { kind: "below-empty"; row: LiveRow }
  | { kind: "below-empty-invalid" }
  | { kind: "above-trusted"; top: number }
  | { kind: "below-trusted"; row: LiveRow }
  | { kind: "normal"; row: LiveRow | undefined };

/** Decides what the combined fuel tile shows.
 *  Precedence: red below-empty (< 0) always wins over yellow below-trusted. */
export function evalCombinedFuelState(
  levelRow: LiveRow | undefined,
  belowPctRow: LiveRow | undefined,
  trustedRange?: readonly [number, number] | null,
): CombinedFuelState {
  if (belowPctRow && !belowPctRow.text && Number.isFinite(belowPctRow.value) && belowPctRow.value < 0) {
    return { kind: "below-empty", row: belowPctRow };
  }
  if (
    belowPctRow?.text === "#" &&
    (!levelRow || levelRow.text === "#" || (!levelRow.text && levelRow.value <= 0))
  ) {
    return { kind: "below-empty-invalid" };
  }
  if (trustedRange && levelRow && !levelRow.text && Number.isFinite(levelRow.value)) {
    const [lo, hi] = trustedRange;
    if (levelRow.value > hi) return { kind: "above-trusted", top: hi };
    if (levelRow.value < lo) return { kind: "below-trusted", row: levelRow };
  }
  return { kind: "normal", row: levelRow };
}

export const BELOW_EMPTY_EXTRA_KEYS = {
  combinedFuel: [FUEL_BELOW_EMPTY_PERCENT_KEY],
  dte: [FUEL_BELOW_EMPTY_KEY, DISTANCE_RESERVE_REMAINING_BELOW_EMPTY_KEY],
  dteKey: DISTANCE_TO_EMPTY_KEY,
} as const;
