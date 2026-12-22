//! Explicit finite selectors; network admission and reports stay in the req owner.
use crate::{
    Error,
    args::{self, Args, Command, Destinations, Selection},
};
use applecider::{VerifiedEvent, store::EventStore, streams::Capacity};

fn timestamp(raw: &str) -> Result<u64, &'static str> {
    if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return Err("expected unsigned decimal timestamp");
    }
    raw.parse().map_err(|_| "timestamp out of bounds")
}
pub(crate) fn parse(input: Vec<String>) -> Result<Command, &'static str> {
    let verb = input.first().ok_or("expected finite command")?.as_str();
    if !matches!(verb, "filter" | "fetch" | "count" | "profile") {
        return Err("expected finite command");
    }
    let profile = verb == "profile";
    let offline = verb == "filter";
    let (mut author, mut kind, mut limit, mut timeout, mut since, mut until) =
        (None, None, None, None, None, None);
    let mut tag = None;
    let mut replies_to = None;
    let mut relays = Destinations::default();
    let mut it = input.iter().skip(1);
    while let Some(arg) = it.next() {
        if arg == "--public-read" && !offline {
            relays.public(it.next().ok_or("--public-read requires a URL")?)?;
            continue;
        }
        if arg == "--tag" {
            if profile {
                return Err("profile does not accept selectors");
            }
            if tag.is_some() {
                return Err("at most one --tag");
            }
            let name = it.next().ok_or("missing tag name")?;
            let value = it.next().ok_or("missing tag value")?;
            if name.len() != 1 || !name.as_bytes()[0].is_ascii_alphabetic() {
                return Err("tag name must be one ASCII letter");
            }
            if value.len() > 255 {
                return Err("tag value exceeds 255 UTF-8 bytes");
            }
            tag = Some((format!("#{name}"), vec![value.clone()]));
            continue;
        }
        if profile && matches!(arg.as_str(), "--kind" | "--limit" | "--since" | "--until") {
            return Err("profile does not accept selectors");
        }
        if offline && arg == "--timeout-ms" {
            return Err("filter does not accept timeout or URLs");
        }
        let slot = match arg.as_str() {
            "--replies-to" if verb == "fetch" => Some(&mut replies_to),
            "--author" => Some(&mut author),
            "--kind" => Some(&mut kind),
            "--limit" => Some(&mut limit),
            "--timeout-ms" => Some(&mut timeout),
            "--since" => Some(&mut since),
            "--until" => Some(&mut until),
            _ => None,
        };
        if let Some(slot) = slot {
            if slot.is_some() {
                return Err("duplicate option");
            }
            *slot = Some(it.next().ok_or("missing option value")?.clone());
        } else {
            if arg.starts_with('-') {
                return Err("unknown option");
            }
            if offline {
                return Err("filter does not accept timeout or URLs");
            }
            relays.loopback(arg)?;
        }
    }
    let mut filter = if let Some(root) = replies_to {
        if author.is_some() || kind.is_some() || tag.is_some() || since.is_some() || until.is_some()
        {
            return Err("--replies-to cannot combine with other selectors");
        }
        if !args::lowercase_hex_32(&root) {
            return Err("--replies-to requires a 64-digit lowercase hex event ID");
        }
        applecider::Filter {
            kinds: Some(vec![1]),
            limit: Some(args::read_limit(limit)?),
            tags: [("#e".into(), vec![root])].into(),
            ..Default::default()
        }
    } else {
        args::selector(
            author,
            if profile { Some("0".into()) } else { kind },
            if profile { Some("1".into()) } else { limit },
        )?
    };
    filter.since = since.as_deref().map(timestamp).transpose()?;
    filter.until = until.as_deref().map(timestamp).transpose()?;
    if matches!((filter.since,filter.until),(Some(s),Some(u)) if s>u) {
        return Err("inverted time interval");
    }
    if let Some((name, values)) = tag {
        filter.tags.insert(name, values);
    }
    if offline {
        return Ok(Command::Filter(Box::new(filter)));
    }
    let timeout = args::number(&timeout.ok_or("--timeout-ms required")?, 60000)?;
    let Destinations { urls, public_read } = relays.required()?;
    Ok(Command::Request(Box::new(Args {
        selection: match verb {
            "count" => Selection::Count,
            "profile" => Selection::Profile,
            _ => Selection::Events,
        },
        live: false,
        publish: false,
        limit: filter.limit.expect("selector limit"),
        filter,
        timeout,
        urls,
        public_read,
        checkpoint_in: None,
        checkpoint_out: None,
    })))
}

