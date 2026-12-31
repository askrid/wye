use proptest::prelude::*;

use super::*;

impl Pricing {
    fn cost(&self, model: &str, upstream: Option<&str>, usage: &Usage, complete: bool) -> Cost {
        self.entry(model, upstream)
            .map_or(Cost::UNKNOWN, |entry| entry.cost(usage, complete))
    }
}

fn prices(input: &str, output: &str) -> Prices {
    Prices {
        input: parse_price(input).unwrap(),
        output: parse_price(output).unwrap(),
        cache_read: Some(parse_price("0.20").unwrap()),
        cache_write: Some(parse_price("5.00").unwrap()),
        cache_write_long: Some(parse_price("8.00").unwrap()),
    }
}

fn table(entry_prices: Prices, tiers: Vec<Tier>) -> Pricing {
    Pricing {
        version: "test".into(),
        entries: vec![PriceEntry {
            models: vec![ModelPattern::parse("claude-opus-*").unwrap()].into(),
            upstreams: Box::new([]),
            prices: entry_prices,
            tiers: tiers.into(),
        }]
        .into(),
    }
}

fn usage(input: u64, output: u64) -> Usage {
    Usage {
        input_tokens: Some(input),
        output_tokens: Some(output),
        ..Usage::default()
    }
}

/// A slip in the list, such as two prices in each other's place, breaks what
/// holds at both providers.
#[test]
fn the_list_makes_sense() {
    let list = LIST.as_ref().unwrap();
    let day = list.version.strip_prefix("list-").unwrap();
    assert_eq!(undated(&format!("model-{day}")), "model");
    let page = include_str!("../../../../docs/usage.md");
    assert!(
        page.contains(&format!("`{}`", list.version)),
        "docs/usage.md names an older list"
    );

    let mut names = std::collections::HashSet::new();
    for entry in &list.entries {
        let name = entry.models[0].to_string();
        // An unknown model has no price rather than a wrong one.
        assert!(!name.contains('*'), "{name}");
        assert!(names.insert(name.clone()), "{name} is there twice");
        if name.starts_with("text-embedding-") {
            let p = entry.prices_for(0);
            assert!(p.input > 0 && p.output == 0, "{name}: {p:?}");
            continue;
        }
        let mut below = 0;
        for prompt in [0, u64::MAX] {
            let p = entry.prices_for(prompt);
            assert!(p.input >= below && p.input < p.output, "{name}: {p:?}");
            assert!(p.cache_read.is_none_or(|read| read < p.input), "{name}");
            let written = [p.cache_write.unwrap(), p.cache_write_long.unwrap()];
            assert!(p.input <= written[0] && written[0] <= written[1], "{name}");
            below = p.input + 1;
            if entry.tiers.is_empty() {
                break;
            }
        }
    }
    assert!(names.len() > 40, "{names:?}");
}

#[test]
fn own_prices_come_before_the_list() {
    let own = Pricing {
        version: "own".into(),
        entries: vec![PriceEntry {
            models: vec![ModelPattern::parse("claude-opus-*").unwrap()].into(),
            upstreams: vec!["contract".into()].into(),
            prices: prices("1.00", "2.00"),
            tiers: Box::new([]),
        }]
        .into(),
    };
    let price = |own, provider, upstream, model| {
        find(own, provider, Some(upstream), model)
            .map(|(entry, version)| (entry.prices.input, version.split('-').next().unwrap()))
    };
    let (opus, anthropic) = ("claude-opus-5-5", Provider::Anthropic);
    let own = Some(&own);
    assert_eq!(
        price(own, anthropic, "contract", opus),
        Some((1_000_000, "own"))
    );
    assert_eq!(
        price(own, anthropic, "other", opus),
        Some((4_000_000, "list"))
    );
    assert_eq!(
        price(None, anthropic, "contract", opus),
        Some((4_000_000, "list"))
    );
    assert_eq!(price(None, Provider::OpenAi, "local", "qwen3"), None);
    // AWS and Google set the prices in their clouds, and regions differ.
    for provider in [Provider::Bedrock, Provider::Vertex] {
        assert_eq!(
            price(own, provider, "contract", opus),
            Some((1_000_000, "own"))
        );
        assert_eq!(price(own, provider, "other", opus), None);
    }
}

