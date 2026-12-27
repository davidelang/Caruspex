# Demo car

The demo car is built into Caruspex. It is a simulated adapter with a simulated car behind it, so every page can be tried
without a car, an adapter or the internet.

## Starting it

- In the app: **Connect**, then **Demo car**.
- From a terminal: `caruspex --demo`, or with the command line tool `caruspex_cli read --demo`.

## What it simulates

- A modern petrol car on CAN that starts, warms up at idle and then repeats a drive: accelerate, cruise, brake, stand.
- An engine and a gearbox control unit with stored and pending faults, freeze frame, readiness and component tests.
- ABS, airbag, instrument cluster and climate control, which only answer over UDS, as in a real car.
- Clearing: the faults go away and the readiness monitors start from zero, just like in reality.
- A truck with five control units on SAE J1939.
- For the KKL and BMW pages there are simulated cars in the port list: an Audi A2, a BMW E46 and a BMW E60.

The car is made up. Its faults and values say nothing about any real model.

## For developers

| Switch | What it does |
|---|---|
| `CARUSPEX_DEMO_ADAPTER=obdlink-mx` or `obdlink-ex` | the demo adapter answers like an OBDLink with its extra networks |
| `CARUSPEX_DEMO_UNPLUG=<seconds>` | pulls the cable after that time, to see what a lost connection looks like |

A real session can be played back in the same way, see [recordings](Reports-and-recordings.md#recordings).

## Vehicle packs

Besides the built-in car, the demo can load a vehicle pack: a JSON file that describes the protocol, the control units, which PIDs and the VIN are answered, manufacturer requests by header, and how values change over time.

Without a pack the demo car behaves as before.

| Switch | What it does |
|---|---|
| `CARUSPEX_DEMO_PACK=<id or path>` | loads a built-in pack or a pack file |
| `CARUSPEX_DEMO_SEED=<number or random>` | sets the seed of a pack run |

The command line accepts `--demo-pack <id or path>` and `--demo-seed <number or random>`. `caruspex_cli pack-from-recording <recording> -o <pack.json>` writes a pack from a recorded session. Unless `--include-vin` is given, the VIN is anonymized, because packs are meant to be shared: the first 11 characters stay, the last six become 000000, and the check digit (position 9) is calculated again.

Built-in packs include J1850 PWM without a VIN, J1850 VPW, ISO 9141-2 without a VIN, KWP2000 fast init, CAN 29 bit, two units on a legacy bus, a refuel with a disconnect, and intermittent faults.
