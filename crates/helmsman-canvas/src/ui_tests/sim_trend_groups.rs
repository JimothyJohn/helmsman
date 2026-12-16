//! `signal_picker::designated_groups`: the playground's signals by where
//! the project's io.map puts them, one group a device with points (in the
//! map's device order), then "Simulated", then "Other".

use helmsman_project::iomap::skim;
use proptest::prelude::*;

use crate::signal_picker::designated_groups;

fn names(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| (*s).to_string()).collect()
}

fn groups(v: &[&str], map: &str) -> Vec<(String, Vec<String>)> {
    designated_groups(&names(v), &skim(map))
}

fn shape(g: &[(String, Vec<String>)]) -> Vec<(String, Vec<&str>)> {
    g.iter()
        .map(|(k, v)| (k.to_ascii_lowercase(), v.iter().map(String::as_str).collect()))
        .collect()
}

const MAP: &str = "\
device zeta modbus-tcp 10.0.0.57:502 unit=1
device idle modbus-tcp 10.0.0.59:502 unit=1
device alpha modbus-tcp 10.0.0.58:502 unit=1
in  a1 bool alpha di:0
in  z1 bool zeta di:1
out z2 bool zeta do:0
in  bx bool box di:0
out sc int screen speed
in  sm bool sim
in  up bool module other.q
";

#[test]
fn devices_in_map_order_then_simulated_then_other() {
    let g = groups(&["a1", "z1", "free", "bx", "up", "z2", "sc", "sm"], MAP);
    assert_eq!(
        shape(&g),
        [
            ("zeta".to_string(), vec!["z1", "z2"]),
            ("alpha".to_string(), vec!["a1"]),
            ("simulated".to_string(), vec!["free", "bx", "sc", "sm"]),
            ("other".to_string(), vec!["up"]),
        ],
        "{g:?}"
    );
}

#[test]
fn nothing_gives_no_groups() {
    let none: Vec<(String, Vec<String>)> = Vec::new();
    assert_eq!(groups(&[], MAP), none);
    assert_eq!(groups(&[], ""), none);
}

#[test]
fn with_no_map_every_point_is_simulated() {
    assert_eq!(
        shape(&groups(&["b", "a"], "")),
        [("simulated".to_string(), vec!["b", "a"])]
    );
}

#[test]
fn a_device_with_no_point_listed_has_no_group() {
    let g = groups(&["z1"], MAP);
    assert_eq!(shape(&g), [("zeta".to_string(), vec!["z1"])]);
}

#[test]
fn a_name_matches_its_map_line_in_any_case_and_keeps_its_own_spelling() {
    let g = groups(&["A1", "Z1", "Up"], MAP);
    assert_eq!(
        shape(&g),
        [
            ("zeta".to_string(), vec!["Z1"]),
            ("alpha".to_string(), vec!["A1"]),
            ("other".to_string(), vec!["Up"]),
        ]
    );
    let g = groups(
        &["part_in"],
        "device d modbus-tcp 1.2.3.4:502 unit=1\nin PART_IN bool d di:0\n",
    );
    assert_eq!(shape(&g), [("d".to_string(), vec!["part_in"])]);
}

#[test]
fn a_map_that_does_not_read_leaves_the_points_simulated() {
    let g = groups(&["x"], "this is not a map\n\u{0}\u{202e}device\n");
    assert_eq!(shape(&g), [("simulated".to_string(), vec!["x"])]);
}

proptest! {
    /// Every point lands in exactly one group, each group keeps the order
    /// the points were listed in, no group is empty, and the devices come
    /// in the map's order ahead of Simulated and Other.
    #[test]
    fn groups_partition_the_points(
        place in proptest::collection::vec(0usize..7, 0..24),
        order in Just(vec!["d0", "d1", "d2"]).prop_shuffle(),
    ) {
        use std::fmt::Write as _;
        let mut map = String::new();
        for d in &order {
            let _ = writeln!(map, "device {d} modbus-tcp 10.0.0.1:502 unit=1");
        }
        let mut pts = Vec::new();
        for (k, p) in place.iter().enumerate() {
            let n = format!("p{k}");
            match p {
                0..=2 => { let _ = writeln!(map, "in {n} bool d{p} di:{k}"); }
                3 => { let _ = writeln!(map, "in {n} bool box di:{k}"); }
                4 => { let _ = writeln!(map, "in {n} bool module m.q{k}"); }
                5 => { let _ = writeln!(map, "out {n} bool screen s{k}"); }
                _ => {}
            }
            pts.push(n);
        }
        let g = designated_groups(&pts, &skim(&map));
        let mut all: Vec<&String> = g.iter().flat_map(|(_, v)| v).collect();
        prop_assert_eq!(all.len(), pts.len(), "{:?}", g);
        all.sort();
        all.dedup();
        prop_assert_eq!(all.len(), pts.len(), "a point in two groups: {:?}", g);
        for (k, v) in &g {
            prop_assert!(!v.is_empty(), "empty group {}", k);
            let at: Vec<usize> = v.iter().map(|n| pts.iter().position(|p| p == n).unwrap()).collect();
            prop_assert!(at.windows(2).all(|w| w[0] < w[1]), "{} out of order: {:?}", k, v);
        }
        let keys: Vec<String> = g.iter().map(|(k, _)| k.to_ascii_lowercase()).collect();
        let want: Vec<String> = order
            .iter()
            .map(|d| (*d).to_string())
            .filter(|d| place.iter().any(|p| format!("d{p}") == *d))
            .chain(place.iter().any(|p| matches!(p, 3 | 5 | 6)).then(|| "simulated".to_string()))
            .chain(place.contains(&4).then(|| "other".to_string()))
            .collect();
        prop_assert_eq!(keys, want, "{:?}", g);
    }
}
