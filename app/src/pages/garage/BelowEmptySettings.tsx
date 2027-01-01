// Per-tank empty reading and learned reserve below empty (issue #542):
// the owner can edit or reset each of them here.
import { useEffect, useState } from "react";
import type { GarageCar } from "../../api";
import { Button } from "../../components/ui";
import { translator } from "../../i18n";
import { endsTyping } from "../../lib/typing";
import { fromShown, shownUnit, toShown, useUnits } from "../../lib/units";
import {
  DEFAULT_TANK_ID,
  belowEmptyTanks,
  carKey,
  emptyReadingOf,
  learnedReserveOf,
  setEmptyReading,
  setLearnedReserve,
} from "../../state/garage";

const tr = translator("caruspex::GaragePage");

const decimal = (text: string): number | null => {
  const trimmed = text.trim();
  if (!/^\+?(\d+([.,]\d*)?|[.,]\d+)$/.test(trimmed)) return null;
  const n = Number(trimmed.replace(",", "."));
  return Number.isFinite(n) ? n : null;
};

const shownNumber = (v: number): string => String(Number(v.toFixed(2))).replace(".", ",") === "" ? "" : String(Number(v.toFixed(2)));

function EmptyReading({ car, tank }: { car: GarageCar; tank: string }) {
  const stored = emptyReadingOf(car, tank);
  const storedText = stored === undefined ? "" : shownNumber(stored);
  const [text, setText] = useState(storedText);
  const [invalid, setInvalid] = useState(false);
  useEffect(() => {
    setText(storedText);
    setInvalid(false);
  }, [storedText, carKey(car)]);
  const commit = () => {
    if (text.trim() === storedText) {
      setInvalid(false);
      return;
    }
    if (text.trim() === "") {
      setInvalid(false);
      setEmptyReading(carKey(car), tank, undefined);
      return;
    }
    const n = decimal(text);
    if (n === null || n < 0 || n >= 100) {
      setInvalid(true);
      return;
    }
    setInvalid(false);
    setEmptyReading(carKey(car), tank, n);
  };
  return (
    <div className="garage-tank-size">
      <label className="garage-manual-vin">
        {tr("Leer-Anzeigewert")}
        <span className="garage-tank-size-input">
          <input
            className="input"
            inputMode="decimal"
            value={text}
            placeholder="0"
            aria-invalid={invalid || undefined}
            onChange={(e) => setText(e.target.value)}
            onBlur={commit}
            onKeyDown={(e) => {
              if (endsTyping(e)) e.currentTarget.blur();
            }}
          />
          <span className="subtle">%</span>
        </span>
      </label>
      <Button variant="ghost" small disabled={stored === undefined} onClick={() => setEmptyReading(carKey(car), tank, undefined)}>
        {tr("Zurücksetzen")}
      </Button>
      {invalid ? (
        <div className="small garage-tank-size-hint" role="alert">
          {tr("Bitte einen Leer-Anzeigewert von 0 bis unter 100 % eingeben.")}
        </div>
      ) : (
        <div className="small subtle garage-tank-size-hint">
          {tr("Tankstand, bei dem der Geber leer anzeigt. Ohne Angabe 0 %.")}
        </div>
      )}
    </div>
  );
}

function LearnedReserve({ car, tank }: { car: GarageCar; tank: string }) {
  useUnits();
  const stored = learnedReserveOf(car, tank);
  const storedText = stored === undefined ? "" : shownNumber(toShown(stored, "l"));
  const [text, setText] = useState(storedText);
  const [invalid, setInvalid] = useState(false);
  useEffect(() => {
    setText(storedText);
    setInvalid(false);
  }, [storedText, carKey(car)]);
  const commit = () => {
    if (text.trim() === storedText) {
      setInvalid(false);
      return;
    }
    if (text.trim() === "") {
      setInvalid(false);
      setLearnedReserve(carKey(car), tank, undefined);
      return;
    }
    const n = decimal(text);
    if (n === null || n < 0) {
      setInvalid(true);
      return;
    }
    setInvalid(false);
    setLearnedReserve(carKey(car), tank, fromShown(n, "l"));
  };
  return (
    <div className="garage-tank-size">
      <label className="garage-manual-vin">
        {tr("Gelernte Reserve unter Leer")}
        <span className="garage-tank-size-input">
          <input
            className="input"
            inputMode="decimal"
            value={text}
            placeholder={tr("unbekannt")}
            aria-invalid={invalid || undefined}
            onChange={(e) => setText(e.target.value)}
            onBlur={commit}
            onKeyDown={(e) => {
              if (endsTyping(e)) e.currentTarget.blur();
            }}
          />
          <span className="subtle">{shownUnit("l")}</span>
        </span>
      </label>
      <Button variant="ghost" small disabled={stored === undefined} onClick={() => setLearnedReserve(carKey(car), tank, undefined)}>
        {tr("Gelernte Reserve zurücksetzen")}
      </Button>
      {invalid ? (
        <div className="small garage-tank-size-hint" role="alert">
          {tr("Bitte eine Reserve von 0 oder mehr eingeben oder das Feld leer lassen.")}
        </div>
      ) : stored === undefined ? (
        <div className="small subtle garage-tank-size-hint">{tr("Noch nicht gelernt")}</div>
      ) : null}
    </div>
  );
}

export function BelowEmptySettings({ car }: { car: GarageCar }) {
  const tanks = belowEmptyTanks(car);
  return (
    <div className="garage-below-empty">
      {tanks.map((tank) => (
        <div key={tank}>
          {tanks.length > 1 || tank !== DEFAULT_TANK_ID ? <div className="small subtle">{tr("Tank %1", tank)}</div> : null}
          <EmptyReading car={car} tank={tank} />
          <LearnedReserve car={car} tank={tank} />
        </div>
      ))}
    </div>
  );
}
