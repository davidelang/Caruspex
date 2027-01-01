// Editing, resetting and restoring the per-tank empty reading and learned reserve (issue #542).
import { beforeEach, describe, expect, it, vi } from "vitest";
import { call, type GarageCar } from "../../api";
import {
  belowEmptyTanks,
  emptyReadingOf,
  garageStore,
  importGarage,
  importGarageWithReport,
  learnedReserveOf,
  previewGarageImport,
  serialiseGarage,
  setEmptyReading,
  setLearnedReserve,
} from "../../state/garage";

vi.mock("../../api", async (original) => {
  const api = await original<typeof import("../../api")>();
  return { ...api, call: vi.fn(api.call) };
});

const A = "car-00000000000a";
const car = (extra: Record<string, unknown> = {}): GarageCar =>
  ({
    id: A,
    vin: "",
    name: "Van",
    description: "",
    bodyStyle: 0,
    note: "",
    firstSeen: "2026-12-01T10:00:00",
    lastSeen: "2026-12-01T10:00:00",
    checks: [],
    trips: [],
    fuel: [],
    services: [],
    ...extra,
  }) as GarageCar;
const get = () => garageStore.get().cars.find((c) => c.id === A)!;
const backup = (...cars: object[]) => JSON.stringify({ version: 2, cars });

beforeEach(() => {
  garageStore.set({ cars: [car()], loaded: true, locked: false });
});

describe("below-empty settings in the Garage (#542)", () => {
  it("edits and resets the empty reading and the learned reserve of a tank", () => {
    expect(belowEmptyTanks(get())).toEqual(["012F"]);
    expect(emptyReadingOf(get(), "012F")).toBeUndefined();
    setEmptyReading(A, "012F", 5);
    setLearnedReserve(A, "012F", 4.5);
    expect(emptyReadingOf(get(), "012F")).toBe(5);
    expect(learnedReserveOf(get(), "012F")).toBe(4.5);
    // Invalid values are not stored.
    setEmptyReading(A, "012F", 100);
    setLearnedReserve(A, "012F", -1);
    expect(emptyReadingOf(get(), "012F")).toBe(5);
    expect(learnedReserveOf(get(), "012F")).toBe(4.5);
    // The backup text of the Garage carries both fields.
    const text = serialiseGarage();
    expect(text).toContain('"fuel_empty_reading_percent:012F": 5');
    expect(text).toContain('"fuel_reserve_below_empty_litres:012F": 4.5');
    // Reset: empty reading back to the default, reserve back to unknown.
    setEmptyReading(A, "012F", undefined);
    setLearnedReserve(A, "012F", undefined);
    expect(emptyReadingOf(get(), "012F")).toBeUndefined();
    expect(learnedReserveOf(get(), "012F")).toBeUndefined();
    expect(serialiseGarage()).not.toContain("fuel_reserve_below_empty_litres");
  });

  it("restores both fields of a new car and of a car already in the Garage through the normal backup", () => {
    garageStore.set({ cars: [], loaded: true, locked: false });
    importGarage(backup(car({ "fuel_empty_reading_percent:012F": 3, "fuel_reserve_below_empty_litres:012F": 6 })));
    expect(emptyReadingOf(get(), "012F")).toBe(3);
    expect(learnedReserveOf(get(), "012F")).toBe(6);

    // A different saved value is listed as a change and restored once approved.
    const preview = previewGarageImport(backup(car({ "fuel_reserve_below_empty_litres:012F": 7 })));
    const change = preview.changes.find((c) => c.field === "FuelReserveBelowEmpty");
    expect(change).toMatchObject({ item: "012F", before: 6, after: 7 });
    importGarageWithReport(backup(car({ "fuel_reserve_below_empty_litres:012F": 7 })), preview.changes);
    expect(learnedReserveOf(get(), "012F")).toBe(7);
    // The empty reading missing in that backup stays.
    expect(emptyReadingOf(get(), "012F")).toBe(3);

    // Invalid values in a backup are not taken.
    importGarage(backup(car({ "fuel_empty_reading_percent:012F": 150, "fuel_reserve_below_empty_litres:012F": -2 })));
    expect(emptyReadingOf(get(), "012F")).toBe(3);
    expect(learnedReserveOf(get(), "012F")).toBe(7);
  });
});
