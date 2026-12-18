use super::*;
use doctrine::{DoctrineStore, FitConfig};
use serde_json::json;

fn asset(item: i64, parent: i64, flag: &str, kind: i64, quantity: i64) -> AssetItem {
    AssetItem {
        item_id: item, location_id: parent, location_flag: flag.to_string(),
        location_type: "item".to_string(), type_id: kind, quantity, is_singleton: quantity == 1,
    }
}

#[test]
fn asset_tree_rolls_up_containers_wallet_and_office_once() {
    let mut office = asset(1, 500, "OfficeFolder", 90, 1);
    office.location_type = "station".into();
    let snap = Snapshot {
        assets: vec![office, asset(2, 1, "CorpSAG7", 10, 1), asset(3, 2, "Cargo", 20, 5)],
        wallets: vec![Wallet{ division: 1, balance: 10.0 }],
        ..Default::default()
    };
    let names = HashMap::from([(20, "Ammo".to_string())]);
    let prices = HashMap::from([
        (10, Price{sell_min: 20.0, buy_max: 8.0}),
        (20, Price{sell_min: 0.0, buy_max: 2.0}),
    ]);
    let tree = model::build(&snap, &prices, &names, &HashSet::from([10]), &[]);
    assert_eq!(tree.nodes[0].key, "l500");
    assert_eq!((tree.total, tree.asset_value, tree.ship_count, tree.item_count), (40.0, 30.0, 1, 2));
    assert_eq!(model::hangar_item_totals(&snap, &names, "CorpSAG7"), [("Ammo".into(), 5)]);
}

#[test]
fn equivalent_items_can_split_across_types_and_empty_slots_are_not_items() {
    let snap = Snapshot {
        assets: vec![asset(1, 500, "CorpSAG4", 1, 1), asset(2, 1, "LoSlot0", 3, 1),
                     asset(3, 1, "LoSlot1", 4, 1)],
        ..Default::default()
    };
    let mut cfg = FitConfig {
        type_id: 1, count: 1,
        text: "[Hull, test]\nModule x2\n[Empty Med slot]\nNavy Cap Booster 800 x2".into(),
        ..Default::default()
    };
    let names = HashMap::from([(2, "Module".into()), (5, "Navy Cap Booster 800".into()),
                               (6, "Heavy Cap Booster II".into())]);
    let ids = HashMap::from([("module".into(), 2), ("navy cap booster 800".into(), 5),
                             ("heavy cap booster ii".into(), 6)]);
    let attrs = (2..=4).map(|id| (id, HashMap::from([(90, 3.0)]))).collect();
    let check = |cfg| DoctrineStore::evaluate(&[cfg], &snap, "CorpSAG4", &names, &ids, &attrs,
                                               &HashMap::new()).remove(0).ships.remove(0);
    let ship = check(cfg.clone());
    assert!(ship.ok && ship.cap_booster);
    assert_eq!(ship.diffs.len(), 3);
    cfg.text.push_str("\nHeavy Cap Booster II");
    assert_eq!(check(cfg).hard_count, 1);
}

#[test]
fn stacked_hulls_and_history_agree() {
    let snap = Snapshot {assets: vec![asset(1, 500, "CorpSAG4", 1, 5)], ..Default::default()};
    let mut doc = DoctrineStore::default();
    doc.configs.push(FitConfig{type_id: 1, count: 7, ..Default::default()});
    doc.push_history(&snap, "CorpSAG4", 10);
    doc.push_history(&snap, "CorpSAG4", 10);
    let result = DoctrineStore::evaluate(&doc.configs, &snap, "CorpSAG4", &HashMap::new(),
        &HashMap::new(), &HashMap::new(), &HashMap::new());
    assert_eq!(doc.history.len(), 1);
    assert_eq!(doc.history[0].counts["1"], 5);
    assert_eq!((result[0].in_hangar, result[0].missing_ships), (5, 2));
}

#[test]
fn merged_members_have_year_specific_totals_and_signed_adjustments() {
    let entries = [(1, "2025-12", 100.0), (1, "2026-01", 5.0), (1, "2026-01", -1.0),
                   (2, "2026-01", 6.0)].into_iter().map(|(payer_id, date, amount)| TaxEntry {
        payer_id, date: date.into(), amount, ref_type: "bounty_prizes".into(), ..Default::default()
    }).collect();
    let people = TaxPeople{persons: vec![Person{id:"p".into(), name:"P".into(), characters:vec![1,2]}],
                           ..Default::default()};
    let report = tax::build(&TaxArchive{entries, ..Default::default()}, &people, &HashMap::new());
    assert_eq!(report.total, 110.0);
    assert_eq!(report.persons[0].months["2026-01"].tax, 10.0);
    assert_eq!(report.persons[0].characters[0].months["2026-01"], 4.0);
}

#[test]
fn multiple_new_people_do_not_overwrite_each_other() {
    let mut persons: Vec<Person> = serde_json::from_value(json!([
        {"id":"","name":"A","characters":[1]}, {"id":"","name":"B","characters":[2]}
    ])).unwrap();
    tax::validate_people(&mut persons).unwrap();
    assert_ne!(persons[0].id, persons[1].id);
    persons[1].characters.push(1);
    assert!(tax::validate_people(&mut persons).is_err());
}

#[test]
fn callback_decodes_code_only_once() {
    assert_eq!(extract_qdoc_code("https://example.org/?code=a%2Bb%3D&state=z"), "a+b=");
    assert_eq!(extract_qdoc_code("abc"), "abc");
    assert_eq!(extract_qdoc_code("https://example.org/?othercode=bad"), "");
}

#[test]
fn excessive_quantities_cannot_wrap_to_zero() {
    let lines = fitting::parse_fit("Module x9223372036854775807\nModule");
    let mut merged = vec![];
    fitting::merge(&mut merged, &lines, 100);
    assert!(!valid_demand(&merged));
}
