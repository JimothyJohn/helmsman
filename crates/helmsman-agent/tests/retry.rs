//! How long the agent waits before it tries a retryable relay error
//! again, with the default [`Retry`]: the first retry after about 2 s and
//! the second after about 4 s (each plus up to half again of jitter), but
//! 400 ms and 800 ms when the first failure is a relay that was never
//! reached. Two retries at most, and none at all for an error the relay
//! says is final.
//!
//! The relay is a loopback socket that answers each request from a script
//! and notes when it arrived. The crate has no fake clock, so these wait
//! in real time: every lower bound is what the code must wait at least,
//! every upper bound has a second of slack for a busy machine.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use helmsman_agent::http::{Timeouts, Url};
use helmsman_agent::relay::{Config, Error};
use helmsman_agent::{Agent, BoxApi, Budget, Conversation, Limits, Progress, Retry, Stop};
use serde_json::json;

const TOKEN: &str = "hmr1_00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff";
const SLACK: Duration = Duration::from_secs(1);

enum Answer {
    Reply {
        status: u16,
        content_type: &'static str,
        body: String,
    },
    /// Reads the request and says nothing until the client gives up.
    Silent,
}

fn refusal(status: u16, kind: &str, retryable: bool) -> Answer {
    Answer::Reply {
        status,
        content_type: "application/json",
        body: json!({"type":"error","error":{"type":kind,"message":format!("{kind} for the test"),"retryable":retryable},"request_id":"r"})
            .to_string(),
    }
}

