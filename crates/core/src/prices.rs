//! Keeping models.dev's price list current: one plain GET of its public feed,
//! which says which app is asking and which list it already has, and nothing
//! about the user. `pricing` decides what the list means for a call.

use std::time::Duration;

use ureq::http::header::{ACCEPT, ETAG, IF_NONE_MATCH};
use ureq::tls::{RootCerts, TlsConfig};
use wackcore_catalog::{prices, AppIdentity, SOURCE};

use crate::pricing::Prices;
use crate::store::Store;

/// How often to ask, as long as every model in use has a price.
const DAILY: i64 = 24 * HOURLY;
/// How often to ask while a new model waits for one, or after a failed try.
const HOURLY: i64 = 3_600_000;

/// The most of a feed that is read. It was 7.8 MB in December 2026, and grows.
const MOST: u64 = 32 * 1024 * 1024;

/// models.dev's licence, which goes where its prices do.
pub use wackcore_catalog::DATA_LICENSE as LICENSE;

/// The watermark that says when models.dev last answered, epoch ms.
pub const CHECKED_AT: &str = "prices_checked_at";

/// What models.dev said.
#[derive(Debug, Clone, PartialEq)]
pub enum Answer {
    /// Its list is the one the tag came with.
    Same,
    New { prices: Prices, tag: Option<String> },
}

/// Who asks: models.dev sees this and nothing else about the user.
fn app() -> AppIdentity {
    AppIdentity::new("TokenTrail", env!("CARGO_PKG_VERSION"))
}

/// The prices in models.dev's feed, read at `now` (epoch ms).
pub fn read(feed: &[u8], now: u64) -> Result<Prices, String> {
    prices::import(&app(), feed, now)
}

/// Ask models.dev for a list newer than the one `tag` came with. Blocks for as
/// long as the network takes, up to a minute. Each error is a sentence.
pub fn fetch(tag: Option<&str>, now: u64) -> Result<Answer, String> {
    fetch_from(SOURCE, tag, now, MOST)
}

fn fetch_from(url: &str, tag: Option<&str>, now: u64, most: u64) -> Result<Answer, String> {
    let failed = |e: ureq::Error| match e {
        ureq::Error::BodyExceedsLimit(_) => "models.dev's list is too big to read.".to_string(),
        ureq::Error::Timeout(_) => "models.dev didn't answer in time.".into(),
        _ => "Couldn't reach models.dev.".into(),
    };
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .user_agent(app().user_agent())
        .tls_config(TlsConfig::builder().root_certs(RootCerts::PlatformVerifier).build())
        .max_redirects(0)
        .http_status_as_error(false)
        .timeout_connect(Some(Duration::from_secs(15)))
        .timeout_global(Some(Duration::from_secs(60)))
        .build()
        .into();
    let mut request = agent.get(url).header(ACCEPT, "application/json");
    if let Some(tag) = tag {
        request = request.header(IF_NONE_MATCH, tag);
    }
    let mut response = request.call().map_err(failed)?;
    match response.status().as_u16() {
        200 => {}
        304 => return Ok(Answer::Same),
        300..=399 => return Err("models.dev has moved its list, so it wasn't read.".into()),
        status => return Err(format!("models.dev answered with HTTP {status}.")),
    }
    let tag = response.headers().get(ETAG).and_then(|tag| tag.to_str().ok()).map(String::from);
    let feed = response.body_mut().with_config().limit(most).read_to_vec().map_err(failed)?;
    Ok(Answer::New { prices: read(&feed, now)?, tag })
}

/// Whether to ask again at `now`, having last tried at `tried` (epoch ms, 0:
/// not since the app started): once a day, and every hour while a model first
/// used in the last day has no price of its own, as models.dev often lists one
/// a few hours after it comes out.
pub fn due(store: &Store, tried: i64, now: i64) -> bool {
    let checked = store.get_watermark(CHECKED_AT);
    // A time still to come is a clock that has been put back.
    let within = |then: i64, span: i64| then <= now && now - then < span;
    if within(tried, HOURLY) || within(checked, HOURLY) {
        return false;
    }
    !within(checked, DAILY) || store.new_model_without_a_price(now - DAILY)
}

