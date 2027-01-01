// Helpers for the combined fuel tile (normal [012F] + below-empty + calibration
// trusted range) and the DTE tile's below-empty reserve mode (issue #542).
import type { CalibrationCurveConfig, GarageFuelSource, LiveRow } from "../../api";
import { conversion } from "../../lib/convertUnit";
import {
  DISTANCE_RESERVE_REMAINING_BELOW_EMPTY_KEY,
  DISTANCE_TO_EMPTY_KEY,
  FUEL_BELOW_EMPTY_KEY,
  FUEL_BELOW_EMPTY_PERCENT_KEY,
} from "../../state/derivedValues";

export const COMBINED_FUEL_REF = "tile:fuel-below-empty";
export const FUEL_LEVEL_PID = 0x2f;

type FuelCurve = readonly (readonly [number, number])[];
type LookupTables = Readonly<Record<string, [number, number][]>>;

/** A trusted range `[min, max]` in the x units of the fuel-level sensor, with
 *  that unit (empty when the curve does not name it), and the calibration
 *  curve that turns the sensor value into the value the tile shows. */
export interface FuelTrustedRange {
  range: readonly [number, number];
  unit: string;
  /** The car's table that `INTERP(expr:'name')` reads for this curve. Absent
   *  when there is no curve: then x is the shown value. */
  curve?: FuelCurve;
  /** Unit after the calibration curve (empty when not named). */
  outputUnit?: string;
  /** Tank capacity, when a manufacturer fuel source in litres or gallons
   *  stands in for the percentage of [012F]. */
  tankLitres?: number;
}

/** The trusted range of a curve, in the sensor's x units: the value after the
 *  PID's own formula and chain, before the calibration curve. No conversion.
 *  Null when the curve has no trusted range: then everything is trusted. */
export function trustedRangeOf(
  config: CalibrationCurveConfig,
  lookupTables?: LookupTables,
  tankLitres?: number,
): FuelTrustedRange | null {
  const range = config.trustedRange;
  if (!range || range.length !== 2) return null;
  const [tmin, tmax] = range;
  if (!Number.isFinite(tmin) || !Number.isFinite(tmax) || tmin >= tmax) return null;
  const out: FuelTrustedRange = { range: [tmin, tmax], unit: config.x.unit?.trim() ?? "" };
  const curve = lookupTables && Object.hasOwn(lookupTables, config.name) ? lookupTables[config.name] : undefined;
  // An empty table passes its input through, as INTERP does.
  if (curve && curve.length > 0) {
    out.curve = curve;
    out.outputUnit = config.outputUnit?.trim() ?? "";
  }
  if (tankLitres !== undefined && Number.isFinite(tankLitres) && tankLitres > 0) out.tankLitres = tankLitres;
  return out;
}

/** Finds the trusted range of the active fuel-level calibration curve. */
export function findFuelTrustedRange(
  curves: readonly CalibrationCurveConfig[],
  fuelSource?: GarageFuelSource,
  lookupTables?: LookupTables,
  tankLitres?: number,
): FuelTrustedRange | null {
  const wantedReq = (fuelSource && !fuelSource.standard && fuelSource.request ? fuelSource.request : "012F")
    .trim()
    .toUpperCase();
  const match =
    curves.find((c) => c.x.request.trim().toUpperCase() === wantedReq && c.trustedRange) ??
    curves.find((c) => c.name === "fuel_level" && c.trustedRange);
  const standInVolume =
    fuelSource &&
    !fuelSource.standard &&
    fuelSource.enabled &&
    !fuelSource.needsConfirmation &&
    volumeLitres(fuelSource.unit ?? "") !== null;
  return match ? trustedRangeOf(match, lookupTables, standInVolume ? tankLitres : undefined) : null;
}

/** The value of the calibration curve at x, as INTERP works it out: linear
 *  between the surrounding points, the nearest end outside them. Null when
 *  the curve is not valid. */
