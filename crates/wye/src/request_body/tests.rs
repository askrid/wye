use gateway_core::{admission::OutputCeilingError, api::Api};

use super::*;
use crate::test_body::{Client, Stalling, UNCHECKED};

async fn collect(body: RequestBody<Client>) -> Result<Bytes, BoxError> {
    body.collect().await.map(|c| c.to_bytes())
}

/// Holds `client` under an output-token ceiling of 4000, with budget to spare.
async fn hold_under_ceiling<B>(client: &mut B, api: Api) -> Box<Hold>
where
    B: Body<Data = Bytes> + Unpin,
    B::Error: Into<BoxError>,
{
    let checks = BodyChecks {
        api,
        output_ceiling: Some(4000),
        ..UNCHECKED
    };
    hold_until_model(client, &checks, &Gauge::default(), 1 << 20)
        .await
        .unwrap()
}

#[tokio::test]
async fn holds_only_until_the_model_then_replays_everything() {
    let budget = Gauge::default();
    let parts = [r#"{"model":"m","#, r#""messages":[]"#, "}"];
    let mut client = Client::of(&parts);
    let held = hold_until_model(&mut client, &UNCHECKED, &budget, 1 << 20)
        .await
        .unwrap();
    assert_eq!(held.model(), Some("m"));
    assert_eq!(budget.current(), charge(parts[0].len()));
    let body = RequestBody::after_hold(held, client);
    assert_eq!(body.size_hint().lower(), parts[0].len() as u64);
    assert_eq!(collect(body).await.unwrap(), parts.concat());
    assert_eq!(budget.current(), 0);
}

/// Every way to cut the body into up to three chunks: the spliced body
/// differs from the original only where it names its model, and the hold
/// budget ends at zero.
#[tokio::test]
async fn splicing_the_model_keeps_every_other_byte_under_any_chunking() {
    let body = r#"{"model" : "coding","stream":true,"messages":[]}"#;
    for to in [r#""model":"claude-opus-5-5""#, r#""m":1"#] {
        let want = body.replace(r#""model" : "coding""#, to);
        for a in 1..body.len() {
            for b in a..body.len() {
                let parts: Vec<&str> = [&body[..a], &body[a..b], &body[b..]]
                    .into_iter()
                    .filter(|p| !p.is_empty())
                    .collect();
                let budget = Gauge::default();
                let mut client = Client::of(&parts);
                let held = hold_until_model(&mut client, &UNCHECKED, &budget, 1 << 20)
                    .await
                    .unwrap();
                let pair = held.model_pair().unwrap();
                let mut spliced = RequestBody::after_hold(held, client);
                assert!(spliced.splice(&pair, Bytes::from(to)));
                let got = collect(spliced).await.unwrap();
                assert_eq!(got, want, "cuts at {a}, {b}");
                assert_eq!(budget.current(), 0, "cuts at {a}, {b}");
            }
        }
    }
}

/// An upstream that has `stream` in its address needs that before anything is
/// sent, and Claude Code sends it last.
#[tokio::test]
async fn holds_until_stream_is_known_where_that_is_wanted() {
    let checks = BodyChecks {
        route_reads_stream: true,
        ..UNCHECKED
    };
    let budget = Gauge::default();
    for (parts, held_whole, streams) in [
        (
            &[r#"{"model":"m","#, r#""stream":true,"#, r#""messages":[]}"#][..],
            false,
            true,
        ),
        (
            &[r#"{"stream":false,"#, r#""model":"m","#, "\"x\":1}"][..],
            false,
            false,
        ),
        (
            &[r#"{"model":"m","#, r#""messages":[]"#, "}"][..],
            true,
            false,
        ),
    ] {
        let mut client = Client::of(parts);
        let held = hold_until_model(&mut client, &checks, &budget, 1 << 20)
            .await
            .unwrap();
        assert_eq!((held.ended(), held.streams()), (held_whole, streams));
        let known: usize = parts
            .iter()
            .take(if held_whole { 3 } else { 2 })
            .map(|p| charge(p.len()))
            .sum();
        assert_eq!(budget.current(), known);
        let body = RequestBody::after_hold(held, client);
        assert_eq!(collect(body).await.unwrap(), parts.concat());
        assert_eq!(budget.current(), 0);
    }
}

#[tokio::test]
async fn a_repeated_model_later_fails_the_body() {
    let budget = Gauge::default();
    let mut client = Client::of(&[r#"{"model":"allowed","#, r#""model":"other"}"#]);
    let held = hold_until_model(&mut client, &UNCHECKED, &budget, 1 << 20)
        .await
        .unwrap();
    let error = collect(RequestBody::after_hold(held, client))
        .await
        .unwrap_err();
    assert_eq!(
        error.downcast_ref::<PolicyError>(),
        Some(&PolicyError::Repeated)
    );
}

#[tokio::test]
async fn a_late_max_tokens_above_the_limit_fails_the_body() {
    let mut client = Client::of(&[r#"{"model":"m","messages":[],"#, r#""max_tokens":9000}"#]);
    let held = hold_under_ceiling(&mut client, Api::Messages).await;
    assert_eq!(
        held.max_output_tokens(),
        None,
        "not read before the hold ended"
    );
    let error = collect(RequestBody::after_hold(held, client))
        .await
        .unwrap_err();
    let over = error.downcast_ref::<OutputCeilingError>().unwrap();
    assert_eq!((over.requested, over.limit), (Some(9000), 4000));
}

#[tokio::test]
async fn trailers_end_the_body_for_a_required_field() {
    let mut client = Client::of(&[r#"{"model":"m","#, r#""input":[]}"#])
        .with_trailers(std::future::ready(Some(Ok(http::HeaderMap::new()))));
    let held = hold_under_ceiling(&mut client, Api::Responses).await;
    let mut body = RequestBody::after_hold(held, client);
    // As hyper polls: nothing after the trailers.
    let refused = loop {
        match body.frame().await {
            Some(Ok(frame)) if frame.is_trailers() => break false,
            Some(Ok(_)) => {}
            Some(Err(e)) => break e.is::<OutputCeilingError>(),
            None => break false,
        }
    };
    assert!(
        refused,
        "a body without max_output_tokens ended with its trailers"
    );
}

/// A body sent in tiny chunks pins far more memory than its bytes: each
/// chunk counts at least [`MIN_CHUNK_CHARGE`], so the budget runs out after a
/// handful of chunks, not after millions.
#[tokio::test]
async fn tiny_chunks_count_at_least_the_minimum_charge() {
    let budget = Gauge::default();
    let bytes = r#"{"messages":[{"role":"user","content":"hi"}],"model":"m"}"#;
    let parts: Vec<&str> = (0..bytes.len()).map(|i| &bytes[i..=i]).collect();
    let mut client = Client::of(&parts);
    let error = hold_until_model(&mut client, &UNCHECKED, &budget, 8 * MIN_CHUNK_CHARGE)
        .await
        .err()
        .unwrap();
    // This body alone passes the budget, so no retry could succeed: it is
    // refused for good (413), not as an overload.
    assert!(matches!(error, HoldError::TooLarge), "{error:?}");
    assert_eq!(budget.current(), 0);

    // Ordinary chunks count their length: the same budget holds 8 KiB.
    let big = format!(r#"{{"messages":[{{"content":"{}"}}],"#, "x".repeat(4000));
    let mut client = Client(
        [big.clone(), " ".into(), r#""model":"m"}"#.into()]
            .into_iter()
            .map(Bytes::from)
            .collect(),
    );
    let held = hold_until_model(&mut client, &UNCHECKED, &budget, 8 * MIN_CHUNK_CHARGE)
        .await
        .unwrap();
    assert_eq!(held.model(), Some("m"));
    assert_eq!(budget.current(), big.len() + 2 * MIN_CHUNK_CHARGE);
}

/// A client that keeps sending a little, never reaching its model, is refused
/// and released too: each byte resets the idle timeout, so only the total ends it.
#[tokio::test(start_paused = true)]
async fn a_dripping_hold_is_refused_at_its_deadline() {
    struct Dripping(Pin<Box<tokio::time::Sleep>>, bool);
    impl Body for Dripping {
        type Data = Bytes;
        type Error = std::convert::Infallible;

        fn poll_frame(
            mut self: Pin<&mut Self>,
            cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<Option<Result<Frame<Bytes>, Self::Error>>> {
            std::task::ready!(self.0.as_mut().poll(cx));
            let next = tokio::time::Instant::now() + HOLD_IDLE_TIMEOUT - Duration::from_secs(1);
            self.0.as_mut().reset(next);
            let started = std::mem::replace(&mut self.1, true);
            let chunk: &[u8] = if started { b"1," } else { b"{\"messages\":[" };
            std::task::Poll::Ready(Some(Ok(Frame::data(Bytes::from_static(chunk)))))
        }
    }

    let budget = Gauge::default();
    let mut client = Dripping(Box::pin(tokio::time::sleep(Duration::ZERO)), false);
    let started = tokio::time::Instant::now();
    let error = hold_until_model(&mut client, &UNCHECKED, &budget, 1 << 20)
        .await
        .err()
        .unwrap();
    assert!(matches!(error, HoldError::Stalled));
    assert_eq!(started.elapsed(), HOLD_TIMEOUT);
    assert_eq!(budget.current(), 0);
}

/// A client that stops sending before its model is read is refused, and
/// what it sent is released, instead of holding its share for good.
#[tokio::test(start_paused = true)]
async fn a_stalled_hold_is_refused_and_released() {
    let budget = Gauge::default();
    let mut client = crate::test_body::Stalling(Client::of(&[r#"{"messages":["#]));
    let started = tokio::time::Instant::now();
    let error = hold_until_model(&mut client, &UNCHECKED, &budget, 1 << 20)
        .await
        .err()
        .unwrap();
    assert!(matches!(error, HoldError::Stalled));
    assert_eq!(started.elapsed(), HOLD_IDLE_TIMEOUT);
    assert_eq!(budget.current(), 0);
}

#[tokio::test]
async fn refuses_beyond_the_budget_or_the_limit() {
    // Other requests hold most of the budget: a retry may find room.
    let budget = Gauge::default();
    let max = 8 * MIN_CHUNK_CHARGE;
    let _other = {
        let mut other = budget.reserve_none();
        assert!(other.try_grow(7 * MIN_CHUNK_CHARGE, max));
        other
    };
    let mut client = Client::of(&[r#"{"messages":[], "#, r#""model":"m"}"#]);
    let error = hold_until_model(&mut client, &UNCHECKED, &budget, max)
        .await
        .err()
        .unwrap();
    assert!(matches!(error, HoldError::Overloaded), "{error:?}");
    assert_eq!(budget.current(), 7 * MIN_CHUNK_CHARGE);

    let mut client = Limited::new(
        Client::of(&[r#"{"messages":[1,2,3,4], "#, r#""model":"m"}"#]),
        10,
    );
    let error = hold_until_model(&mut client, &UNCHECKED, &Gauge::default(), 1 << 20)
        .await
        .err()
        .unwrap();
    assert!(matches!(error, HoldError::TooLarge));
}

/// Not every endpoint wants a model, so the hold ends with the body.
#[tokio::test]
async fn a_body_without_a_model_is_held_whole() {
    let mut client = Client::of(&[r#"{"input":"#, r#""a cat"}"#]);
    let held = hold_until_model(&mut client, &UNCHECKED, &Gauge::default(), 1 << 20)
        .await
        .unwrap();
    assert!(held.ended() && held.model().is_none());
    let body = RequestBody::after_hold(held, client);
    assert_eq!(collect(body).await.unwrap(), r#"{"input":"a cat"}"#);
}

#[tokio::test]
async fn responses_need_max_output_tokens_under_a_ceiling() {
    // Absent: refused when the body ends, so the request is never complete.
    let mut client = Client::of(&[r#"{"model":"m","input":[]"#, r#","stream":true}"#]);
    let held = hold_under_ceiling(&mut client, Api::Responses).await;
    let error = collect(RequestBody::after_hold(held, client))
        .await
        .unwrap_err();
    let missing = error.downcast_ref::<OutputCeilingError>().unwrap();
    assert_eq!(missing.requested, None);
    assert_eq!(
        missing.to_string(),
        "max_output_tokens is required: the output-token ceiling is 4000"
    );

    // Present and within the limit: forwarded unchanged.
    let body = [
        r#"{"model":"m","input":[],"#,
        r#""max_output_tokens":1000}"#,
    ];
    let mut client = Client::of(&body);
    let held = hold_under_ceiling(&mut client, Api::Responses).await;
    let forwarded = collect(RequestBody::after_hold(held, client))
        .await
        .unwrap();
    assert_eq!(forwarded, body.concat());

    // Anthropic's max_tokens is not the Responses field.
    let mut client = Client::of(&[r#"{"model":"m","#, r#""max_tokens":10}"#]);
    let held = hold_under_ceiling(&mut client, Api::Responses).await;
    assert!(
        collect(RequestBody::after_hold(held, client))
            .await
            .is_err()
    );
}

/// Sent with a length, such a body would be complete at the provider before
/// Wye reads its end and finds the field missing.
#[tokio::test]
async fn a_body_as_long_as_the_size_limit_has_no_length_before_its_end() {
    let body = r#"{"input":[],"model":"m"}"#;
    let mut client = Limited::new(Stalling(Client::of(&[body])), body.len());
    let held = hold_under_ceiling(&mut client, Api::Responses).await;
    assert_eq!(client.size_hint().exact(), Some(0));
    let forwarded = RequestBody::after_hold(held, client);
    assert_eq!(forwarded.size_hint().exact(), None);
    assert_eq!(forwarded.size_hint().lower(), body.len() as u64);

    // One that has ended keeps its length.
    let mut client = Limited::new(Client::of(&[body]), body.len());
    let held = hold_under_ceiling(&mut client, Api::Responses).await;
    let forwarded = RequestBody::after_hold(held, client);
    assert_eq!(forwarded.size_hint().exact(), Some(body.len() as u64));
}

#[tokio::test]
async fn a_second_object_after_the_body_aborts_the_upload() {
    // A parser that reads only the first value would never see the second
    // object's output-token field, so the ceiling could not hold.
    let mut client = Client::of(&[r#"{"model":"m","input":[]}"#, r#"{"max_output_tokens":10}"#]);
    let held = hold_under_ceiling(&mut client, Api::Responses).await;
    let error = collect(RequestBody::after_hold(held, client))
        .await
        .unwrap_err();
    assert_eq!(
        error.downcast_ref::<PolicyError>(),
        Some(&PolicyError::Malformed)
    );
}