#[test]
fn a_snapshot_has_the_price_of_its_model() {
    for (snapshot, model) in [
        ("claude-haiku-4-5-20251001", "claude-haiku-4-5"),
        ("claude-haiku-4-5@20251001", "claude-haiku-4-5"),
        ("gpt-5.5-2026-04-23", "gpt-5.5"),
        ("claude-haiku-4-5", "claude-haiku-4-5"),
        ("gpt-5.5-1", "gpt-5.5-1"),
        ("gpt-5.5-2026-04-2x", "gpt-5.5-2026-04-2x"),
        ("m\u{fc}-0000000", "m\u{fc}-0000000"),
        ("", ""),
    ] {
        assert_eq!(undated(snapshot), model);
    }
    let input = |model| {
        let (entry, _) = find(None, Provider::Anthropic, None, model).unwrap();
        entry.prices.input
    };
    assert_eq!(
        input("claude-haiku-4-5-20251001"),
        input("claude-haiku-4-5")
    );
}

#[test]
fn parses_prices_per_million_into_exact_pico_per_token() {
    assert_eq!(parse_price("4.00"), Some(4_000_000));
    assert_eq!(parse_price("0.10"), Some(100_000));
    assert_eq!(parse_price("0.000001"), Some(1));
    assert_eq!(parse_price("15"), Some(15_000_000));
    for bad in ["", ".5", "1.", "-1", "1.0000001", "1e3", "1,5", " 1"] {
        assert_eq!(parse_price(bad), None, "{bad:?}");
    }
    assert_eq!(parse_price("99999999999999999999"), None);
}

#[test]
fn usd_strings_round_trip() {
    for pico in [0, 1, 1_234_500_000, 2_000_000_000_000, u64::MAX] {
        assert_eq!(parse_usd(&Usd(pico).to_string()), Some(pico));
    }
    for bad in ["", "-1", "1.", "0.0000000000001", "x"] {
        assert_eq!(parse_usd(bad), None, "{bad:?}");
    }
}

#[test]
fn formats_usd_exactly() {
    assert_eq!(Usd(0).to_string(), "0");
    assert_eq!(Usd(1_234_500_000).to_string(), "0.0012345");
    assert_eq!(Usd(2_000_000_000_000).to_string(), "2");
    assert_eq!(Usd(1).to_string(), "0.000000000001");
}

#[test]
fn prices_tokens_cache_reads_and_writes_by_ttl() {
    let t = table(prices("4.00", "20.00"), vec![]);
    let u = Usage {
        cache_read_input_tokens: Some(1_000_000),
        cache_creation_input_tokens: Some(3_000_000),
        cache_creation_short_tokens: Some(1_000_000),
        cache_creation_long_tokens: Some(2_000_000),
        ..usage(1_000_000, 1_000_000)
    };
    // 4 + 20 + 0.20 + 5 + 2 x 8 USD.
    let cost = t.cost("claude-opus-5-5", None, &u, true);
    assert_eq!(cost.status, CostStatus::Complete);
    assert_eq!(Usd(cost.pico.unwrap()).to_string(), "45.2");
}

#[test]
fn an_unknown_ttl_split_prices_writes_high_and_is_partial() {
    let t = table(prices("4.00", "20.00"), vec![]);
    let u = Usage {
        cache_creation_input_tokens: Some(1_000_000),
        ..usage(0, 0)
    };
    let cost = t.cost("claude-opus-5-5", None, &u, true);
    assert_eq!(cost.status, CostStatus::Partial);
    assert_eq!(Usd(cost.pico.unwrap()).to_string(), "8");

    // A total the split does not cover (updated after it): the rest is of
    // unknown TTL too. 1M at 5 USD, 2M at 8 USD.
    let stale = Usage {
        cache_creation_input_tokens: Some(3_000_000),
        cache_creation_short_tokens: Some(1_000_000),
        cache_creation_long_tokens: Some(0),
        ..usage(0, 0)
    };
    let cost = t.cost("claude-opus-5-5", None, &stale, true);
    assert_eq!(cost.status, CostStatus::Partial);
    assert_eq!(Usd(cost.pico.unwrap()).to_string(), "21");
}

#[test]
fn missing_prices_and_extras_make_it_partial_never_zero() {
    let mut p = prices("0.10", "0.50");
    p.cache_read = None;
    let t = table(p, vec![]);
    let read = Usage {
        cache_read_input_tokens: Some(10),
        ..usage(10, 10)
    };
    assert_eq!(
        t.cost("claude-opus-5-5", None, &read, true).status,
        CostStatus::Partial
    );
    let tools = Usage {
        unpriced: true,
        ..usage(10, 10)
    };
    assert_eq!(
        t.cost("claude-opus-5-5", None, &tools, true).status,
        CostStatus::Partial
    );
    assert_eq!(
        t.cost("claude-opus-5-5", None, &usage(10, 10), false)
            .status,
        CostStatus::Partial
    );
    // No price for the model, or no usage: unknown, not $0.
    assert_eq!(
        t.cost("claude-haiku-5-5", None, &usage(10, 10), true),
        Cost::UNKNOWN
    );
    assert_eq!(
        t.cost("claude-opus-5-5", None, &Usage::default(), true),
        Cost::UNKNOWN
    );
}

