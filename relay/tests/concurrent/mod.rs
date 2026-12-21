use super::*;

fn concurrent() -> Value {
  let read = |filter: Value, fixture: usize| json!({"filters":[filter],"actions":[{"after_ms":0,"type":"event","fixture":fixture}]});
  json!({
    "mode":"concurrent_reads", "fixtures":capped_history()["fixtures"],
    "requests":[
      read(json!({"kinds":[1],"limit":8,"since":99,"until":104}),0),
      read(json!({"kinds":[1],"limit":8,"since":99,"until":100}),1),
      read(json!({"kinds":[1],"limit":8,"since":99,"until":99}),2)
    ],
    "independent_requests":[
      read(json!({"kinds":[1],"limit":50}),3),
      read(json!({"kinds":[0],"limit":1}),4)
    ]
  })
}

fn wire(n: usize, id: &str) -> Value {
  let filter = match n {
    1 => json!({"since":99,"until":104,"kinds":[1],"limit":8}),
    2 => json!({"since":99,"until":100,"kinds":[1],"limit":8}),
    3 => json!({"since":99,"until":99,"kinds":[1],"limit":8}),
    4 => json!({"limit":50,"kinds":[1]}),
    5 => json!({"limit":1,"kinds":[0]}),
    _ => unreachable!(),
  };
  json!(["REQ", id, filter])
}

// H2 before H1 or H3 before H2 ends the run at the first such frame.
async fn replay(order: &[usize]) -> bool {
  let valid_prefix = order.iter().enumerate().position(|(i, &n)| {
    (n == 2 && !order[..i].contains(&1)) || (n == 3 && !order[..i].contains(&2))
  });
  let count = valid_prefix.unwrap_or(5);
  let mut relay = Relay::start(concurrent()).await;
  let mut socket = relay.socket().await;
  let fixtures = capped_history();
  for (i, &n) in order[..count].iter().enumerate() {
    let id = format!("credential-secret-{i}");
    send(&mut socket, wire(n, &id)).await;
    assert_eq!(
      receive(&mut socket).await,
      json!(["EVENT", id, fixtures["fixtures"][n - 1]]),
      "{order:?}"
    );
    assert_eq!(
      relay.record().await,
      json!({"type":"REQ","seq":2*i+2,"connection":1,
      "request":i+1,"expectation":n,"filters":1,"events":0,"eose":0}),
      "{order:?}"
    );
    assert_eq!(
      relay.record().await,
      json!({"type":"EVENT","seq":2*i+3,"connection":1,
      "request":i+1,"events":1,"eose":0}),
      "{order:?}"
    );
  }
  let ok = valid_prefix.is_none();
  let records = if ok {
    let records = relay.stop(false).await;
    closed(&mut socket).await;
    records
  } else {
    send(&mut socket, wire(order[count], "credential-secret")).await;
    protocol_failure(relay, &mut socket).await
  };
  let reason = if ok { "shutdown" } else { "error" };
  assert_eq!(
    &records[1 + count * 2..],
    [
      json!({"type":"disconnect","seq":2*count+2,"connection":1,"reason":reason,
      "requests":count,"events":count,"eose":0}),
      json!({"type":"shutdown","seq":2*count+3,"connections":1,"ok":ok,
      "requests":count,"events":count,"eose":0})
    ],
    "{order:?}"
  );
  ok
}

#[tokio::test]
async fn every_order_preserves_history_and_attributes_actions() {
  let mut orders = vec![vec![]];
  for n in 1..=5 {
    let mut next = Vec::new();
    for order in orders {
      for i in 0..=order.len() {
        let mut inserted = order.clone();
        inserted.insert(i, n);
        next.push(inserted);
      }
    }
    orders = next;
  }
  assert_eq!(orders.len(), 120);
  // Independent oracle: project each order onto history and compare with H1,H2,H3.
  // A rejected run sends nothing after its first out-of-order history frame.
  let mut runs = std::collections::BTreeMap::new();
  let mut accepted = 0;
  let mut rejected = 0;
  for order in orders {
    let history: Vec<_> = order.iter().copied().filter(|&n| n <= 3).collect();
    let ok = history == [1, 2, 3];
    accepted += usize::from(ok);
    rejected += usize::from(!ok);
    let sent = if ok {
      order.len()
    } else {
      let wrong = history
        .iter()
        .zip([1, 2, 3])
        .find(|(actual, expected)| **actual != *expected)
        .unwrap()
        .0;
      order.iter().position(|n| n == wrong).unwrap() + 1
    };
    let prefix = order[..sent].to_vec();
    if let Some(previous) = runs.insert(prefix, ok) {
      assert_eq!(previous, ok);
    }
  }
  assert_eq!((accepted, rejected), (20, 100));
  assert_eq!(runs.values().filter(|&&ok| ok).count(), 20);
  assert_eq!(runs.values().filter(|&&ok| !ok).count(), 21);
  assert_eq!(runs.len(), 41);
  for (prefix, expected) in runs {
    assert_eq!(replay(&prefix).await, expected, "{prefix:?}");
  }
}