function curveAt(curve: FuelCurve, x: number): number | null {
  if (!Number.isFinite(x) || curve.length < 2) return null;
  if (!curve.every((p) => Array.isArray(p) && p.length === 2 && Number.isFinite(p[0]) && Number.isFinite(p[1]))) {
    return null;
  }
  const sorted = [...curve].sort((a, b) => a[0] - b[0]);
  for (let i = 1; i < sorted.length; i++) {
    if (sorted[i - 1]![0] === sorted[i]![0]) return null;
  }
  const first = sorted[0]!;
  const last = sorted[sorted.length - 1]!;
  let y: number;
  if (x <= first[0]) y = first[1];
  else if (x >= last[0]) y = last[1];
  else {
    const upper = sorted.findIndex((p) => p[0] >= x);
    const [x0, y0] = sorted[upper - 1]!;
    const [x1, y1] = sorted[upper]!;
    y = x === x1 ? y1 : y0 + ((x - x0) * (y1 - y0)) / (x1 - x0);
  }
  return Number.isFinite(y) ? y : null;
}

function volumeLitres(unit: string): number | null {
  switch (unit.trim().toLowerCase()) {
    case "l":
    case "litre":
    case "litres":
    case "liter":
    case "liters":
      return 1;
    case "ml":
      return 0.001;
    case "gal":
    case "us gal":
    case "gallon":
    case "gallons":
      return 3.785411784;
    default:
      return null;
  }
}

/** A value from one unit into the unit the tile's value is kept in, before
 *  the user's unit conversion. Null when there is no known conversion. */
function intoTileUnit(value: number, from: string, to: string, tankLitres?: number): number | null {
  let out: number | null = null;
  const a = volumeLitres(from);
  const b = volumeLitres(to);
  const direct = conversion(from, to);
  if (a !== null && b !== null) out = (value * a) / b;
  else if (direct) out = value * direct.factor + direct.offset;
  else if (a !== null && to.trim() === "%" && tankLitres !== undefined) out = ((value * a) / tankLitres) * 100;
  return out !== null && Number.isFinite(out) ? out : null;
}

/** The top of the trusted range through the calibration curve of the reading,
 *  in the unit of the tile. Null (invalid) when that cannot be worked out. */
function calibratedTop(trusted: FuelTrustedRange, row: LiveRow, tileUnit: string): number | null {
  const top = trusted.range[1];
  if (trusted.curve !== undefined) {
    const y = curveAt(trusted.curve, top);
    return y === null ? null : intoTileUnit(y, trusted.outputUnit ?? "", tileUnit, trusted.tankLitres);
  }
  // The reading went through a curve that is not available here.
  if (row.uncalibrated !== undefined) return null;
  return intoTileUnit(top, trusted.unit, tileUnit, trusted.tankLitres);
}

/** The value the calibration collector receives for a live row: the value
 *  before the calibration curve when the row carries it, else the shown value. */
export function beforeCurve(row: LiveRow): number {
  return row.uncalibrated !== undefined && Number.isFinite(row.uncalibrated) ? row.uncalibrated : row.value;
}

export type CombinedFuelState =
  | { kind: "below-empty"; row: LiveRow }
  | { kind: "below-empty-invalid" }
  | { kind: "above-trusted"; top: number | null; unit: string }
  | { kind: "below-trusted"; row: LiveRow }
  | { kind: "normal"; row: LiveRow | undefined };

/** Decides what the combined fuel tile shows.
 *  Precedence: red below-empty (< 0) always wins over yellow below-trusted.
 *  The trusted range is compared with the fuel level before the calibration
 *  curve, in the sensor's x units. Without a trusted range everything is
 *  trusted, except below 0. */
export function evalCombinedFuelState(
  levelRow: LiveRow | undefined,
  belowPctRow: LiveRow | undefined,
  trusted?: FuelTrustedRange | null,
  tileUnit?: string,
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
  if (trusted && levelRow && !levelRow.text) {
    const x = beforeCurve(levelRow);
    if (Number.isFinite(x)) {
      const [lo, hi] = trusted.range;
    if (x > hi) {
        const unit = tileUnit ?? levelRow.unit;
        return { kind: "above-trusted", top: calibratedTop(trusted, levelRow, unit), unit };
        }
      if (x < lo) return { kind: "below-trusted", row: levelRow };
    }
  }
  return { kind: "normal", row: levelRow };
}

export const BELOW_EMPTY_EXTRA_KEYS = {
  combinedFuel: [FUEL_BELOW_EMPTY_PERCENT_KEY],
  dte: [FUEL_BELOW_EMPTY_KEY, DISTANCE_RESERVE_REMAINING_BELOW_EMPTY_KEY],
  dteKey: DISTANCE_TO_EMPTY_KEY,
} as const;
