//! The test HTTP server: every scenario is a path under `/s/`, with deterministic content so the
//! runner can tell a correct download from a wrong one byte for byte.

use std::collections::HashMap;
use std::convert::Infallible;
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use futures_util::stream;

/// How many requests each path has seen, for scenarios that change between requests.
#[derive(Clone, Default)]
pub struct Counters(Arc<Mutex<HashMap<String, u32>>>);

impl Counters {
    fn next(&self, key: &str) -> u32 {
        let mut map = self.0.lock().expect("counter lock");
        let count = map.entry(key.to_string()).or_insert(0);
        let seen = *count;
        *count += 1;
        seen
    }
}

/// Deterministic content: the same `seed` and `len` always give the same bytes.
pub fn content(seed: u64, len: usize) -> Vec<u8> {
    (0..len as u64)
        .map(|i| ((i.wrapping_mul(2_654_435_761).wrapping_add(seed * 97)) >> 7) as u8)
        .collect()
}

pub fn router() -> Router {
    Router::new()
        .route("/s/{*rest}", axum::routing::any(scenario))
        .with_state(Counters::default())
}

/// What one response serves.
struct Serve {
    data: Vec<u8>,
    ranges: bool,
    length: bool,
    etag: Option<&'static str>,
    disposition: Option<&'static str>,
    content_type: &'static str,
    /// Close the connection after this many body bytes.
    drop_after: Option<usize>,
    /// Send the body in 16 KiB pieces with this long a pause before each.
    throttle: Option<std::time::Duration>,
}

impl Serve {
    fn new(data: Vec<u8>) -> Self {
        Serve {
            data,
            ranges: true,
            length: true,
            etag: None,
            disposition: None,
            content_type: "application/octet-stream",
            drop_after: None,
            throttle: None,
        }
    }
}

