use super::*;
use crate::config::Config;

/// A route with one upstream per `(id, extra lines)`.
fn route_with(upstreams: &[(&str, &str)]) -> Route {
    let mut toml = String::new();
    for (id, extra) in upstreams {
        toml.push_str(&format!(
            "[[upstreams]]\nprovider = \"anthropic\"\nid = \"{id}\"\n{extra}\n\
             base_url = \"https://api.anthropic.com\"\nprovider_key = {{ env = \"K\" }}\n"
        ));
    }
    Config::from_toml_str(&toml)
        .unwrap()
        .routes
        .anthropic
        .unwrap()
}

/// A route with one upstream per `(id, weight)`.
fn route(upstreams: &[(&str, u32)]) -> Route {
    let weights: Vec<_> = upstreams
        .iter()
        .map(|(_, w)| format!("weight = {w}"))
        .collect();
    let lines: Vec<_> = upstreams
        .iter()
        .zip(&weights)
        .map(|((id, _), w)| (*id, w.as_str()))
        .collect();
    route_with(&lines)
}

/// The upstreams that serve `model`, in the order `key` tries them.
fn order(route: &Route, key: &str, model: Option<&str>) -> Vec<usize> {
    let ranking = route.rank(key.as_bytes(), model);
    ranking.map_or(Vec::new(), |r| r.iter().collect())
}

/// The first upstream of `key`, on a route that does not read the model.
fn pick(route: &Route, key: &str) -> usize {
    order(route, key, None)[0]
}

fn picks(route: &Route, keys: usize) -> Vec<usize> {
    (0..keys)
        .map(|i| pick(route, &format!("session-{i}")))
        .collect()
}

#[test]
fn one_upstream_takes_everything() {
    let route = route(&[("a", 5)]);
    assert!(picks(&route, 100).iter().all(|&i| i == 0));
}

#[test]
fn shares_follow_weights() {
    let route = route(&[("a", 1), ("b", 2), ("c", 1)]);
    let keys = 40_000;
    let mut counts = [0usize; 3];
    for i in picks(&route, keys) {
        counts[i] += 1;
    }
    for (count, expected) in counts.into_iter().zip([0.25, 0.5, 0.25]) {
        let share = count as f64 / keys as f64;
        assert!((share - expected).abs() < 0.015, "{counts:?}");
    }
}

#[test]
fn adding_an_upstream_moves_keys_only_to_it() {
    let before = picks(&route(&[("a", 1), ("b", 1)]), 5_000);
    let after = picks(&route(&[("a", 1), ("b", 1), ("c", 1)]), 5_000);
    let mut moved = 0;
    for (old, new) in before.iter().zip(&after) {
        if old != new {
            assert_eq!(*new, 2, "a key moved between existing upstreams");
            moved += 1;
        }
    }
    // About a third moves to the new upstream.
    assert!((1_400..1_950).contains(&moved), "{moved}");
}

#[test]
fn removing_an_upstream_moves_only_its_keys() {
    let before = picks(&route(&[("a", 1), ("b", 1), ("c", 1)]), 5_000);
    let after = picks(&route(&[("a", 1), ("c", 1)]), 5_000);
    for (old, new) in before.iter().zip(&after) {
        match old {
            0 => assert_eq!(*new, 0),
            2 => assert_eq!(*new, 1),
            _ => {}
        }
    }
}

#[test]
fn choice_depends_on_ids_not_order() {
    let ab = picks(&route(&[("a", 1), ("b", 1)]), 1_000);
    let ba = picks(&route(&[("b", 1), ("a", 1)]), 1_000);
    for (x, y) in ab.iter().zip(&ba) {
        assert_eq!(*x, 1 - *y);
    }
}

/// Replicas running different Wye versions must agree during a rolling
/// update: changing the hash or the scoring moves every session.
#[test]
fn choice_is_pinned_across_versions() {
    let route = route(&[("team-a", 1), ("team-b", 1), ("team-c", 2)]);
    let got: Vec<usize> = [
        "",
        "alice",
        "bob",
        "carol",
        "dave",
        "8f2b3c1e-0d6a-4f7e-9b1a-2c3d4e5f6a7b",
        "svc-ci",
    ]
    .iter()
    .map(|key| pick(&route, key))
    .collect();
    assert_eq!(got, PINNED);
}
const PINNED: [usize; 7] = [0, 2, 2, 2, 2, 2, 2];

#[test]
fn the_ranking_holds_every_upstream_once() {
    let route = route(&[("a", 1), ("b", 2), ("c", 1), ("d", 1)]);
    for i in 0..500 {
        let mut ranking = order(&route, &format!("session-{i}"), None);
        ranking.sort_unstable();
        assert_eq!(ranking, [0, 1, 2, 3]);
    }
}

