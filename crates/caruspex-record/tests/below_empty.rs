use caruspex_record::{
    BelowEmptyTracker, BelowEmptyValue, BuiltInDerived, DEFAULT_TANK_ID, FuelRateSource,
    TankBelowEmptySettings, TankDefinition,
};

fn approx(v: BelowEmptyValue, expected: f64) {
    match v {
        BelowEmptyValue::Value(got) => assert!(
            (got - expected).abs() < 1e-6,
            "expected {expected}, got {got}"
        ),
        other => panic!("expected Value({expected}), got {other:?}"),
    }
}

#[test]
fn single_tank_crossing_counting_and_proportional_split() {
    let mut t = BelowEmptyTracker::new_single_tank();
    assert_eq!(t.fuel_below_empty(None), BelowEmptyValue::NoData);
    assert_eq!(
        t.fuel_reserve_remaining_below_empty(None),
        BelowEmptyValue::NoData
    );

    t.on_fuel_level(DEFAULT_TANK_ID, Some(5.0), 10.0, Some(1500.0));
    approx(t.fuel_below_empty(None), 0.0);
    approx(t.fuel_below_empty_percent(None, Some(100.0)), 0.0);
    approx(t.distance_below_empty(None), 0.0);
    assert_eq!(
        t.fuel_reserve_remaining_below_empty(None),
        BelowEmptyValue::NoData
    );

    t.on_fuel_level(DEFAULT_TANK_ID, Some(0.0), 12.0, Some(1500.0));
    t.on_fuel_increment(10.0, 14.0, 2.0, FuelRateSource::EngineFuelRate, false);
    t.on_distance_increment(10.0, 14.0, 16.0);
    approx(t.fuel_below_empty(None), -1.0);
    approx(t.fuel_below_empty_percent(None, Some(100.0)), -1.0);
    approx(t.distance_below_empty(None), 8.0);

    // Duplicate increment with same timestamps is ignored.
    t.on_fuel_increment(10.0, 14.0, 2.0, FuelRateSource::EngineFuelRate, false);
    t.on_distance_increment(10.0, 14.0, 16.0);
    approx(t.fuel_below_empty(None), -1.0);
    approx(t.distance_below_empty(None), 8.0);

    t.on_fuel_increment(14.0, 18.0, 2.0, FuelRateSource::EngineFuelRate, false);
    t.on_distance_increment(14.0, 18.0, 16.0);
    approx(t.fuel_below_empty(None), -3.0);
    approx(t.fuel_below_empty_percent(None, Some(100.0)), -3.0);
    approx(t.distance_below_empty(None), 24.0);

    approx(t.fuel_below_empty_percent(None, Some(50.0)), -6.0);
    assert_eq!(
        t.fuel_below_empty_percent(None, None),
        BelowEmptyValue::Invalid
    );
}

#[test]
fn custom_empty_reading_and_refuel_detection() {
    let mut t = BelowEmptyTracker::new_single_tank();
    t.load_tank_settings(
        DEFAULT_TANK_ID,
        TankBelowEmptySettings {
            empty_reading_percent: 3.0,
            learned_reserve_litres: Some(5.0),
        },
    );

    t.on_fuel_level(DEFAULT_TANK_ID, Some(4.0), 1.0, Some(1200.0));
    t.on_fuel_level(DEFAULT_TANK_ID, Some(3.0), 2.0, Some(1200.0));
    t.on_fuel_increment(2.0, 4.0, 3.0, FuelRateSource::Maf, false);
    approx(t.fuel_below_empty(None), -3.0);
    approx(t.fuel_reserve_remaining_below_empty(None), 2.0);
    approx(
        t.distance_reserve_remaining_below_empty(None, Some(8.0)),
        16.0,
    );

    assert!(
        t.on_fuel_level(DEFAULT_TANK_ID, Some(10.0), 5.0, Some(900.0))
            .is_none()
    );
    assert!(
        t.on_fuel_level(DEFAULT_TANK_ID, Some(12.0), 6.0, Some(900.0))
            .is_none()
    );
    approx(t.fuel_below_empty(None), -3.0);

    assert!(
        t.on_fuel_level(DEFAULT_TANK_ID, Some(50.0), 7.0, Some(0.0))
            .is_none()
    );
    approx(t.fuel_below_empty(None), -3.0);

    assert!(
        t.on_fuel_level(DEFAULT_TANK_ID, Some(50.0), 8.0, Some(0.0))
            .is_none()
    );
    approx(t.fuel_below_empty(None), 0.0);
    assert_eq!(
        t.fuel_reserve_remaining_below_empty(None),
        BelowEmptyValue::NoData
    );
}

