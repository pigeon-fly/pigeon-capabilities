//! IMAP transcripts (`fixtures/sessions/*.toml`): a greeting, then requests, each with the line
//! sent, the bytes the server answered (fed a few bytes at a time, as a socket gives them), and
//! the reply or the problems expected. Every transcript is made up; names are placeholders.

use std::path::Path;

use pigeon_email_imap::{Request, Session, crlf};
use pigeon_kit::fixtures::{contains, parse};
use pigeon_kit::{Problem, Problems};
use pigeon_kit_testing::{TEXT, assert_clean, read_dir};
use serde::Deserialize;
use serde_json::Value;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Transcript {
    #[allow(dead_code)]
    summary: String,
    greeting: String,
    #[serde(default)]
    greeting_problems: Vec<String>,
    #[serde(default)]
    password: Option<String>,
    /// Bytes fed at a time; 0 feeds each answer whole.
    #[serde(default = "five")]
    chunk: usize,
    #[serde(default, rename = "exchange")]
    exchanges: Vec<Exchange>,
}

fn five() -> usize {
    5
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Exchange {
    request: Request,
    /// The line sent, without its CRLF, the password as `***`; none when the send is refused.
    #[serde(default)]
    sent: Option<String>,
    #[serde(default)]
    received: String,
    #[serde(default)]
    reply: Option<Value>,
    #[serde(default)]
    problems: Vec<String>,
    /// Whether the session can send again afterwards.
    #[serde(default)]
    open: Option<bool>,
}

fn feed(
    s: &mut Session,
    bytes: &[u8],
    chunk: usize,
    greeting: bool,
) -> Result<Option<pigeon_email_imap::Reply>, Problems> {
    let size = if chunk == 0 {
        bytes.len().max(1)
    } else {
        chunk
    };
    let mut last = None;
    for piece in bytes.chunks(size) {
        let got = if greeting {
            s.greeting(piece)?
        } else {
            s.receive(piece)?
        };
        if got.is_some() {
            last = got;
        }
    }
    Ok(last)
}

fn run(name: &str, t: &Transcript) -> Problems {
    let mut out = Problems::new();
    let mut fail = |at: String, message: String| {
        out.push(Problem::error("fixtures.mismatch", format!("{name}: {message}")).at_path(at));
    };
    let mut s = Session::new();
    match feed(&mut s, &crlf(&t.greeting), t.chunk, true) {
        Ok(Some(_)) if t.greeting_problems.is_empty() => {}
        Ok(_) if t.greeting_problems.is_empty() => fail("greeting".into(), "no greeting".into()),
        Ok(_) => fail("greeting".into(), "the greeting was taken".into()),
        Err(p) => {
            let codes: Vec<&str> = p.codes();
            if codes != t.greeting_problems {
                fail("greeting".into(), format!("refused with {codes:?}"));
            }
        }
    }
    for (i, e) in t.exchanges.iter().enumerate() {
        let at = format!("exchange.{i}");
        let password = t.password.as_deref();
        let sent = s.send(&e.request, password);
        let result = match (sent, &e.sent) {
            (Ok(bytes), Some(want)) => {
                let mut line = String::from_utf8_lossy(&bytes).into_owned();
                if let Some(p) = password {
                    line =
                        line.replace(&pigeon_email_imap::quote(p).unwrap_or_default(), "\"***\"");
                }
                if line != format!("{want}\r\n") {
                    fail(format!("{at}.sent"), format!("sent {line:?}"));
                }
                feed(&mut s, &crlf(&e.received), t.chunk, false)
            }
            (Ok(bytes), None) => {
                fail(
                    format!("{at}.sent"),
                    format!(
                        "sent {:?}, expected a refusal",
                        String::from_utf8_lossy(&bytes)
                    ),
                );
                continue;
            }
            (Err(p), Some(_)) => {
                fail(
                    format!("{at}.sent"),
                    format!("refused to send: {:?}", p.codes()),
                );
                continue;
            }
            (Err(p), None) => Err(p),
        };
        match result {
            Ok(Some(reply)) => {
                if !e.problems.is_empty() {
                    fail(
                        at.clone(),
                        format!("replied {reply:?}, expected {:?}", e.problems),
                    );
                }
                if let Some(want) = &e.reply {
                    let got = serde_json::to_value(&reply).unwrap_or(Value::Null);
                    for p in contains(want, &got, &format!("{at}.reply")) {
                        fail(format!("{at}.reply"), format!("{} (got {got})", p.message));
                    }
                }
            }
            Ok(None) => fail(at.clone(), "no reply: the answer is incomplete".into()),
            Err(p) => {
                let codes: Vec<&str> = p.codes();
                if codes != e.problems {
                    fail(at.clone(), format!("problems {codes:?}: {p}"));
                }
            }
        }
        if let Some(open) = e.open
            && s.is_open() != open
        {
            fail(format!("{at}.open"), format!("open is {}", s.is_open()));
        }
    }
    out
}

#[test]
fn sessions() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/sessions");
    let files = read_dir(&dir, &TEXT).expect("the folder reads");
    assert!(!files.is_empty(), "no transcripts");
    let mut out = Problems::new();
    for (name, text) in files {
        match parse::<Transcript>(&name, &text) {
            Ok(t) => out.extend(run(&name, &t)),
            Err(p) => out.extend(p),
        }
    }
    assert_clean("fixtures/sessions", out);
}

#[test]
fn fixtures() {
    pigeon_kit_testing::check_tools!(pigeon_email_imap::Tools, "fixtures/tools");
}
