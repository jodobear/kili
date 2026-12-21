use applecider::event::{Event, Filter, VerifiedEvent};
use serde::{
  Deserialize, Deserializer,
  de::{Error, MapAccess, SeqAccess, Visitor},
};
use serde_json::Value;
use std::{fs::File, io::Read, path::Path};

// Expectations compare literal values. SDK normalization would erase explicit nulls.
#[derive(PartialEq)]
pub struct LiteralFilter(Value);

impl<'de> Deserialize<'de> for LiteralFilter {
  fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
    struct Object;
    impl<'de> Visitor<'de> for Object {
      type Value = LiteralFilter;

      fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("a filter object with unique fields")
      }

      fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut fields = serde_json::Map::new();
        while let Some((name, value)) = map.next_entry()? {
          if fields.insert(name, value).is_some() {
            return Err(A::Error::custom("duplicate filter field"));
          }
        }
        Ok(LiteralFilter(Value::Object(fields)))
      }
    }
    deserializer.deserialize_map(Object)
  }
}

pub struct ClientFrame {
  pub fields: Vec<Value>,
  pub filters: Vec<LiteralFilter>,
}

impl<'de> Deserialize<'de> for ClientFrame {
  fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
    struct Frame;
    impl<'de> Visitor<'de> for Frame {
      type Value = ClientFrame;

      fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("a client message array")
      }

      fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
        let mut fields = Vec::new();
        let mut filters = Vec::new();
        while let Some(field) = seq.next_element::<Value>()? {
          fields.push(field);
          if fields.len() == 2 && fields[0] == "REQ" {
            while let Some(filter) = seq.next_element()? {
              filters.push(filter);
            }
            break;
          }
        }
        Ok(ClientFrame { fields, filters })
      }
    }
    deserializer.deserialize_seq(Frame)
  }
}

#[derive(Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case", deny_unknown_fields)]
pub enum Scenario {
  OrderedReads {
    fixtures: Vec<Event>,
    requests: Vec<Request>,
  },
  Publication {
    fixtures: Vec<Event>,
    requests: Vec<Request>,
    publications: Vec<Publication>,
  },
  ConcurrentReads {
    fixtures: Vec<Event>,
    requests: Vec<Request>,
    independent_requests: Vec<Request>,
  },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
  pub filters: Vec<LiteralFilter>,
  pub actions: Vec<Action>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Publication {
  pub fixture: usize,
  pub actions: Vec<PublishAction>,
}

#[derive(Clone, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase", deny_unknown_fields)]
pub enum PublishAction {
  Ok {
    after_ms: u64,
    accepted: bool,
    message: String,
  },
  Disconnect {
    after_ms: u64,
  },
}
impl PublishAction {
  pub fn after_ms(&self) -> u64 {
    match self {
      Self::Ok { after_ms, .. } | Self::Disconnect { after_ms } => *after_ms,
    }
  }
}

#[derive(Clone, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase", deny_unknown_fields)]
pub enum Action {
  Event { after_ms: u64, fixture: usize },
  Eose { after_ms: u64 },
  Disconnect { after_ms: u64 },
}

#[derive(Clone)]
pub enum Reply {
  Event { fixture: usize },
  Eose,
  Disconnect,
}

impl Action {
  pub fn after_ms(&self) -> u64 {
    match self {
      Self::Event { after_ms, .. } | Self::Eose { after_ms } | Self::Disconnect { after_ms } => {
        *after_ms
      }
    }
  }
  pub fn reply(&self) -> Reply {
    match self {
      Self::Event { fixture, .. } => Reply::Event { fixture: *fixture },
      Self::Eose { .. } => Reply::Eose,
      Self::Disconnect { .. } => Reply::Disconnect,
    }
  }
}

pub struct Reads<'a> {
  ordered: &'a [Request],
  next: usize,
  independent: Vec<(usize, &'a Request)>,
}

impl<'a> Reads<'a> {
  pub fn admit(
    &mut self,
    filters: &[LiteralFilter],
    available: bool,
  ) -> Result<(usize, &'a Request), &'static str> {
    let ordered = self.ordered.get(self.next);
    if ordered.is_none() && self.independent.is_empty() {
      return Err("unexpected REQ");
    }
    const MISMATCH: &str = "REQ differs from script or active subscription bounds";
    if !available {
      return Err(MISMATCH);
    }
    if let Some(request) = ordered
      && request.filters == filters
    {
      self.next += 1;
      return Ok((self.next, request));
    }
    let index = self
      .independent
      .iter()
      .position(|(_, request)| request.filters == filters)
      .ok_or(MISMATCH)?;
    Ok(self.independent.swap_remove(index))
  }
}

impl Scenario {
  pub fn fixtures(&self) -> &[Event] {
    match self {
      Self::OrderedReads { fixtures, .. }
      | Self::Publication { fixtures, .. }
      | Self::ConcurrentReads { fixtures, .. } => fixtures,
    }
  }

  pub fn publications(&self) -> &[Publication] {
    match self {
      Self::Publication { publications, .. } => publications,
      _ => &[],
    }
  }