pub(crate) fn select(store: &EventStore, args: &Args) -> Result<Vec<VerifiedEvent>, Error> {
    if args.selection == Selection::Profile {
        let author = args
            .filter
            .authors
            .as_ref()
            .and_then(|a| a.first())
            .ok_or("profile author missing")?;
        return Ok(store
            .profile(author)
            .and_then(|slot| slot.current())
            .cloned()
            .into_iter()
            .collect());
    }
    Ok(store
        .timeline(&args.filter, Capacity::new(args.limit)?)
        .events)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    const A: &str = "79be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798";
    fn words(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| (*s).into()).collect()
    }
    #[tokio::test]
    async fn public_read_requires_one_grant_per_finite_destination() {
        let grants = ["wss://first.example.org/", "wss://second.example.org/"];
        for extra in [vec![grants[0]], vec!["--public-read", grants[0]]] {
            let mut publish = words(&["publish", "--timeout-ms", "250"]);
            publish.extend(words(&extra));
            assert!(Args::parse(publish).is_err());
        }
        for verb in ["req", "fetch", "count", "profile"] {
            let mut base = words(&[verb, "--author", A, "--timeout-ms", "250"]);
            if verb != "profile" {
                base.extend(words(&["--kind", "1", "--limit", "2"]));
            }
            let parse = |extra: &[&str]| {
                let mut input = base.clone();
                input.extend(words(extra));
                Args::parse(input)
            };
            let Some(Command::Request(args)) =
                parse(&["--public-read", grants[0], "--public-read", grants[1]]).unwrap()
            else {
                panic!("expected finite {verb}");
            };
            assert_eq!(args.urls, grants);
            assert!(!args.live && !args.publish);
            // Never start the driver. Check exactly what the finite pool admits.
            let (pool, _network) = applecider::relay::RelayPool::new(
                crate::read_factory(&args).unwrap(),
                Default::default(),
            )
            .unwrap();
            for url in grants {
                assert!(pool.relay(url).is_ok());
            }
            assert!(pool.relay("wss://other.example.org/").is_err());
            assert!(pool.relay("ws://127.0.0.1:80/").is_err());
            assert_eq!(args.filter.authors.unwrap(), [A]);
            assert_eq!(args.filter.kinds.unwrap(), [u64::from(verb != "profile")]);
            assert_eq!(args.limit, if verb == "profile" { 1 } else { 2 });
            for invalid in [
                vec![grants[0]],
                vec!["--public-read"],
                vec!["--public-read", grants[0], grants[1]],
                vec!["--public-read", grants[0], "--public-read", grants[0]],
                vec!["--public-read", "ws://127.0.0.1:80/"],
                vec!["--public-read", "wss://127.0.0.1/"],
                vec!["--public-read", "wss://first.example.org/path"],
                vec!["--public-read", grants[0], "--live"],
                vec!["--live", "--public-read", grants[0]],
                vec!["--public-read", grants[0], "--checkpoint-in", "cache"],
            ] {
                assert!(parse(&invalid).is_err(), "{verb} {invalid:?}");
            }
            let mut many = base;
            for i in 0..9 {
                many.extend([
                    "--public-read".to_owned(),
                    format!("wss://r{i}.example.org/"),
                ]);
                assert_eq!(Args::parse(many.clone()).is_ok(), i < 8);
            }
        }
    }
    #[test]
    fn replies_to_keeps_public_scope_and_requires_fetch() {
        let mut input = words(&[
            "fetch",
            "--public-read",
            "wss://first.example.org/",
            "--limit",
            "7",
            "--timeout-ms",
            "300",
            "--replies-to",
            A,
        ]);
        let Some(Command::Request(args)) = Args::parse(input.clone()).unwrap() else {
            panic!()
        };
        assert!(args.public_read);
        assert_eq!(args.urls, ["wss://first.example.org/"]);
        assert_eq!(
            serde_json::to_value(args.filter).unwrap(),
            json!({"kinds":[1], "#e":[A], "limit":7})
        );
        for verb in ["count", "req", "profile", "publish"] {
            input[0] = verb.into();
            assert!(Args::parse(input.clone()).is_err());
        }
        assert!(filter(&["--replies-to", A]).is_err());
    }
    fn filter(extra: &[&str]) -> Result<applecider::Filter, &'static str> {
        let mut a = words(&["filter", "--author", A, "--kind", "30023", "--limit", "2"]);
        a.extend(words(extra));
        match parse(a)? {
            Command::Filter(f) => Ok(*f),
            _ => panic!("filter expected"),
        }
    }
    #[test]
    fn selector_literals_u64_and_refusals() {
        assert!(parse(vec![]).is_err());
        assert!(parse(words(&["unknown"])).is_err());
        assert_eq!(
            serde_json::to_value(
                filter(&[
                    "--since",
                    "0",
                    "--until",
                    "18446744073709551615",
                    "--tag",
                    "d",
                    ""
                ])
                .unwrap()
            )
            .unwrap(),
            json!({"authors":[A],"kinds":[30023],"limit":2,"since":0,"until":u64::MAX,"#d":[""]})
        );
        assert_eq!(
            filter(&["--tag", "E", "a,b"]).unwrap().tags["#E"],
            vec!["a,b"]
        );
        assert_eq!(
            filter(&["--tag", "e", "--public-read"]).unwrap().tags["#e"],
            ["--public-read"]
        );
        assert!(filter(&["--public-read", "wss://first.example.org/"]).is_err());
        let ok = "é".repeat(127) + "a";
        assert!(filter(&["--tag", "d", &ok]).is_ok());
        let bad = "é".repeat(128);
        assert!(filter(&["--tag", "d", &bad]).is_err());
        for bad in [
            vec!["--tag", "d", "", "--tag", "t", "x"],
            vec!["--since", "2", "--until", "1"],
            vec!["--since", "18446744073709551616"],
            vec!["--until", "-1"],
            vec!["--tag", "ab", "x"],
            vec!["--tag", "é", "x"],
            vec!["--tag", "d"],
            vec!["--limit", "3"],
            vec!["--live"],
            vec!["--checkpoint-in", "x"],
            vec!["--timeout-ms", "1"],
            vec!["ws://127.0.0.1:9/"],
        ] {
            assert!(filter(&bad).is_err(), "{bad:?}");
        }
        assert!(filter(&["--since", "0", "--until", "0"]).is_ok());
        for extra in [
            ["--kind", "0"],
            ["--limit", "1"],
            ["--since", "0"],
            ["--until", "0"],
        ] {
            let mut a = words(&[
                "profile",
                "--author",
                A,
                "--timeout-ms",
                "1",
                "ws://127.0.0.1:9/",
            ]);
            a.extend(words(&extra));
            assert!(parse(a).is_err());
        }
    }
    fn event(v: Value) -> VerifiedEvent {
        VerifiedEvent::try_from(serde_json::from_value::<applecider::Event>(v).unwrap()).unwrap()
    }
    fn request(verb: &str, author: &str, kind: &str, limit: &str) -> Args {
        let mut a = words(&[
            verb,
            "--author",
            author,
            "--timeout-ms",
            "1000",
            "ws://127.0.0.1:9/",
        ]);
        if verb != "profile" {
            a.extend(words(&["--kind", kind, "--limit", limit]));
        }
        match parse(a).unwrap() {
            Command::Request(a) => *a,
            _ => panic!("request expected"),
        }
    }
    #[test]
    fn limited_distinct_selection_and_literal_profile_tie() {
        let articles: Value =
            serde_json::from_str(include_str!("../fixtures/finite-articles.json")).unwrap();
        let mut store = EventStore::new();
        for name in ["old", "new", "new", "tie"] {
            store.insert(event(articles[name].clone()), None, 1_800_000_000);
        }
        let selected = select(&store, &request("count", A, "30023", "2")).unwrap();
        let ids: Vec<_> = selected.iter().map(|r| r.as_event().id.as_str()).collect();
        assert_eq!(
            ids,
            vec![
                "1978c8b084ebc2c4ad1357cd7a517c0e135e4116890eae3925b28004fd4a079d",
                "60123036abca8eb8c1fcceb193abd77c352481aa19a68cc537bf3942bc754f8c"
            ]
        );
        let p: Value =
            serde_json::from_str(include_str!("../fixtures/finite-profiles.json")).unwrap();
        for name in ["new", "tie", "old"] {
            store.insert(event(p[name].clone()), None, 1_800_000_000);
        }
        let selected = select(
            &store,
            &request("profile", p["new"]["pubkey"].as_str().unwrap(), "0", "1"),
        )
        .unwrap();
        assert_eq!(selected.len(), 1);
        assert_eq!(
            selected[0].as_event().id,
            "79f4c39ad1ed191ef32913d42594bf12eff95e72f593dcdedf26a83d6fbeda4c"
        );
    }
    #[test]
    fn evicted_current_profile_never_promotes_retained_history() {
        let p: Value =
            serde_json::from_str(include_str!("../fixtures/finite-profiles.json")).unwrap();
        let mut store = EventStore::new().with_event_capacity(Capacity::new(2).unwrap());
        for name in ["new", "old", "other"] {
            store.insert(event(p[name].clone()), None, 1_800_000_000);
        }
        let author = p["new"]["pubkey"].as_str().unwrap();
        assert!(
            store.profiles_of(author).next().is_some(),
            "old history remains"
        );
        assert!(
            select(&store, &request("profile", author, "0", "1"))
                .unwrap()
                .is_empty()
        );
    }
}