async fn scenario(
    State(counters): State<Counters>,
    method: Method,
    Path(rest): Path<String>,
    headers: HeaderMap,
) -> Response {
    let parts: Vec<&str> = rest.split('/').collect();
    let get_count = if method == Method::GET {
        counters.next(&format!("GET-only {}", parts[0]))
    } else {
        u32::MAX
    };
    let size = |i: usize| {
        parts
            .get(i)
            .and_then(|s| s.parse::<usize>().ok())
            .unwrap_or(65_536)
    };
    let serve = match parts[0] {
        "range" => Serve::new(content(1, size(1))),
        "norange" => Serve {
            ranges: false,
            ..Serve::new(content(2, size(1)))
        },
        "chunked" => Serve {
            ranges: false,
            length: false,
            ..Serve::new(content(3, size(1)))
        },
        // About 160 KB/s on each connection, so a download can be stopped half way.
        "slow" => Serve {
            throttle: Some(std::time::Duration::from_millis(100)),
            ..Serve::new(content(8, size(1)))
        },
        "zero" => Serve::new(Vec::new()),
        "disposition" => Serve {
            disposition: Some("attachment; filename*=UTF-8''T%C3%BCrk%C3%A7e%20dosya.bin"),
            ..Serve::new(content(4, 100_000))
        },
        "redirect" => {
            return (
                StatusCode::FOUND,
                [(header::LOCATION, "/s/range/65536/redirected.bin")],
            )
                .into_response();
        }
        "flaky" => Serve {
            // The first two GETs break after 256 KiB; later ones are whole.
            drop_after: (get_count < 2).then_some(256 * 1024),
            ..Serve::new(content(5, size(1)))
        },
        "sizechange" => {
            // The first GET says 1,000,000 bytes and breaks; later ones say 1,100,000.
            let first = get_count == 0;
            Serve {
                drop_after: first.then_some(200_000),
                ..Serve::new(content(6, if first { 1_000_000 } else { 1_100_000 }))
            }
        }
        "etagchange" => {
            let first = get_count == 0;
            Serve {
                etag: Some(if first { "\"v1\"" } else { "\"v2\"" }),
                drop_after: first.then_some(200_000),
                ..Serve::new(content(7, 1_000_000))
            }
        }
        "page" => Serve {
            content_type: "text/html; charset=utf-8",
            ..Serve::new(b"<!doctype html><html><body>not a file</body></html>".to_vec())
        },
        "missing" => return StatusCode::NOT_FOUND.into_response(),
        "hls" => return hls(parts.get(1).copied().unwrap_or("")),
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    respond(serve, &method, &headers)
}

fn hls(file: &str) -> Response {
    if file == "index.m3u8" {
        let playlist = "#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-TARGETDURATION:4\n#EXT-X-MEDIA-SEQUENCE:0\n\
                        #EXTINF:4.0,\nseg0.ts\n#EXTINF:4.0,\nseg1.ts\n#EXTINF:4.0,\nseg2.ts\n#EXT-X-ENDLIST\n";
        return (
            [(header::CONTENT_TYPE, "application/vnd.apple.mpegurl")],
            playlist,
        )
            .into_response();
    }
    match file
        .strip_prefix("seg")
        .and_then(|f| f.strip_suffix(".ts"))
        .and_then(|n| n.parse::<u64>().ok())
    {
        Some(n) if n < 3 => respond(
            Serve {
                content_type: "video/mp2t",
                ..Serve::new(content(10 + n, 100_000))
            },
            &Method::GET,
            &HeaderMap::new(),
        ),
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}

/// `bytes=a-b` or `bytes=a-` against `total`: the inclusive range, if it can be served.
fn parse_range(value: &str, total: usize) -> Option<(usize, usize)> {
    let spec = value.strip_prefix("bytes=")?;
    let (a, b) = spec.split_once('-')?;
    let start: usize = a.trim().parse().ok()?;
    let end = if b.trim().is_empty() {
        total.checked_sub(1)?
    } else {
        b.trim().parse::<usize>().ok()?.min(total.checked_sub(1)?)
    };
    (start <= end).then_some((start, end))
}

fn respond(serve: Serve, method: &Method, headers: &HeaderMap) -> Response {
    let total = serve.data.len();
    let range = if serve.ranges {
        headers
            .get(header::RANGE)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| parse_range(v, total))
    } else {
        None
    };
    let (status, body) = match range {
        Some((a, b)) => (StatusCode::PARTIAL_CONTENT, serve.data[a..=b].to_vec()),
        None => (StatusCode::OK, serve.data),
    };
    let mut builder = Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, serve.content_type);
    if serve.ranges {
        builder = builder.header(header::ACCEPT_RANGES, "bytes");
    }
    if let Some((a, b)) = range {
        builder = builder.header(header::CONTENT_RANGE, format!("bytes {a}-{b}/{total}"));
    }
    if serve.length {
        builder = builder.header(header::CONTENT_LENGTH, body.len());
    }
    if let Some(etag) = serve.etag {
        builder = builder.header(header::ETAG, HeaderValue::from_static(etag));
    }
    if let Some(disposition) = serve.disposition {
        builder = builder.header(header::CONTENT_DISPOSITION, disposition);
    }
    if *method == Method::HEAD {
        return builder.body(Body::empty()).expect("response");
    }
    if let Some(pause) = serve.throttle {
        let pieces: Vec<Bytes> = body
            .chunks(16 * 1024)
            .map(Bytes::copy_from_slice)
            .collect();
        let stream = stream::unfold(pieces.into_iter(), move |mut rest| async move {
            let piece = rest.next()?;
            tokio::time::sleep(pause).await;
            Some((Ok::<Bytes, Infallible>(piece), rest))
        });
        return builder.body(Body::from_stream(stream)).expect("response");
    }
    let body = match (serve.drop_after, serve.length) {
        (Some(cut), _) if cut < body.len() => {
            let head = Bytes::from(body[..cut].to_vec());
            Body::from_stream(stream::iter(vec![
                Ok::<Bytes, std::io::Error>(head),
                Err(std::io::Error::other("connection dropped on purpose")),
            ]))
        }
        (_, false) => {
            let chunks: Vec<Result<Bytes, Infallible>> = body
                .chunks(16 * 1024)
                .map(|c| Ok(Bytes::copy_from_slice(c)))
                .collect();
            Body::from_stream(stream::iter(chunks))
        }
        _ => Body::from(body),
    };
    builder.body(body).expect("response")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges() {
        assert_eq!(parse_range("bytes=0-9", 100), Some((0, 9)));
        assert_eq!(parse_range("bytes=90-", 100), Some((90, 99)));
        assert_eq!(parse_range("bytes=90-500", 100), Some((90, 99)));
        assert_eq!(parse_range("bytes=100-", 100), None);
        assert_eq!(parse_range("bytes=0-", 0), None);
    }

    #[test]
    fn content_is_deterministic() {
        assert_eq!(content(1, 1000), content(1, 1000));
        assert_ne!(content(1, 1000), content(2, 1000));
    }
}