async fn invalid(value: Value) {
  let input = Input::new(&value);
  let output = timeout(WAIT, command(&input).output())
    .await
    .unwrap()
    .unwrap();
  assert_eq!(output.status.code(), Some(2));
  assert!(output.stdout.is_empty());
  assert!(!String::from_utf8_lossy(&output.stderr).contains("credential-secret"));
}

#[tokio::test]
async fn schema_bounds_and_collisions_fail_before_ready() {
  for mode in ["ordered_reads", "publication"] {
    for extension in [
      Value::Null,
      json!([]),
      concurrent()["independent_requests"].take(),
    ] {
      let mut script = example();
      script["mode"] = json!(mode);
      if mode == "publication" {
        script["publications"] = json!([]);
      }
      script["independent_requests"] = extension;
      invalid(script).await;
    }
  }
  for field in ["publications", "requests", "independent_requests"] {
    for value in [Value::Null, json!([])] {
      let mut bad = concurrent();
      bad[field] = value;
      invalid(bad).await;
    }
  }
  let mut missing = concurrent();
  missing
    .as_object_mut()
    .unwrap()
    .remove("independent_requests");
  invalid(missing).await;
  for duplicate in [wire(4, "x"), wire(3, "x")] {
    let mut bad = concurrent();
    bad["independent_requests"][1]["filters"] = json!([duplicate[2]]);
    invalid(bad).await;
  }
  let mut bad = concurrent();
  bad["independent_requests"][1]["actions"][0]["fixture"] = json!(5);
  invalid(bad).await;
  let mut bad = concurrent();
  bad["independent_requests"][0]["filters"] = json!([]);
  invalid(bad).await;
  let mut full = concurrent();
  full["requests"] = Value::Array(vec![request(json!([])); 254]);
  let records = Relay::start(full.clone()).await.stop(true).await;
  assert_eq!(records.last().unwrap()["requests"], 0);
  full["requests"]
    .as_array_mut()
    .unwrap()
    .push(request(json!([])));
  invalid(full).await;
}

#[tokio::test]
async fn literal_arrays_and_read_only_admission() {
  let mut scenario = concurrent();
  scenario["independent_requests"][0]["filters"] = json!([{"kinds":[1,2]},{"limit":50}]);
  for frame in [
    json!(["REQ","credential-secret",{"limit":50},{"kinds":[1,2]}]),
    json!(["REQ","credential-secret",{"kinds":[2,1]},{"limit":50}]),
    json!(["REQ","credential-secret",{"kinds":[1,2]},{"limit":51}]),
    json!(["REQ","credential-secret",{"kinds":[1,2]}]),
    json!(["EVENT", scenario["fixtures"][0]]),
  ] {
    let relay = Relay::start(scenario.clone()).await;
    let mut socket = relay.socket().await;
    send(&mut socket, frame).await;
    let records = protocol_failure(relay, &mut socket).await;
    assert_eq!(records.last().unwrap()["requests"], 0);
  }
  let mut relay = Relay::start(scenario).await;
  let mut socket = relay.socket().await;
  let frame = json!(["REQ","id",{"kinds":[1,2]},{"limit":50}]);
  send(&mut socket, frame.clone()).await;
  assert_eq!(relay.record().await["filters"], 2);
  assert_eq!(receive(&mut socket).await[0], "EVENT");
  send(&mut socket, json!(["CLOSE", "id"])).await;
  assert_eq!(relay.until("CLOSE").await["request"], 1);
  send(&mut socket, frame).await;
  let records = protocol_failure(relay, &mut socket).await;
  assert_eq!(records.last().unwrap()["requests"], 1);
}

#[tokio::test]
async fn consumption_survives_reconnect_but_callbacks_do_not() {
  let mut scenario = concurrent();
  scenario["requests"][0]["actions"] = json!([]);
  scenario["requests"][1]["actions"] = json!([{"type":"eose","after_ms":200}]);
  scenario["independent_requests"][0]["actions"][0]["after_ms"] = json!(100);
  scenario["independent_requests"][1]["actions"][0]["after_ms"] = json!(100);
  let mut relay = Relay::start(scenario).await;
  let mut old = relay.socket().await;
  send(&mut old, wire(1, "history")).await;
  send(&mut old, wire(4, "same")).await;
  assert_eq!(relay.record().await["expectation"], 1);
  assert_eq!(relay.record().await["expectation"], 4);
  old.close(None).await.unwrap();
  assert_eq!(relay.record().await["reason"], "peer");
  let mut socket = relay.socket().await;
  send(&mut socket, wire(5, "same")).await;
  send(&mut socket, json!(["CLOSE", "same"])).await;
  send(&mut socket, wire(2, "same")).await;
  assert_eq!(relay.record().await["expectation"], 5);
  assert_eq!(relay.record().await["type"], "CLOSE");
  assert_eq!(relay.record().await["expectation"], 2);
  assert_eq!(receive(&mut socket).await, json!(["EOSE", "same"]));
  send(&mut socket, wire(4, "new")).await;
  let records = protocol_failure(relay, &mut socket).await;
  assert_eq!(
    records.last().unwrap(),
    &json!({"type":"shutdown","seq":10,"ok":false,
    "requests":4,"connections":2,"events":0,"eose":1})
  );
}

