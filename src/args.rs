use applecider::{
    Filter,
    relay::{ReadRelayFactory, RelayIdentity},
};

pub enum Command {
    Help(&'static str),
    Offline(Vec<String>),
    Schedule(Vec<String>),
    Serve(std::path::PathBuf),
    Request(Box<Args>),
    Filter(Box<Filter>),
    Verify { jsonl: bool },
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Selection {
    Events,
    Count,
    Profile,
}

pub struct Args {
    pub selection: Selection,
    pub live: bool,
    pub publish: bool,
    pub filter: Filter,
    pub limit: usize,
    pub timeout: u64,
    pub urls: Vec<String>,
    pub public_read: bool,
    pub checkpoint_in: Option<std::path::PathBuf>,
    pub checkpoint_out: Option<std::path::PathBuf>,
}

impl Args {
    pub fn parse(args: Vec<String>) -> Result<Option<Command>, &'static str> {
        if args == ["--help"] || args == ["-h"] {
            return Ok(None);
        }
        if let Some(text) = crate::help::command(&args) {
            return Ok(Some(Command::Help(text)));
        }
        if matches!(
            args.first().map(String::as_str),
            Some("id" | "draft" | "thread")
        ) {
            return Ok(Some(Command::Offline(args)));
        }
        if args.first().map(String::as_str) == Some("serve") {
            return match args.as_slice() {
                [_, flag, path]
                    if flag == "--scenario" && !path.is_empty() && !path.starts_with('-') =>
                {
                    Ok(Some(Command::Serve(path.into())))
                }
                _ => Err("expected serve --scenario PATH; use serve --help"),
            };
        }
        if args.first().map(String::as_str) == Some("verify") {
            return match args.as_slice() {
                [_] => Ok(Some(Command::Verify { jsonl: false })),
                [_, flag] if flag == "--jsonl" => Ok(Some(Command::Verify { jsonl: true })),
                _ => Err("expected verify [--jsonl]; use --help"),
            };
        }
        if args.first().map(String::as_str) == Some("schedule") {
            return Ok(Some(Command::Schedule(args.into_iter().skip(1).collect())));
        }
        if matches!(
            args.first().map(String::as_str),
            Some("filter" | "fetch" | "count" | "profile")
        ) {
            return crate::finite::parse(args).map(Some);
        }
        let publish = args.first().map(String::as_str) == Some("publish");
        if !publish && args.first().map(String::as_str) != Some("req") {
            return Err(
                "expected req, filter, fetch, count, profile, publish, verify, schedule, serve, id, draft or thread; use --help",
            );
        }
        let (mut author, mut kind, mut limit, mut timeout) = (None, None, None, None);
        let (mut checkpoint_in, mut checkpoint_out) = (None, None);
        let mut relays = Destinations::default();
        let mut live = false;
        let mut it = args.into_iter().skip(1);
        while let Some(arg) = it.next() {
            if arg == "--public-read" && !publish {
                relays.public(&it.next().ok_or("--public-read requires a URL")?)?;
                continue;
            }
            if arg == "--live" {
                if publish || live {
                    return Err("duplicate option");
                }
                live = true;
                continue;
            }
            let slot = match arg.as_str() {
                "--checkpoint-in" => Some(&mut checkpoint_in),
                "--checkpoint-out" => Some(&mut checkpoint_out),
                "--author" => Some(&mut author),
                "--kind" => Some(&mut kind),
                "--limit" => Some(&mut limit),
                "--timeout-ms" => Some(&mut timeout),
                _ => None,
            };
            if publish && matches!(arg.as_str(), "--author" | "--kind" | "--limit") {
                return Err("unknown publication option");
            }
            if let Some(slot) = slot {
                if slot.is_some() {
                    return Err("duplicate option");
                }
                *slot = Some(it.next().ok_or("missing option value")?);
            } else {
                if arg.starts_with('-') {
                    return Err("unknown option");
                }
                relays.loopback(&arg)?;
            }
        }
        if checkpoint_in.is_some() || checkpoint_out.is_some() {
            if !cfg!(unix) || publish || !live {
                return Err("checkpoints require Unix req --live");
            }
            if checkpoint_in.as_deref() == Some("") || checkpoint_out.as_deref() == Some("") {
                return Err("checkpoint path required");
            }
        }
        let timeout = number(&timeout.ok_or("--timeout-ms required")?, 60000)?;
        let Destinations { urls, public_read } = relays.required()?;
        if live && public_read {
            return Err("--public-read requires a finite read");
        }
        if publish {
            return Ok(Some(Command::Request(Box::new(Self {
                selection: Selection::Events,
                live: false,
                publish,
                filter: Filter::default(),
                limit: 1,
                timeout,
                urls,
                public_read: false,
                checkpoint_in: None,
                checkpoint_out: None,
            }))));
        }
        let filter = selector(author, kind, limit)?;
        let limit = filter.limit.expect("selector supplies a limit");
        Ok(Some(Command::Request(Box::new(Self {
            selection: Selection::Events,
            live,
            publish,
            filter,
            limit,
            timeout,
            urls,
            public_read,
            checkpoint_in: checkpoint_in.map(Into::into),
            checkpoint_out: checkpoint_out.map(Into::into),
        }))))
    }
}

pub(crate) fn lowercase_hex_32(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub(crate) fn read_limit(limit: Option<String>) -> Result<usize, &'static str> {
    Ok(number(&limit.ok_or("--limit required")?, 1000)? as usize)
}

pub(crate) fn selector(
    author: Option<String>,
    kind: Option<String>,
    limit: Option<String>,
) -> Result<Filter, &'static str> {
    let author = author.ok_or("--author required")?;
    if !lowercase_hex_32(&author) {
        return Err("author must be 64 lowercase hex digits");
    }
    let kind = kind.ok_or("--kind required")?;
    if kind.is_empty() || !kind.bytes().all(|b| b.is_ascii_digit()) {
        return Err("kind must be decimal 0..=65535");
    }
    let kind = kind
        .parse::<u16>()
        .map_err(|_| "kind must be decimal 0..=65535")?;
    Ok(Filter {
        authors: Some(vec![author]),
        kinds: Some(vec![u64::from(kind)]),
        limit: Some(read_limit(limit)?),
        ..Default::default()
    })
}