#[test]
fn failover_moves_to_the_next_ranked_upstream_not_the_next_in_config() {
    // Without a's share, its keys spread over b and c by their weights.
    let all = route(&[("a", 1), ("b", 1), ("c", 1)]);
    let without_a = route(&[("b", 1), ("c", 1)]);
    for i in 0..500 {
        let key = format!("session-{i}");
        let ranking = order(&all, &key, None);
        if ranking[0] == 0 {
            // The second choice is where the key would go if a left.
            assert_eq!(ranking[1] - 1, pick(&without_a, &key), "{key}");
        }
    }
}

#[test]
fn standbys_come_after_the_others_in_config_order() {
    let standby = "standby = true";
    let sharing = |route: &Route| route.rank(b"", None).unwrap().sharing();
    let route = route_with(&[("first", ""), ("second", standby), ("third", standby)]);
    assert_eq!(sharing(&route), 1);
    for key in ["", "s-1", "alice"] {
        assert_eq!(order(&route, key, None), [0, 1, 2]);
    }
    // The others share keys as if the standbys were not there, and a
    // standby written first still comes last.
    let mixed = route_with(&[("s", standby), ("a", ""), ("b", ""), ("t", standby)]);
    let alone = route_with(&[("a", ""), ("b", "")]);
    assert_eq!(sharing(&mixed), 2);
    for i in 0..500 {
        let key = format!("session-{i}");
        let ranking = order(&mixed, &key, None);
        let shared: Vec<usize> = order(&alone, &key, None).iter().map(|i| i + 1).collect();
        assert_eq!(ranking[..2], shared[..], "{key}");
        assert_eq!(ranking[2..], [0, 3], "{key}");
    }
}

/// What serves each model, by upstream id: with a list, the models it lists;
/// without one, those that no other upstream lists.
#[test]
fn the_model_decides_which_upstreams_serve() {
    let standby = "standby = true";
    let qwen = "models = [\"qwen3*\"]";
    let check = |upstreams: &[(&str, &str)], expected: &[(&str, &[&str])]| {
        let route = route_with(upstreams);
        for (model, ids) in expected {
            let got: Vec<&str> = order(&route, "s-1", Some(model))
                .iter()
                .map(|&i| upstreams[i].0)
                .collect();
            assert_eq!(got, *ids, "{model} of {upstreams:?}");
        }
    };
    check(
        &[("cloud", ""), ("aws", standby), ("local", qwen)],
        &[
            ("claude-opus-5-6", &["cloud", "aws"]),
            // What stays on this machine does not fail over to the cloud.
            ("qwen3:0.6b", &["local"]),
            ("qwen", &["cloud", "aws"]),
        ],
    );
    // A standby's list says what it can stand in for. It takes no model from
    // the others.
    let some = "standby = true\nmodels = [\"gpt-*\"]";
    check(
        &[("openai", ""), ("router", some)],
        &[("gpt-6", &["openai", "router"]), ("o9", &["openai"])],
    );
    // Only what they list, with nobody for the rest.
    check(
        &[("cloud", "models = [\"claude-*\"]"), ("local", qwen)],
        &[
            ("claude-opus-5-6", &["cloud"]),
            ("qwen3:0.6b", &["local"]),
            ("gpt-6", &[]),
        ],
    );
    // A standby serves by itself what no other upstream does.
    check(
        &[("cloud", "models = [\"claude-*\"]"), ("router", standby)],
        &[("claude-opus-5-6", &["cloud"]), ("glm-5", &["router"])],
    );
}

/// What one request stores, the next one has to find, also through another
/// replica: one upstream takes them all, and no other is tried after it.
#[test]
fn requests_whose_model_is_unknown_go_to_one_upstream() {
    let (standby, listed) = ("standby = true", "models = [\"claude-*\"]");
    for (upstreams, expected) in [
        (&[("a", ""), ("b", "")][..], "a"),
        (
            &[("a", standby), ("b", listed), ("c", ""), ("d", "")][..],
            "c",
        ),
        (&[("a", standby), ("b", listed), ("c", listed)][..], "b"),
    ] {
        let route = route_with(upstreams);
        let fixed = route.fixed().unwrap();
        assert_eq!(upstreams[fixed.first()].0, expected, "{upstreams:?}");
        assert!(!fixed.fails_over(), "{upstreams:?}");
        // A route that picks by the model and gets none does the same.
        for key in ["s-1", "s-2", "s-3"] {
            let all: Vec<usize> = fixed.iter().collect();
            assert_eq!(order(&route, key, None) == all, route.reads_model());
        }
    }
}

