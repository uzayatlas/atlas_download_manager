//! The test HTTP server as a library, so engine tests can serve the same scenarios.

pub mod server;

/// A scenario: its name, `http` or `hls`, and the path on the test server.
pub const SCENARIOS: &[(&str, &str, &str)] = &[
    ("range-1mb", "http", "/s/range/1048576"),
    ("range-named", "http", "/s/range/10000/file%20name.bin?x=1"),
    ("norange-300k", "http", "/s/norange/307200"),
    ("chunked-200k", "http", "/s/chunked/200000"),
    ("zero-length", "http", "/s/zero"),
    ("disposition", "http", "/s/disposition"),
    ("redirect", "http", "/s/redirect"),
    ("flaky-2mb", "http", "/s/flaky/2000000"),
    ("size-change", "http", "/s/sizechange"),
    ("etag-change", "http", "/s/etagchange"),
    ("web-page", "http", "/s/page"),
    ("missing", "http", "/s/missing"),
    ("hls", "hls", "/s/hls/index.m3u8"),
];
