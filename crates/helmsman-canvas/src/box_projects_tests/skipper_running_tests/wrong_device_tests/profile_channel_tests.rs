//! Card `handwritten-profile-channel-check` (Nick, 2026-12-13, "refuse it
//! too"), at the page: a hand-written `profile=moxa-e1213` device line is
//! checked against the profile's channels like a library device is. A point
//! on a channel it lacks, or a profile there is not, is refused by name at
//! Deploy and at the deploy sheet, and the Skipper is sent nothing and
//! io.map is as it was. The rules are in `crate::skipper_map_tests`.

use super::*;

const NEW_LINE: &str = "device rio enip-io 192.168.33.61 profile=moxa-e1213 rpi_ms=100\n";

#[test]
fn a_typo_past_the_profiles_channels_is_refused_before_anything_is_sent() {
    let cases: Vec<(String, String, Vec<&str>)> = vec![
        (
            "an output past the end on the Skipper's own device".into(),
            "out lamp bool iologik_e1213 do:99 safe=false\n".to_string(),
            vec!["lamp", "iologik_e1213", "do:99", "no channel"],
        ),
        (
            "an output at 8 on the Skipper's own device".into(),
            "out lamp bool iologik_e1213 do:8 safe=false\n".to_string(),
            vec!["lamp", "iologik_e1213", "do:8", "no channel"],
        ),
        (
            "an input at 12 on the Skipper's own device".into(),
            "in  sw bool iologik_e1213 di:12\n".to_string(),
            vec!["sw", "iologik_e1213", "di:12", "no channel"],
        ),
        (
            "an output past the end on a new device".into(),
            format!("{NEW_LINE}out lamp bool rio do:99 safe=false\n"),
            vec!["lamp", "rio", "do:99", "no channel"],
        ),
        (
            "an input past the end on a new device".into(),
            format!("{NEW_LINE}in  sw bool rio di:99\n"),
            vec!["sw", "rio", "di:99", "no channel"],
        ),
        (
            "a profile there is not".into(),
            "device rio enip-io 192.168.33.61 profile=nosuch rpi_ms=100\nin  sw bool rio di:0\n".into(),
            vec!["rio", "nosuch", "moxa-e1213", "profile="],
        ),
    ];
    let cases: Vec<Case> = cases
        .iter()
        .map(|(what, map, words)| {
            let map: &'static str = Box::leak(format!("{BENCH}{map}").into_boxed_str());
            let what: &'static str = Box::leak(what.clone().into_boxed_str());
            let words: &'static [&'static str] = Box::leak(words.clone().into_boxed_slice());
            (what, BENCH, map, words, false)
        })
        .collect();
    none_wrong(&refused_by_deploy(&cases), cases.len());
    none_wrong(&refused_by_sheet(&cases), cases.len());
}

/// The refusal says what was not done and that nothing was sent: the
/// engineer need not wonder whether the Skipper changed.
#[test]
fn the_refusal_says_nothing_was_sent() {
    for map in [
        format!("{BENCH}{NEW_LINE}out lamp bool rio do:99 safe=false\n"),
        format!("{BENCH}device rio enip-io 192.168.33.61 profile=nosuch rpi_ms=100\nin  sw bool rio di:0\n"),
    ] {
        let b = Bench::new();
        let jar = Jar::default();
        let (mut h, mut sk) = page_for(&b, &jar, BENCH, &map, &program(&map));
        h.bv().projects.deploy();
        steps(&b, &jar, &mut sk, &mut h, 30);
        h.wait(0.3);
        let Deploy::Failed(why) = h.bv().projects.deploy.clone() else {
            panic!("not refused: {map}");
        };
        let low = why.to_lowercase();
        assert!(
            low.contains("not deployed") || low.contains("nothing was sent"),
            "says what was not done: {why}"
        );
        assert!(
            sk.calls.iter().all(|q| !deploys_something(q)),
            "sent: {:?}",
            sk.calls
                .iter()
                .map(|q| format!("{} {}", q.method, q.url))
                .collect::<Vec<_>>()
        );
    }
}

/// The edge of the profile, and lines the check must leave alone, go on to
/// the Skipper as they did.
#[test]
fn the_last_channels_and_lines_with_no_profile_are_not_refused() {
    for (what, extra) in [
        ("the last output", format!("{NEW_LINE}out lamp bool rio do:7 safe=false\n")),
        ("the last input", format!("{NEW_LINE}in  sw bool rio di:11\n")),
        (
            "a library device by its profile",
            "device IO device:moxa-iologik-e1213 192.168.33.61\nout lamp bool IO ch:DO-07 safe=false\n".into(),
        ),
        (
            "raw assembly with no profile",
            "device drv2 enip-io 192.168.33.62 config=1 o2t=112:36 t2o=100:16 rpi_ms=20\nout lamp int drv2 out:30:u8\n".into(),
        ),
    ] {
        let map = format!("{BENCH}{extra}");
        let (deploy, kept, _) = placed(BENCH, &map, &program(&map));
        assert!(deploy.busy(), "{what}: {deploy:?}");
        assert_eq!(kept, map, "{what}: io.map keeps the project's lines");
    }
}

/// An old project with such a typo still opens: its files are as saved, on
/// the page and on the box, and nothing is refused until Deploy to a Skipper.
#[test]
fn a_saved_project_with_the_typo_still_opens_untouched() {
    let map = format!("{BENCH}{NEW_LINE}out lamp bool rio do:99 safe=false\n");
    let b = Bench::new();
    let jar = Jar::default();
    let (mut h, _sk) = page_for(&b, &jar, BENCH, &map, &program(&map));
    h.wait(0.3);
    let deploy = h.bv().projects.deploy.clone();
    assert!(
        !matches!(deploy, Deploy::Failed(_)),
        "refused before any Deploy: {deploy:?}"
    );
    assert_eq!(text_of(&h.bv().projects, "io.map"), map);
    assert_eq!(box_map(&b, "first_time"), map);
}