#[test]
fn first_reading_below_empty_is_invalid_until_refuel() {
    let mut t = BelowEmptyTracker::new_single_tank();
    t.on_fuel_level(DEFAULT_TANK_ID, Some(0.0), 1.0, Some(800.0));
    assert_eq!(t.fuel_below_empty(None), BelowEmptyValue::Invalid);
    assert_eq!(t.distance_below_empty(None), BelowEmptyValue::Invalid);
    assert_eq!(
        t.fuel_reserve_remaining_below_empty(None),
        BelowEmptyValue::Invalid
    );

    t.on_fuel_level(DEFAULT_TANK_ID, Some(40.0), 2.0, Some(0.0));
    t.on_fuel_level(DEFAULT_TANK_ID, Some(40.0), 3.0, Some(0.0));
    approx(t.fuel_below_empty(None), 0.0);
}

#[test]
fn fuel_gap_makes_outputs_invalid_but_learns_lower_bound() {
    let mut t = BelowEmptyTracker::new_single_tank();
    t.load_tank_settings(
        DEFAULT_TANK_ID,
        TankBelowEmptySettings {
            empty_reading_percent: 0.0,
            learned_reserve_litres: Some(2.0),
        },
    );

    t.on_fuel_level(DEFAULT_TANK_ID, Some(5.0), 1.0, Some(1000.0));
    t.on_fuel_level(DEFAULT_TANK_ID, Some(0.0), 2.0, Some(1000.0));
    t.on_fuel_increment(2.0, 4.0, 1.0, FuelRateSource::EngineFuelRate, false);
    t.on_distance_increment(2.0, 4.0, 10.0);
    t.on_fuel_gap();
    t.on_fuel_increment(10.0, 14.0, 2.0, FuelRateSource::EngineFuelRate, false);
    t.on_distance_increment(10.0, 14.0, 20.0);

    assert_eq!(t.fuel_below_empty(None), BelowEmptyValue::Invalid);
    assert_eq!(
        t.fuel_below_empty_percent(None, Some(60.0)),
        BelowEmptyValue::Invalid
    );
    assert_eq!(
        t.fuel_reserve_remaining_below_empty(None),
        BelowEmptyValue::Invalid
    );
    assert_eq!(
        t.distance_reserve_remaining_below_empty(None, Some(10.0)),
        BelowEmptyValue::Invalid
    );
    approx(t.distance_below_empty(None), 30.0);

    let learned = t.end_session(true);
    assert_eq!(learned, vec![(DEFAULT_TANK_ID.to_string(), 3.0)]);
    approx(t.fuel_reserve_below_empty(None), 3.0);
}

#[test]
fn fuel_source_change_is_a_fuel_gap_and_manual_correction_suppresses_episode_learning() {
    let mut t = BelowEmptyTracker::new_single_tank();
    t.on_fuel_level(DEFAULT_TANK_ID, Some(5.0), 1.0, Some(1000.0));
    t.on_fuel_level(DEFAULT_TANK_ID, Some(0.0), 2.0, Some(1000.0));
    t.on_fuel_increment(2.0, 4.0, 1.5, FuelRateSource::EngineFuelRate, false);
    approx(t.fuel_below_empty(None), -1.5);

    t.on_fuel_increment(4.0, 6.0, 1.0, FuelRateSource::Maf, false);
    assert_eq!(t.fuel_below_empty(None), BelowEmptyValue::Invalid);

    t.correct_reserve(DEFAULT_TANK_ID, Some(1.0));
    let learned = t.end_session(true);
    assert!(learned.is_empty());
    approx(t.fuel_reserve_below_empty(None), 1.0);
}

