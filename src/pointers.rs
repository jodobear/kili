//! Offline public pointer wire validation. Relay hints grant no network authority.
use crate::Error;
use bech32::{Bech32, Hrp, primitives::decode::CheckedHrpstring};
use nostr::prelude::{EventId, PublicKey};
use serde_json::{Value, json};

fn key(raw: &str) -> Result<Vec<u8>, Error> {
    if raw.len() != 64
        || !raw
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err("expected lowercase public key".into());
    }
    let key = PublicKey::from_hex(raw)?;
    key.xonly()?;
    Ok(key.as_bytes().to_vec())
}
fn kind(raw: &str) -> Result<Vec<u8>, Error> {
    if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return Err("expected decimal kind".into());
    }
    Ok(u32::from(raw.parse::<u16>()?).to_be_bytes().to_vec())
}
fn validate(prefix: &str, bytes: &[u8]) -> Result<Value, Error> {
    let mut value = serde_json::Map::new();
    let mut relays = Vec::new();
    let mut rest = bytes;
    while !rest.is_empty() {
        if rest.len() < 2 || rest.len() < 2 + usize::from(rest[1]) {
            return Err("truncated public pointer".into());
        }
        let (tag, size) = (rest[0], usize::from(rest[1]));
        let data = &rest[2..2 + size];
        rest = &rest[2 + size..];
        if tag == 1 {
            if relays.len() == 8 {
                return Err("too many relay hints".into());
            }
            let hint = std::str::from_utf8(data)?;
            applecider::relay::RelayIdentity::try_new(hint)?;
            relays.push(hint.to_owned());
            continue;
        }
        let (name, entry) = match (prefix, tag) {
            ("nevent", 0) => ("id", json!(EventId::from_slice(data)?.to_hex())),
            ("nprofile", 0) | ("naddr", 2) | ("nevent", 2) => {
                let public = PublicKey::from_slice(data)?;
                public.xonly()?;
                (
                    if prefix == "nevent" {
                        "author"
                    } else {
                        "pubkey"
                    },
                    json!(public.to_hex()),
                )
            }
            ("naddr", 0) => ("identifier", json!(std::str::from_utf8(data)?)),
            ("nevent" | "naddr", 3) => {
                let n = u32::from_be_bytes(data.try_into().map_err(|_| "kind must be four bytes")?);
                if n > 65535 {
                    return Err("kind out of range".into());
                }
                ("kind", json!(n))
            }
            _ => return Err("unsupported public pointer field".into()),
        };
        if value.insert(name.into(), entry).is_some() {
            return Err("duplicate public pointer field".into());
        }
    }
    let required: &[&str] = match prefix {
        "nevent" => &["id"],
        "nprofile" => &["pubkey"],
        "naddr" => &["identifier", "pubkey", "kind"],
        _ => return Err("public pointers only".into()),
    };
    if required.iter().any(|k| !value.contains_key(*k)) {
        return Err("missing public pointer field".into());
    }
    value.insert("relays".into(), json!(relays));
    Ok(Value::Object(value))
}
fn inspect(code: &str) -> Result<Value, Error> {
    if code.len() > 1023 || code.bytes().any(|b| b.is_ascii_uppercase()) {
        return Err("noncanonical or oversized public pointer".into());
    }
    let checked = CheckedHrpstring::new::<Bech32>(code)?;
    let prefix = checked.hrp().to_string();
    if !matches!(prefix.as_str(), "nevent" | "nprofile" | "naddr") {
        return Err("public pointers only".into());
    }
    let bytes: Vec<_> = checked.byte_iter().collect();
    if bech32::encode::<Bech32>(checked.hrp(), &bytes)? != code {
        return Err("noncanonical pointer padding".into());
    }
    Ok(json!({"type":"identifier", "format":prefix, "value":validate(&prefix, &bytes)?}))
}
fn preview(code: &str) -> Result<Value, Error> {
    let result = || -> Result<Value, Error> {
        let policy = inspect(code)?;
        if !matches!(policy["format"].as_str(), Some("nevent" | "naddr")) {
            return Err("lookup target required".into());
        }
        let pointer = applecider::pointer::decode(code)?;
        if pointer.has_unknown_fields {
            return Err("unsupported pointer extension".into());
        }
        Ok(
            json!({"type":"lookup-preview", "filter":pointer.target.filter(), "relay_hints":pointer.relay_hints}),
        )
    };
    result().map_err(|_| "invalid public lookup pointer; use kili id --help".into())
}