  fn requests(&self) -> (&[Request], &[Request]) {
    match self {
      Self::OrderedReads { requests, .. } | Self::Publication { requests, .. } => (requests, &[]),
      Self::ConcurrentReads {
        requests,
        independent_requests,
        ..
      } => (requests, independent_requests),
    }
  }

  pub fn reads(&self) -> Reads<'_> {
    let (ordered, independent) = self.requests();
    Reads {
      ordered,
      next: 0,
      independent: (ordered.len() + 1..).zip(independent).collect(),
    }
  }

  pub fn load(path: &Path) -> Result<Self, &'static str> {
    let mut bytes = Vec::new();
    File::open(path)
      .map_err(|_| "cannot open scenario")?
      .take(1_048_577)
      .read_to_end(&mut bytes)
      .map_err(|_| "cannot read scenario")?;
    if bytes.len() > 1_048_576 {
      return Err("scenario exceeds 1 MiB");
    }
    // Serde also accepts internally tagged enums as positional arrays.
    if !bytes.trim_ascii_start().starts_with(b"{") {
      return Err("invalid scenario JSON");
    }
    let scenario: Self = serde_json::from_slice(&bytes).map_err(|_| "invalid scenario JSON")?;
    let fixtures = scenario.fixtures();
    let publications = scenario.publications();
    let (ordered, independent) = scenario.requests();
    if !(1..=128).contains(&fixtures.len())
      || !(1..=256).contains(&(ordered.len() + independent.len() + publications.len()))
      || (matches!(scenario, Self::ConcurrentReads { .. })
        && (ordered.is_empty() || independent.is_empty()))
    {
      return Err("invalid scenario bounds");
    }
    for event in fixtures {
      VerifiedEvent::try_from(event.clone()).map_err(|_| "invalid signed fixture")?;
    }
    for publication in publications {
      if publication.fixture >= fixtures.len() || publication.actions.len() > 1 {
        return Err("publication exceeds bounds or unknown fixture");
      }
      for action in &publication.actions {
        if action.after_ms() > 30_000 {
          return Err("publication delay exceeds bounds");
        }
        if let PublishAction::Ok { message, .. } = action
          && message.chars().count() > 256
        {
          return Err("OK message exceeds bounds");
        }
      }
    }
    for (i, request) in independent.iter().enumerate() {
      if ordered
        .iter()
        .chain(&independent[..i])
        .any(|other| other.filters == request.filters)
      {
        return Err("ambiguous independent request");
      }
    }
    for request in ordered.iter().chain(independent) {
      if request.filters.is_empty() || request.filters.len() > 8 || request.actions.len() > 256 {
        return Err("request exceeds bounds");
      }
      for filter in &request.filters {
        Filter::deserialize(&filter.0).map_err(|_| "invalid expected filter")?;
      }
      let mut previous = 0;
      let mut disconnected = false;
      for action in &request.actions {
        if action.after_ms() < previous || action.after_ms() > 30_000 || disconnected {
          return Err("actions must be ordered, bounded, and end at disconnect");
        }
        previous = action.after_ms();
        match action.reply() {
          Reply::Event { fixture } if fixture >= fixtures.len() => {
            return Err("unknown fixture");
          }
          Reply::Disconnect => disconnected = true,
          _ => {}
        }
      }
    }
    Ok(scenario)
  }
}

#[cfg(test)]
mod tests {
  use super::{ClientFrame, Request};
  use serde_json::json;

  #[test]
  fn repeated_fields_fail_in_scripts_and_client_filters() {
    for filter in [
      r#"{"kinds":[1],"kinds":[2]}"#,
      r#"{"limit":0,"\u006cimit":1}"#,
      r#"{"authors":[],"authors":null}"#,
      r##"{"#p":[],"#p":["yes"]}"##,
      r#"{"&t":[],"\u0026t":[]}"#,
    ] {
      let script = format!(r#"{{"filters":[{{}},{filter}],"actions":[]}}"#);
      let frame = format!(r#"["REQ","s",{{}},{filter}]"#);
      assert!(
        serde_json::from_str::<Request>(&script).is_err(),
        "{script}"
      );
      assert!(
        serde_json::from_str::<ClientFrame>(&frame).is_err(),
        "{frame}"
      );
    }
  }

  #[test]
  fn alternatives_preserve_literal_nulls_and_array_order() {
    let script: Request = serde_json::from_str(
      r#"{"filters":[{"authors":null,"kinds":[1,2]},{"kinds":[2]}],"actions":[]}"#,
    )
    .unwrap();
    for (first, matches) in [
      (r#"{"kinds":[1,2],"authors":null}"#, true),
      (r#"{"kinds":[1,2]}"#, false),
      (r#"{"kinds":[2,1],"authors":null}"#, false),
    ] {
      let raw = format!(r#"["REQ","s",{first},{{"kinds":[2]}}]"#);
      let frame: ClientFrame = serde_json::from_str(&raw).unwrap();
      assert_eq!(frame.fields, [json!("REQ"), json!("s")]);
      assert_eq!(script.filters == frame.filters, matches);
    }
  }
}