#[test]
fn infinite_and_negative_economy_rules() {
    let mut t = BelowEmptyTracker::new_single_tank();
    t.load_tank_settings(
        DEFAULT_TANK_ID,
        TankBelowEmptySettings {
            empty_reading_percent: 0.0,
            learned_reserve_litres: Some(2.0),
        },
    );
    t.on_fuel_level(DEFAULT_TANK_ID, Some(5.0), 1.0, Some(1000.0));
    t.on_fuel_level(DEFAULT_TANK_ID, Some(0.0), 2.0, Some(1000.0));
    t.on_fuel_increment(2.0, 4.0, 1.0, FuelRateSource::EngineFuelRate, false);

    assert_eq!(
        t.distance_reserve_remaining_below_empty(None, Some(f64::INFINITY)),
        BelowEmptyValue::Invalid
    );
    assert_eq!(
        t.distance_reserve_remaining_below_empty(None, Some(-5.0)),
        BelowEmptyValue::Invalid
    );

    t.on_fuel_increment(4.0, 6.0, 2.0, FuelRateSource::EngineFuelRate, false);
    approx(t.fuel_reserve_remaining_below_empty(None), 0.0);
    approx(
        t.distance_reserve_remaining_below_empty(None, Some(f64::INFINITY)),
        0.0,
    );
}

#[test]
fn multi_tank_per_tank_and_totals_and_invalid_defs() {
    let mut t = BelowEmptyTracker::with_tanks(vec![
        TankDefinition {
            id: "left".into(),
            name: "Left".into(),
            capacity_litres: 50.0,
        },
        TankDefinition {
            id: "right".into(),
            name: "Right".into(),
            capacity_litres: 50.0,
        },
    ]);
    t.load_tank_settings(
        "left",
        TankBelowEmptySettings {
            empty_reading_percent: 0.0,
            learned_reserve_litres: Some(3.0),
        },
    );
    t.load_tank_settings(
        "right",
        TankBelowEmptySettings {
            empty_reading_percent: 0.0,
            learned_reserve_litres: Some(2.0),
        },
    );

    approx(t.fuel_reserve_below_empty(None), 5.0);
    t.set_feeding_tank(Some("left"));
    t.on_fuel_level("left", Some(5.0), 1.0, Some(1000.0));
    t.on_fuel_level("right", Some(5.0), 1.0, Some(1000.0));
    t.on_fuel_level("left", Some(0.0), 2.0, Some(1000.0));
    t.on_fuel_increment(2.0, 4.0, 1.0, FuelRateSource::EngineFuelRate, false);

    t.set_feeding_tank(Some("right"));
    t.on_fuel_level("right", Some(0.0), 5.0, Some(1000.0));
    t.on_fuel_increment(5.0, 7.0, 1.5, FuelRateSource::EngineFuelRate, false);

    approx(t.fuel_below_empty(Some("left")), -1.0);
    approx(t.fuel_below_empty(Some("right")), -1.5);
    // The unsuffixed reading is one reading that starts only once both tanks
    // are at empty: the 1.0 l used while only the left tank was empty is not
    // counted, the 1.5 l after the right tank reached empty is.
    approx(t.fuel_below_empty(None), -1.5);
    approx(t.fuel_below_empty_percent(None, None), -1.5);
    approx(t.fuel_reserve_remaining_below_empty(None), 3.5);

    // An unknown feeding tank does not affect the single reading, which does
    // not depend on which tank feeds the engine.
    t.set_feeding_tank(Some("nonexistent"));
    assert_eq!(t.fuel_below_empty(Some("left")), BelowEmptyValue::Invalid);
    approx(t.fuel_below_empty(None), -1.5);

    let bad = BelowEmptyTracker::with_tanks(vec![
        TankDefinition {
            id: "left".into(),
            name: "A".into(),
            capacity_litres: 50.0,
        },
        TankDefinition {
            id: "left".into(),
            name: "B".into(),
            capacity_litres: 50.0,
        },
    ]);
    assert!(bad.definition_invalid());
    assert_eq!(bad.fuel_below_empty(None), BelowEmptyValue::Invalid);
}

#[test]
fn built_in_derived_includes_all_six_below_empty_values() {
    for name in [
        "FuelBelowEmpty",
        "FuelBelowEmptyPercent",
        "DistanceBelowEmpty",
        "FuelReserveBelowEmpty",
        "FuelReserveRemainingBelowEmpty",
        "DistanceReserveRemainingBelowEmpty",
    ] {
        let d = BuiltInDerived::from_name(name).expect("derived value registered");
        assert_eq!(d.name(), name);
        assert_eq!(BuiltInDerived::from_key(d.key()), Some(d));
    }
}