#[test]
fn a_list_moves_no_session_between_the_upstreams_that_serve_it() {
    let lists = "models = [\"m*\"]";
    let heavy = "models = [\"m*\"]\nweight = 3";
    let mixed = route_with(&[("x", ""), ("a", lists), ("b", heavy), ("c", lists)]);
    let alone = route_with(&[("a", ""), ("b", "weight = 3"), ("c", "")]);
    for i in 0..500 {
        let key = format!("session-{i}");
        let expected: Vec<usize> = order(&alone, &key, None).iter().map(|i| i + 1).collect();
        assert_eq!(order(&mixed, &key, Some("m1")), expected, "{key}");
    }
}

/// Every pair of lists, each with either of the two a standby: they share a
/// model exactly when a request can have both.
#[test]
fn upstreams_share_a_model_when_a_request_can_have_both() {
    let lists = [
        "",
        "models = [\"a\"]",
        "models = [\"b\", \"a\"]",
        "models = [\"ab*\"]",
        "models = [\"a*\"]",
        "models = [\"*\"]",
    ];
    for a in lists {
        for b in lists {
            for (standby_a, standby_b) in [(false, false), (true, false), (false, true)] {
                let upstreams = [
                    ("a", format!("standby = {standby_a}\n{a}")),
                    ("b", format!("standby = {standby_b}\n{b}")),
                ];
                let route = route_with(&upstreams.each_ref().map(|(id, l)| (*id, l.as_str())));
                let both = ["a", "b", "ab", "c"]
                    .iter()
                    .any(|model| order(&route, "", Some(model)).len() == 2);
                let [first, second] = route.upstreams() else {
                    unreachable!()
                };
                assert_eq!(share_a_model(first, second), both, "{upstreams:?}");
                assert_eq!(share_a_model(second, first), both, "{upstreams:?}");
            }
        }
    }
}

#[test]
fn several_upstreams_fail_over_and_one_cannot() {
    let fails_over = |upstreams: &[(&str, &str)]| {
        let route = route_with(upstreams);
        route.rank(b"", None).unwrap().fails_over()
    };
    assert!(fails_over(&[("a", ""), ("b", "")]));
    assert!(fails_over(&[("a", ""), ("b", "standby = true")]));
    assert!(!fails_over(&[("a", "")]));
    assert_eq!(
        FailoverReason::of_status(429),
        Some(FailoverReason::RateLimited)
    );
    assert_eq!(
        FailoverReason::of_status(529),
        Some(FailoverReason::Overloaded)
    );
    // A 500 may already have been processed and billed.
    assert_eq!(FailoverReason::of_status(500), None);
    let parse = |extra: &str| {
        let toml = format!(
            "[[upstreams]]\nprovider = \"anthropic\"\nid = \"a\"\n{extra}\nprovider_key = {{ env = \"K\" }}\n\
             [[upstreams]]\nprovider = \"anthropic\"\nid = \"b\"\nprovider_key = {{ env = \"K\" }}\n"
        );
        Config::from_toml_str(&toml)
            .map(|_| ())
            .unwrap_err()
            .to_string()
    };
    // Failover is not configured: two upstreams have it.
    for field in ["failover = [\"429\"]", "failover_max_body_bytes = 10"] {
        assert!(parse(field).contains("unknown field"), "{field}");
    }
    // Selection is not configured either: standby is per upstream.
    assert!(parse("select = \"ordered\"").contains("unknown field"));
}

#[test]
fn the_unit_is_never_zero_or_one() {
    for hash in [0, 1, u64::MAX >> 1, u64::MAX - 1, u64::MAX] {
        let u = super::unit(hash);
        assert!(u > 0.0 && u < 1.0, "{hash}: {u}");
    }
}

#[test]
fn sampling_is_deterministic_and_proportional() {
    let ids: Vec<String> = (0..10_000).map(|i| format!("session-{i}")).collect();
    let count = |percent| {
        ids.iter()
            .filter(|id| sampled(Some(id.as_bytes()), percent))
            .count()
    };
    assert_eq!(count(100), 10_000);
    let ten = count(10);
    assert!((800..1_200).contains(&ten), "{ten}");
    // A session sampled at a lower rate stays sampled at a higher one.
    assert!(
        ids.iter()
            .all(|id| !sampled(Some(id.as_bytes()), 10) || sampled(Some(id.as_bytes()), 50))
    );
    assert!(sampled(None, 100));
    assert!(!sampled(None, 99));
}