/// The list to price by: the last one fetched, or the one this build came with
/// if that is newer (or the only one). The newer one knows today's prices, the
/// older one what they were.
pub fn current(fetched: Option<Prices>) -> Prices {
    let bundled = prices::bundled();
    match fetched {
        Some(mut fetched) if fetched.captured >= bundled.captured => {
            // It has carried every list before it already; only names it never
            // heard of are worth having.
            for (name, listed) in &bundled.names {
                fetched.names.entry(name.clone()).or_insert_with(|| listed.clone());
            }
            // One stored before lists said whose weights are open has none.
            for (name, open) in &bundled.weights {
                fetched.weights.entry(name.clone()).or_insert(*open);
            }
            fetched
        }
        fetched => {
            let mut current = (*bundled).clone();
            if let Some(older) = fetched {
                current.carry(&older);
            }
            current
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::mpsc;

    use crate::models::{Source, UsageEvent};

    const FEED: &str = r#"{
        "models": {"acme/nova-9": {"id": "acme/nova-9", "name": "Nova 9"}},
        "providers": {"acme": {"id": "acme", "models": {
            "nova-9": {"id": "nova-9", "canonical_model_id": "acme/nova-9", "cost": {"input": 2, "output": 8}}
        }}}
    }"#;

    /// Answer one request with `reply`, and hand back what it asked.
    fn serve(reply: String) -> (String, mpsc::Receiver<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/catalog.json", listener.local_addr().unwrap());
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let mut asked = Vec::new();
            let mut buffer = [0u8; 4096];
            while !asked.windows(4).any(|w| w == b"\r\n\r\n") {
                match socket.read(&mut buffer) {
                    Ok(n) if n > 0 => asked.extend_from_slice(&buffer[..n]),
                    _ => break,
                }
            }
            let _ = tx.send(String::from_utf8_lossy(&asked).to_ascii_lowercase());
            let _ = socket.write_all(reply.as_bytes());
        });
        (url, rx)
    }

    fn reply(status: &str, headers: &str, body: &str) -> String {
        format!("HTTP/1.1 {status}\r\n{headers}content-length: {}\r\nconnection: close\r\n\r\n{body}", body.len())
    }

    #[test]
    fn a_new_list_comes_with_its_tag_and_the_request_says_little() {
        let (url, asked) = serve(reply("200 OK", "etag: \"b\"\r\n", FEED));
        let Answer::New { prices, tag } = fetch_from(&url, Some("\"a\""), 7, MOST).unwrap() else { panic!("a new list") };
        assert_eq!((prices.captured, tag.as_deref()), (7, Some("\"b\"")));
        assert_eq!(prices.get("nova-9").unwrap().now.rates.input, 2.0);
        // Everything that was sent: which app, which list it has, how to answer.
        let asked = asked.recv().unwrap();
        let mut lines: Vec<&str> = asked.trim_end().lines().collect();
        assert_eq!(lines.remove(0), "get /catalog.json http/1.1");
        lines.retain(|line| !line.starts_with("host: 127.0.0.1:"));
        lines.sort();
        let agent = format!("user-agent: tokentrail/{}", env!("CARGO_PKG_VERSION"));
        assert_eq!(lines, ["accept-encoding: gzip", "accept: application/json", "if-none-match: \"a\"", &agent]);
    }

    #[test]
    fn a_list_stored_without_weights_gets_the_built_in_ones() {
        let bundled = prices::bundled();
        let mut stored = (*bundled).clone();
        stored.captured += 1;
        stored.weights.clear();
        stored.weights.insert("glm-5-4".into(), true);
        let list = current(Some(stored));
        assert_eq!((list.open_weights("glm-5.3"), list.open_weights("claude-opus-5-5")), (Some(true), Some(false)));
        assert_eq!(list.open_weights("glm-5.4"), Some(true), "what the newer one says stands");
    }

    #[test]
    fn an_unchanged_list_is_not_sent_again() {
        let (url, _) = serve("HTTP/1.1 304 Not Modified\r\netag: \"a\"\r\nconnection: close\r\n\r\n".into());
        assert_eq!(fetch_from(&url, Some("\"a\""), 7, MOST), Ok(Answer::Same));
    }

    #[test]
    fn what_goes_wrong_is_said_in_a_sentence() {
        let error = |reply: String, most: u64| fetch_from(&serve(reply).0, None, 7, most).unwrap_err();
        assert_eq!(
            error(reply("302 Found", "location: http://127.0.0.1:1/elsewhere\r\n", ""), MOST),
            "models.dev has moved its list, so it wasn't read.",
            "never followed"
        );
        assert_eq!(error(reply("503 Service Unavailable", "", "busy"), MOST), "models.dev answered with HTTP 503.");
        assert_eq!(error(reply("200 OK", "", FEED), 64), "models.dev's list is too big to read.");
        assert_eq!(error(reply("200 OK", "", "<html>sign in</html>"), MOST), "models.dev sent something that isn't its model list.");
        // Nobody there at all.
        let closed = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        assert_eq!(fetch_from(&format!("http://{closed}/"), None, 7, MOST).unwrap_err(), "Couldn't reach models.dev.");
    }

    #[test]
    fn it_is_asked_daily_and_hourly_while_a_new_model_waits() {
        let store = Store::open(std::path::Path::new(":memory:")).unwrap();
        let now = 1_800_000_000_000;
        let used = |id: &str, model: &str, ts: i64| UsageEvent {
            source: Source::Codex,
            source_event_id: id.into(),
            ts,
            session_id: None,
            project: None,
            provider: None,
            provider_name: None,
            model: Some(model.into()),
            input_tokens: 1,
            output_tokens: 1,
            reasoning_tokens: None,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            cache_write_1h_tokens: None,
            duration_ms: None,
            ttft_ms: None,
            is_subagent: false,
            estimated: false,
            purpose: None,
            outcome: None,
            workspace: None,
            subagent_id: None,
            mode: None,
        };
        assert!(due(&store, 0, now), "never asked");
        assert!(!due(&store, now - HOURLY / 2, now), "a try that failed waits an hour");
        assert!(due(&store, now - HOURLY, now));

        store.set_watermark(CHECKED_AT, now - 2 * HOURLY);
        assert!(!due(&store, 0, now));
        // Priced by its own name, or no longer new: nothing to wait for.
        store.insert_events(&[used("a", "claude-opus-5", now), used("b", "house-model", now - 2 * DAILY), used("c", "house-model", now)]).unwrap();
        assert!(!due(&store, 0, now));
        // `claude` in the file covers it, but that is a guess.
        store.insert_events(&[used("d", "claude-fable-77", now - HOURLY)]).unwrap();
        assert!(due(&store, 0, now));
        assert!(!due(&store, now - 1, now), "once an hour at most");
        assert!(!due(&store, 0, now - 2 * HOURLY + 1));

        store.set_watermark(CHECKED_AT, now + DAILY);
        assert!(due(&store, 0, now), "the clock was put back");
    }
}