#[tokio::test]
async fn repeated_ordered_filters_and_extra_request() {
  let mut scenario = concurrent();
  scenario["requests"][1]["filters"] = json!([wire(1, "x")[2]]);
  let mut relay = Relay::start(scenario).await;
  let mut socket = relay.socket().await;
  for (i, n) in [1, 5, 1, 3, 4].into_iter().enumerate() {
    send(&mut socket, wire(n, &i.to_string())).await;
    assert_eq!(relay.until("REQ").await["expectation"], [1, 5, 2, 3, 4][i]);
    assert_eq!(
      receive(&mut socket).await[2],
      capped_history()["fixtures"][[0, 4, 1, 2, 3][i]]
    );
  }
  send(&mut socket, wire(4, "extra")).await;
  let records = protocol_failure(relay, &mut socket).await;
  assert_eq!(records.last().unwrap()["requests"], 5);
}

#[tokio::test]
async fn numeric_and_positional_scripts_fail_before_ready() {
  for (version, script) in [
    (1, example()),
    (2, publish_script(json!([publication(ack(0, true, ""))]))),
    (3, concurrent()),
  ] {
    let mut old = script.clone();
    old["version"] = json!(version);
    invalid(old.clone()).await;
    old.as_object_mut().unwrap().remove("mode");
    invalid(old).await;

    for selector in [json!(version), script["mode"].clone()] {
      let mut fields = vec![
        selector,
        script["fixtures"].clone(),
        script["requests"].clone(),
      ];
      invalid(Value::Array(fields.clone())).await;
      fields.push(if version == 3 {
        script["independent_requests"].clone()
      } else {
        script["publications"].clone()
      });
      invalid(Value::Array(fields)).await;
    }
    for bad in [
      json!(0),
      json!(1),
      json!(2),
      json!(3),
      json!("1"),
      json!("unknown"),
      Value::Null,
    ] {
      let mut bad_script = script.clone();
      bad_script["mode"] = bad;
      invalid(bad_script).await;
    }
  }
  let mut missing = example();
  missing.as_object_mut().unwrap().remove("mode");
  invalid(missing).await;
}

#[tokio::test]
async fn ordered_and_publication_modes_keep_strict_order_and_req_fields() {
  for mode in ["ordered_reads", "publication"] {
    let mut scenario = concurrent();
    scenario["mode"] = json!(mode);
    let reads = scenario
      .as_object_mut()
      .unwrap()
      .remove("independent_requests")
      .unwrap();
    scenario["requests"] = reads;
    if mode == "publication" {
      scenario["publications"] = json!([]);
    }
    let relay = Relay::start(scenario.clone()).await;
    let mut socket = relay.socket().await;
    send(&mut socket, wire(5, "profile")).await;
    assert_eq!(
      protocol_failure(relay, &mut socket).await.last().unwrap()["requests"],
      0
    );
    let mut relay = Relay::start(scenario).await;
    let mut socket = relay.socket().await;
    for (i, n) in [4, 5].into_iter().enumerate() {
      send(&mut socket, wire(n, &i.to_string())).await;
      assert_eq!(
        relay.until("REQ").await,
        json!({"type":"REQ","seq":2*i+2,"connection":1,
        "request":i+1,"filters":1,"events":0,"eose":0})
      );
      assert_eq!(receive(&mut socket).await[0], "EVENT");
    }
    assert_eq!(relay.stop(false).await.last().unwrap()["requests"], 2);
  }
}

#[tokio::test]
async fn active_id_and_capacity_reject_unused_independent_request() {
  for count in [1, 64] {
    let mut scenario = concurrent();
    scenario["requests"] = Value::Array(vec![request(json!([])); count]);
    let mut relay = Relay::start(scenario).await;
    let mut socket = relay.socket().await;
    for i in 0..count {
      req(&mut socket, &i.to_string()).await;
      assert_eq!(relay.record().await["request"], i + 1);
    }
    let id = if count == 1 { "0" } else { "unused" };
    send(&mut socket, wire(4, id)).await;
    let records = protocol_failure(relay, &mut socket).await;
    assert_eq!(records.last().unwrap()["requests"], count);
    assert_eq!(records.last().unwrap()["events"], 0);
  }
}

#[tokio::test]
async fn changed_expectations_and_publication_in_ordered_reads_fail_before_admission() {
  for (field, n) in [("requests", 1), ("independent_requests", 4)] {
    let mut scenario = concurrent();
    scenario[field][0]["filters"][0]["limit"] = json!(9);
    let relay = Relay::start(scenario).await;
    let mut socket = relay.socket().await;
    send(&mut socket, wire(n, "credential-secret")).await;
    assert_eq!(
      protocol_failure(relay, &mut socket).await.last().unwrap()["requests"],
      0
    );
  }
  let relay = Relay::start(example()).await;
  let mut socket = relay.socket().await;
  publish(&mut socket).await;
  assert_eq!(
    protocol_failure(relay, &mut socket).await.last().unwrap()["requests"],
    0
  );
}