pub(crate) fn number(s: &str, max: u64) -> Result<u64, &'static str> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return Err("expected positive decimal integer");
    }
    let n = s.parse::<u64>().map_err(|_| "integer out of bounds")?;
    if n == 0 || n > max {
        return Err("integer out of bounds");
    }
    Ok(n)
}

#[derive(Default)]
pub(crate) struct Destinations {
    pub urls: Vec<String>,
    pub public_read: bool,
}

impl Destinations {
    pub fn public(&mut self, arg: &str) -> Result<(), &'static str> {
        let url = ReadRelayFactory::validate_public(arg)
            .map_err(|_| "--public-read requires canonical wss://hostname/")?;
        self.push(url.as_str().to_owned(), true)
    }

    pub fn loopback(&mut self, arg: &str) -> Result<(), &'static str> {
        self.push(relay_url(arg)?, false)
    }

    fn push(&mut self, url: String, public_read: bool) -> Result<(), &'static str> {
        if !self.urls.is_empty() && self.public_read != public_read {
            return Err("cannot mix --public-read with loopback URLs");
        }
        if self.urls.contains(&url) {
            return Err("duplicate relay URL");
        }
        if self.urls.len() == 8 {
            return Err("at most 8 relays");
        }
        self.urls.push(url);
        self.public_read = public_read;
        Ok(())
    }

    pub fn required(self) -> Result<Self, &'static str> {
        if self.urls.is_empty() {
            return Err("explicit relay URL required");
        }
        Ok(self)
    }
}

// Explicit input port is required even though canonical port 80 disappears.
pub fn relay_url(arg: &str) -> Result<String, &'static str> {
    let address = arg
        .strip_prefix("ws://")
        .ok_or("loopback ws URL required")?;
    let port = address
        .strip_prefix("127.0.0.1:")
        .or_else(|| address.strip_prefix("[::1]:"))
        .and_then(|s| s.strip_suffix('/'))
        .ok_or("expected ws://127.0.0.1:PORT/ or ws://[::1]:PORT/")?;
    number(port, 65535)?;
    RelayIdentity::try_new(arg)
        .map(|url| url.as_str().to_owned())
        .map_err(|_| "invalid relay URL")
}