pub(super) fn execute(args: &[String]) -> Result<Value, Error> {
    if args.first().is_some_and(|verb| verb == "preview") {
        let [_, code] = args else {
            return Err("expected kili id preview POINTER; use kili id --help".into());
        };
        return preview(code);
    }
    if let [verb, code] = args
        && verb == "inspect"
    {
        return inspect(code);
    }
    let [prefix, identity, options @ ..] = args else {
        return Err("expected public pointer and identity".into());
    };
    if identity.len() > 1023 || options.len() > 20 {
        return Err("public pointer arguments exceed bounds".into());
    }
    let mut fields = match prefix.as_str() {
        "nevent" => vec![(0, EventId::from_hex(identity)?.as_bytes().to_vec())],
        "nprofile" => vec![(0, key(identity)?)],
        "naddr" => vec![(0, identity.as_bytes().to_vec())],
        _ => return Err("expected nevent, nprofile, naddr or inspect".into()),
    };
    for pair in options.chunks(2) {
        let [option, raw] = pair else {
            return Err("missing pointer option value".into());
        };
        fields.push(match option.as_str() {
            "--relay" => (1, raw.as_bytes().to_vec()),
            "--author" if prefix != "nprofile" => (2, key(raw)?),
            "--kind" if prefix != "nprofile" => (3, kind(raw)?),
            _ => return Err("invalid pointer option".into()),
        });
    }
    // Canonical field order; preserve relay order and reject singleton duplicates.
    fields.sort_by_key(|(tag, _)| *tag);
    let mut bytes = Vec::new();
    for (tag, data) in fields {
        bytes.push(tag);
        bytes.push(u8::try_from(data.len()).map_err(|_| "pointer field exceeds 255 bytes")?);
        bytes.extend(data);
    }
    validate(prefix, &bytes)?;
    let code = bech32::encode::<Bech32>(Hrp::parse(prefix)?, &bytes)?;
    if code.len() > 1023 {
        return Err("public pointer exceeds 1023 bytes".into());
    }
    Ok(json!({"type":"identifier", "format":prefix, "value":code}))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn args(values: &[&str]) -> Vec<String> {
        values.iter().map(|v| (*v).into()).collect()
    }
    #[test]
    fn reference_pointer_fields_and_order() {
        let vectors: Value =
            serde_json::from_str(include_str!("../fixtures/public-pointers.json")).unwrap();
        for row in vectors["good"].as_array().unwrap() {
            let got = inspect(row["code"].as_str().unwrap()).unwrap();
            assert_eq!(got["format"], row["decoded"]["type"]);
            assert_eq!(got["value"], row["decoded"]["data"]);
        }
        for row in vectors["bad"].as_array().unwrap() {
            assert!(inspect(row.as_str().unwrap()).is_err(), "{row}");
        }
    }
    #[test]
    fn full_pointer_size_and_secret_refusals() {
        let key = "79be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798";
        let hint = |n| {
            format!(
                "wss://example.test/{}",
                "a".repeat(n - "wss://example.test/".len())
            )
        };
        let (a, b, c) = (hint(200), hint(200), hint(190));
        let mut flags = args(&["nprofile", key, "--relay", &a, "--relay", &b, "--relay", &c]);
        let result = execute(&flags).unwrap();
        let code = result["value"].as_str().unwrap();
        assert_eq!(code.len(), 1023);
        assert_eq!(inspect(code).unwrap()["value"]["relays"], json!([a, b, c]));
        flags.last_mut().unwrap().push('a');
        assert!(execute(&flags).is_err()); // nprofile's next reachable length is 1025.
        let mut flags = args(&[
            "naddr",
            "",
            "--author",
            key,
            "--kind",
            "30023",
            "--relay",
            &hint(200),
            "--relay",
            &hint(200),
            "--relay",
            &hint(184),
        ]);
        assert!(execute(&flags).is_err()); // 632 TLV bytes encode to 1024 characters.
        flags.last_mut().unwrap().push('a');
        assert!(execute(&flags).is_err()); // 633 TLV bytes encode to 1025 characters.
        let secret = bech32::encode::<Bech32>(Hrp::parse("nsec").unwrap(), &[1; 32]).unwrap();
        assert!(inspect(&secret).is_err());
    }
    #[test]
    fn preview_boundaries_and_literal_constraints() {
        let id = [7u8; 32];
        let key =
            PublicKey::from_hex("79be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798")
                .unwrap();
        let code = |prefix: &str, bytes: &[u8]| {
            bech32::encode::<Bech32>(Hrp::parse(prefix).unwrap(), bytes).unwrap()
        };
        let mut event = vec![0, 32];
        event.extend(id);
        assert_eq!(
            preview(&code("nevent", &event)).unwrap(),
            json!({"type":"lookup-preview","filter":{"ids":["07".repeat(32)]},"relay_hints":[]})
        );
        let mut constrained = event.clone();
        constrained.extend([2, 32]);
        constrained.extend(key.as_bytes());
        constrained.extend([3, 4, 0, 0, 255, 255]);
        assert_eq!(
            preview(&code("nevent", &constrained)).unwrap()["filter"],
            json!({"ids":["07".repeat(32)],"authors":[key.to_hex()],"kinds":[65535]})
        );
        let mut ordered = event.clone();
        for hint in ["wss://z.example/", "wss://a.example/", "wss://z.example/"] {
            ordered.extend([1, hint.len() as u8]);
            ordered.extend(hint.as_bytes());
        }
        assert_eq!(
            preview(&code("nevent", &ordered)).unwrap()["relay_hints"],
            json!(["wss://z.example/", "wss://a.example/", "wss://z.example/"])
        );
        let hint = b"wss://example.test/";
        let mut eight = event.clone();
        for _ in 0..8 {
            eight.extend([1, hint.len() as u8]);
            eight.extend(hint);
        }
        assert_eq!(
            preview(&code("nevent", &eight)).unwrap()["relay_hints"]
                .as_array()
                .unwrap()
                .len(),
            8
        );
        eight.extend([1, hint.len() as u8]);
        eight.extend(hint);
        assert!(preview(&code("nevent", &eight)).is_err());
        let mut long = event.clone();
        for n in [200, 200, 191] {
            let mut text = hint.to_vec();
            text.resize(n, b'a');
            long.extend([1, n as u8]);
            long.extend(text);
        }
        let accepted = code("nevent", &long);
        assert_eq!(accepted.len(), 1023);
        assert!(preview(&accepted).is_ok());
        let oversized = accepted.clone() + "a";
        assert_eq!(oversized.len(), 1024);
        assert!(preview(&oversized).is_err());
        let mut extension = event.clone();
        extension.extend([9, 0]);
        let unknown = code("nevent", &extension);
        assert!(unknown.len() < 1023);
        assert!(preview(&unknown).is_err());
        let mut address = vec![0, 0, 2, 32];
        address.extend(key.as_bytes());
        address.extend([3, 4, 0, 0, 117, 71]);
        assert_eq!(
            preview(&code("naddr", &address)).unwrap()["filter"],
            json!({"authors":[key.to_hex()],"kinds":[30023],"#d":[""]})
        );
        let identifier = "é".repeat(127) + "a";
        assert_eq!(identifier.len(), 255);
        let mut largest = vec![0, 255];
        largest.extend(identifier.as_bytes());
        largest.extend(&address[2..]);
        assert!(preview(&code("naddr", &largest)).is_ok());
        let mut overflow = constrained.clone();
        let n = overflow.len();
        overflow[n - 4..].copy_from_slice(&[0, 1, 0, 0]);
        assert!(preview(&code("nevent", &overflow)).is_err());
        for tail in [
            vec![9, 0],
            vec![0, 32],
            vec![2, 31],
            vec![2, 32],
            vec![1, 1, 255],
        ] {
            let mut bad = event.clone();
            bad.extend(tail);
            if bad.ends_with(&[2, 31]) {
                bad.extend([0; 31]);
            } else if bad.ends_with(&[2, 32]) {
                bad.extend([255; 32]);
            }
            assert!(preview(&code("nevent", &bad)).is_err());
        }
        let mut duplicate = event.clone();
        duplicate.extend(&event);
        assert!(preview(&code("nevent", &duplicate)).is_err());
        assert!(preview(&code("nevent", &[])).is_err());
        for bad in [
            "ws://user@example.test/",
            "wss://example.test/#fragment",
            "wss://example.test/ bad",
        ] {
            let mut bytes = event.clone();
            bytes.extend([1, bad.len() as u8]);
            bytes.extend(bad.as_bytes());
            assert!(preview(&code("nevent", &bytes)).is_err());
        }
        assert!(preview(&accepted.to_uppercase()).is_err());
    }

    #[test]
    fn pointer_boundaries_and_parser_refusals() {
        let key = "79be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798";
        let mut a = args(&[
            "naddr",
            &"é".repeat(127),
            "--author",
            key,
            "--kind",
            "30023",
        ]);
        assert!(execute(&a).is_ok());
        a[1].push('a');
        assert!(execute(&a).is_ok());
        a[1].push('a');
        assert!(execute(&a).is_err());
        assert!(execute(&args(&["naddr", "", "--author", key, "--kind", "30023"])).is_ok());
        for values in [
            vec!["naddr", "x"],
            vec!["nevent", key, "--kind", "65536"],
            vec!["nevent", key, "--author", key, "--author", key],
            vec!["nprofile", key, "--kind", "1"],
            vec!["nevent", key, "--relay"],
        ] {
            assert!(execute(&args(&values)).is_err());
        }
        let mut hints = args(&["nprofile", key]);
        for _ in 0..8 {
            hints.extend(args(&["--relay", "wss://example.test/"]));
        }
        assert!(execute(&hints).is_ok());
        hints.extend(args(&["--relay", "wss://example.test/"]));
        assert!(execute(&hints).is_err());
        assert!(validate("naddr", &[0, 1, 255]).is_err());
        let mut wire_kind_overflow = vec![0, 32];
        wire_kind_overflow.extend([0; 32]);
        wire_kind_overflow.extend([3, 4, 0, 1, 0, 0]);
        assert!(validate("nevent", &wire_kind_overflow).is_err());
        assert!(execute(&args(&["nprofile", &"f".repeat(64)])).is_err());
        assert!(execute(&args(&["nevent", key, "--relay", "not a url"])).is_err());
        assert!(inspect(&"n".repeat(1025)).is_err());
        let code = execute(&args(&["nevent", key])).unwrap()["value"]
            .as_str()
            .unwrap()
            .to_owned();
        assert_eq!(
            inspect(&code).unwrap()["value"],
            json!({"id":key,"relays":[]})
        );
        assert!(inspect(&code.to_uppercase()).is_err());
        // Use the established checksum iterator to isolate nonzero padding,
        // not a corrupted checksum. Production encoding remains unchanged.
        use bech32::primitives::iter::{ByteIterExt, Fe32IterExt};
        let checked = CheckedHrpstring::new::<Bech32>(&code).unwrap();
        let payload: Vec<_> = checked.byte_iter().collect();
        let mut words: Vec<_> = payload.iter().copied().bytes_to_fes().collect();
        let last = words.last_mut().unwrap();
        *last = bech32::Fe32::try_from(last.to_u8() | 1).unwrap();
        let malformed: String = words
            .into_iter()
            .with_checksum::<Bech32>(&checked.hrp())
            .chars()
            .collect();
        assert!(
            CheckedHrpstring::new::<Bech32>(&malformed).is_ok(),
            "valid checksum witness"
        );
        assert!(inspect(&malformed).is_err(), "nonzero padding accepted");
        assert!(preview(&malformed).is_err());

        let bad = bech32::encode::<bech32::Bech32m>(
            Hrp::parse("nevent").unwrap(),
            &[0, 32].into_iter().chain([0; 32]).collect::<Vec<_>>(),
        )
        .unwrap();
        assert!(inspect(&bad).is_err());
        assert!(preview(&bad).is_err());
    }
}