/// Answers one request per answer, in order; returns when each arrived.
fn relay_of(answers: Vec<Answer>) -> (Config, JoinHandle<Vec<Instant>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let server = thread::spawn(move || {
        let mut arrived = Vec::new();
        for a in answers {
            let (mut s, _) = listener.accept().unwrap();
            arrived.push(Instant::now());
            s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let mut r = BufReader::new(s.try_clone().unwrap());
            let mut len = 0usize;
            loop {
                let mut h = String::new();
                if r.read_line(&mut h).unwrap() == 0 || h == "\r\n" {
                    break;
                }
                if let Some(v) = h.to_ascii_lowercase().strip_prefix("content-length:") {
                    len = v.trim().parse().unwrap();
                }
            }
            let mut body = vec![0; len];
            r.read_exact(&mut body).unwrap();
            match a {
                Answer::Reply {
                    status,
                    content_type,
                    body,
                } => {
                    let head = format!(
                        "HTTP/1.1 {status} X\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = s.write_all(head.as_bytes());
                    let _ = s.write_all(body.as_bytes());
                }
                Answer::Silent => {
                    // Until the client closes (its idle timeout) or 3 s.
                    s.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
                    let mut b = [0u8; 1];
                    let _ = s.read(&mut b);
                }
            }
        }
        arrived
    });
    (config(&format!("http://{addr}")), server)
}

fn config(url: &str) -> Config {
    let mut cfg = Config::new(Url::parse(url).unwrap(), TOKEN.into(), "helmsman/v8".into());
    cfg.timeouts = Timeouts {
        connect: Duration::from_secs(2),
        idle: Duration::from_millis(200),
        total: Duration::from_secs(20),
    };
    cfg
}

fn agent(relay: Config) -> Agent {
    Agent {
        relay,
        api: BoxApi::local("127.0.0.1:9".parse().unwrap(), "t".into()),
        budget: Budget::default(),
        retry: Retry::default(),
        limits: Limits::default(),
    }
}

struct Run {
    stop: Stop,
    /// What each `Progress::Retrying` said it would wait.
    waits: Vec<Duration>,
    took: Duration,
}

fn run(relay: Config) -> Run {
    let mut waits = Vec::new();
    let began = Instant::now();
    let out = agent(relay).chat(&mut Conversation::new(), "hello", &mut |p| {
        if let Progress::Retrying { after, .. } = p {
            waits.push(after);
        }
    });
    Run {
        stop: out.stop,
        waits,
        took: began.elapsed(),
    }
}

/// The default's two retries: the first wait is `first` ms and up to half
/// again of jitter, the second twice that.
fn assert_waits(r: &Run, first: u128) {
    let ms = |d: &Duration| d.as_millis();
    assert_eq!(r.waits.len(), 2, "two retries, no more: {:?}", r.waits);
    assert!(
        (first..=first * 3 / 2 + 1).contains(&ms(&r.waits[0])),
        "first retry after about {first} ms: {:?}",
        r.waits
    );
    assert!(
        (first * 2..=first * 3 + 1).contains(&ms(&r.waits[1])),
        "second retry after about {} ms: {:?}",
        first * 2,
        r.waits
    );
    assert!(
        r.took >= r.waits[0] + r.waits[1],
        "it really waited: {:?} in {:?}",
        r.waits,
        r.took
    );
    assert!(
        r.took < r.waits[0] + r.waits[1] + SLACK,
        "and no longer: {:?} in {:?}",
        r.waits,
        r.took
    );
}

#[test]
fn a_retryable_refusal_is_tried_again_after_about_2_s_then_4_s_and_the_third_failure_is_final() {
    let (cfg, server) = relay_of(vec![
        refusal(503, "upstream_unavailable", true),
        refusal(503, "upstream_unavailable", true),
        refusal(503, "upstream_unavailable", true),
    ]);
    let r = run(cfg);
    let arrived = server.join().unwrap();
    assert_eq!(arrived.len(), 3, "the first try and two retries");
    assert_waits(&r, 2000);
    // What the relay saw agrees with what the agent said.
    let g1 = arrived[1] - arrived[0];
    let g2 = arrived[2] - arrived[1];
    assert!(
        g1 >= Duration::from_millis(2000) && g1 < r.waits[0] + SLACK,
        "{g1:?}"
    );
    assert!(
        g2 >= Duration::from_millis(4000) && g2 < r.waits[1] + SLACK,
        "{g2:?}"
    );
    let Stop::Relay(Error::Status { status: 503, .. }) = r.stop else {
        panic!("{:?}", r.stop)
    };
}

#[test]
fn a_relay_that_cannot_be_reached_is_retried_after_about_400_ms_then_800_ms() {
    // Port 1 is never bound by another test's server.
    let r = run(config("http://127.0.0.1:1"));
    assert_waits(&r, 400);
    assert!(
        matches!(r.stop, Stop::Relay(Error::Unreachable(_))),
        "{:?}",
        r.stop
    );
}

#[test]
fn a_relay_that_stays_silent_is_retried_after_about_2_s_then_4_s() {
    let (cfg, server) = relay_of(vec![Answer::Silent, Answer::Silent, Answer::Silent]);
    let r = run(cfg);
    let _ = server.join().unwrap();
    // The idle timeout (200 ms) is spent three times on top of the waits.
    assert_eq!(r.waits.len(), 2, "{:?}", r.waits);
    assert!((2000..=3001).contains(&r.waits[0].as_millis()), "{:?}", r.waits);
    assert!((4000..=6001).contains(&r.waits[1].as_millis()), "{:?}", r.waits);
    assert!(matches!(r.stop, Stop::Relay(Error::Timeout)), "{:?}", r.stop);
}

#[test]
fn a_stream_that_ends_before_it_began_is_retried_after_about_2_s_then_4_s() {
    let empty = || Answer::Reply {
        status: 200,
        content_type: "text/event-stream",
        body: String::new(),
    };
    let (cfg, server) = relay_of(vec![empty(), empty(), empty()]);
    let r = run(cfg);
    let _ = server.join().unwrap();
    assert_waits(&r, 2000);
    assert!(matches!(r.stop, Stop::Relay(Error::CutOff)), "{:?}", r.stop);
}

#[test]
fn a_refusal_the_relay_calls_final_is_not_retried() {
    for (status, kind) in [(400, "invalid_request"), (404, "not_found"), (409, "conflict")] {
        let (cfg, server) = relay_of(vec![refusal(status, kind, false)]);
        let r = run(cfg);
        let arrived = server.join().unwrap();
        assert_eq!(arrived.len(), 1, "{kind}: asked once");
        assert!(r.waits.is_empty(), "{kind}: no retry announced: {:?}", r.waits);
        assert!(
            r.took < Duration::from_millis(400),
            "{kind}: answered without waiting: {:?}",
            r.took
        );
        assert!(
            matches!(&r.stop, Stop::Relay(Error::Status { status: s, .. }) if *s == status),
            "{kind}: {:?}",
            r.stop
        );
    }
}

#[test]
fn a_reply_that_is_not_a_turn_is_not_retried() {
    let (cfg, server) = relay_of(vec![Answer::Reply {
        status: 200,
        content_type: "application/json",
        body: json!({"ok": true}).to_string(),
    }]);
    let r = run(cfg);
    let arrived = server.join().unwrap();
    assert_eq!(arrived.len(), 1, "asked once");
    assert!(r.waits.is_empty(), "{:?}", r.waits);
    assert!(r.took < Duration::from_millis(400), "{:?}", r.took);
    assert!(matches!(r.stop, Stop::Relay(Error::Malformed(_))), "{:?}", r.stop);
}