#[test]
fn the_highest_tier_reached_prices_the_whole_request() {
    let tier = |above, input| Tier {
        above_prompt_tokens: above,
        input: Some(parse_price(input).unwrap()),
        output: None,
        cache_read: None,
        cache_write: None,
        cache_write_long: None,
    };
    let t = table(
        prices("1.00", "2.00"),
        vec![tier(100, "3.00"), tier(200, "5.00")],
    );
    let pico = |input| {
        t.cost("claude-opus-5-5", None, &usage(input, 0), true)
            .pico
            .unwrap()
    };
    assert_eq!(pico(100), 100 * 1_000_000);
    assert_eq!(pico(101), 101 * 3_000_000);
    assert_eq!(pico(201), 201 * 5_000_000);
}

#[test]
fn overflow_fails_closed() {
    let t = table(prices("1000000", "1000000"), vec![]);
    assert_eq!(
        t.cost("claude-opus-5-5", None, &usage(u64::MAX / 2, 1), true),
        Cost::UNKNOWN
    );
}

proptest! {
    /// The cost is the exact sum of tokens times prices, whenever it fits.
    /// Half the cases are small enough that the sum always fits, so the exact
    /// branch runs as often as the overflow branch.
    #[test]
    fn cost_is_the_exact_checked_sum(
        small in any::<bool>(),
        input in 0u64..1 << 40,
        output in 0u64..1 << 40,
        read in 0u64..1 << 40,
        five in 0u64..1 << 40,
        one in 0u64..1 << 40,
        price_in in 0u64..1 << 30,
        price_out in 0u64..1 << 30,
    ) {
        // Tokens under 2^26 and prices under 2^25 keep every product under
        // 2^51, so five of them sum well under 2^64.
        let (tokens, prices) = if small { ((1 << 26) - 1, (1 << 24) - 1) } else { (u64::MAX, u64::MAX) };
        let (input, output, read, five, one) =
            (input & tokens, output & tokens, read & tokens, five & tokens, one & tokens);
        let (price_in, price_out) = (price_in & prices, price_out & prices);
        let p = Prices {
            input: price_in,
            output: price_out,
            cache_read: Some(price_in / 10),
            cache_write: Some(price_in + price_in / 4),
            cache_write_long: Some(price_in * 2),
        };
        let t = table(p, vec![]);
        let u = Usage {
            input_tokens: Some(input),
            output_tokens: Some(output),
            cache_read_input_tokens: Some(read),
            cache_creation_input_tokens: Some(five + one),
            cache_creation_short_tokens: Some(five),
            cache_creation_long_tokens: Some(one),
            unpriced: false,
        };
        let want = [
            (input, p.input),
            (output, p.output),
            (read, p.cache_read.unwrap()),
            (five, p.cache_write.unwrap()),
            (one, p.cache_write_long.unwrap()),
        ]
        .iter()
        .map(|&(n, price)| u128::from(n) * u128::from(price))
        .sum::<u128>();
        let cost = t.cost("claude-opus-5-5", None, &u, true);
        match u64::try_from(want) {
            Ok(want) => {
                prop_assert_eq!(cost.pico, Some(want));
                prop_assert_eq!(cost.status, CostStatus::Complete);
            }
            Err(_) => prop_assert_eq!(cost, Cost::UNKNOWN),
        }
    }
}

#[test]
fn an_entry_scoped_to_upstreams_prices_only_their_requests() {
    let entry = |upstreams: &[&str], input: &str| PriceEntry {
        models: vec![ModelPattern::parse("claude-opus-*").unwrap()].into(),
        upstreams: upstreams.iter().map(|u| Box::from(*u)).collect(),
        prices: prices(input, "0"),
        tiers: Box::new([]),
    };
    let table = Pricing {
        version: "test".into(),
        // The unscoped entry first: the scoped one still wins for its upstream.
        entries: vec![entry(&[], "4.00"), entry(&["aws-east"], "4.40")].into(),
    };
    let one_million = usage(1_000_000, 0);
    let pico = |upstream| {
        table
            .cost("claude-opus-5-5", upstream, &one_million, true)
            .pico
    };
    assert_eq!(pico(Some("aws-east")), Some(4_400_000_000_000));
    assert_eq!(pico(Some("team-a")), Some(4_000_000_000_000));
    assert_eq!(pico(None), Some(4_000_000_000_000));
}
