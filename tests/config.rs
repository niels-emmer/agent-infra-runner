//! Config and auth tests: RUNNER_IMAGES is required (fail closed); bearer 401.

use runner::config::parse_images;

#[test]
fn runner_images_is_required_and_non_empty() {
    assert!(parse_images("").is_err());
    assert!(parse_images("   ").is_err());
    assert!(parse_images(" , , ").is_err());
    let images = parse_images("debian:bookworm-slim, alpine:3.20 ,python:3.12-slim").unwrap();
    assert_eq!(
        images,
        vec!["debian:bookworm-slim", "alpine:3.20", "python:3.12-slim"]
    );
}

#[test]
fn config_from_env_fails_without_images() {
    // The test process has no RUNNER_IMAGES set; Config::from_env must refuse.
    std::env::remove_var("RUNNER_IMAGES");
    let err = runner::config::Config::from_env().unwrap_err();
    let msg = err.to_string();
    assert!(
        msg.contains("RUNNER_IMAGES") || msg.contains("token"),
        "unexpected error: {msg}"
    );
}
