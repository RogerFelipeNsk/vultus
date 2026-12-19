//! Integration tests for the offline biometric evaluation CLI.

#![allow(clippy::unwrap_used)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT_DIR: AtomicUsize = AtomicUsize::new(0);

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        let number = NEXT_DIR.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "vultus-biometric-eval-{}-{number}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn fixture() -> String {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    fs::read_to_string(root.join("bench/eval/synthetic-v1.json")).unwrap()
}

fn invoke(input: &Path, output: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_xtask"))
        .args([
            "eval",
            "--input",
            input.to_str().unwrap(),
            "--output",
            output.to_str().unwrap(),
        ])
        .output()
        .unwrap()
}

fn run_report(contents: &str) -> (serde_json::Value, Vec<u8>) {
    let scratch = Scratch::new();
    let input = scratch.path("input.json");
    let output = scratch.path("report.json");
    fs::write(&input, contents).unwrap();
    let result = invoke(&input, &output);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let bytes = fs::read(output).unwrap();
    (serde_json::from_slice(&bytes).unwrap(), bytes)
}

#[test]
fn cli_reports_required_rates_counts_groups_and_deterministic_output() {
    let input = fixture();
    let (report, first_bytes) = run_report(&input);
    let (again, second_bytes) = run_report(&input);
    assert_eq!(first_bytes, second_bytes);
    assert_eq!(report, again);

    assert_eq!(report["verification"]["far"]["numerator"], 1);
    assert_eq!(report["verification"]["far"]["denominator"], 2);
    assert_eq!(report["verification"]["far"]["value"], 0.5);
    assert_eq!(report["verification"]["frr"]["numerator"], 1);
    assert_eq!(report["verification"]["frr"]["denominator"], 3);
    assert!((report["verification"]["eer"]["estimate"].as_f64().unwrap() - 0.4).abs() < 1e-12);

    assert_eq!(
        report["pad"]["apcer_by_species"]["screen_replay"]["numerator"],
        1
    );
    assert_eq!(
        report["pad"]["apcer_by_species"]["screen_replay"]["value"],
        0.5
    );
    assert_eq!(
        report["pad"]["apcer_by_species"]["printed_photo"]["value"],
        0.0
    );
    assert_eq!(report["pad"]["bpcer"]["numerator"], 1);
    assert_eq!(report["pad"]["bpcer"]["denominator"], 4);
    assert_eq!(report["pad"]["acer_by_species"]["screen_replay"], 0.375);
    assert_eq!(report["pad"]["acer_by_species"]["printed_photo"], 0.125);

    assert_eq!(report["operational"]["fta"]["numerator"], 1);
    assert_eq!(report["operational"]["fta"]["denominator"], 9);
    assert_eq!(report["operational"]["fte"]["numerator"], 1);
    assert_eq!(report["operational"]["fte"]["denominator"], 4);
    assert_eq!(
        report["operational"]["by_group"]["unknown"]["far"]["denominator"],
        1
    );
    assert_eq!(
        report["operational"]["by_group"]["unknown"]["fte"]["value"],
        serde_json::Value::Null
    );
    assert_eq!(
        report["operational"]["by_group"]["cohort-a"]["far"]["value"],
        1.0
    );
    assert_eq!(
        report["operational"]["by_group"]["cohort-b"]["frr"]["value"],
        0.0
    );
    assert_eq!(
        report["operational"]["by_group"]["cohort-b"]["fte"]["value"],
        0.5
    );
    assert_eq!(
        report["operational"]["by_group"]["cohort-b"]["fta"]["numerator"],
        1
    );
    assert_eq!(
        report["operational"]["by_group"]["cohort-b"]["fta"]["denominator"],
        4
    );
}

#[test]
fn cli_rejects_invalid_data_without_echo_or_partial_report() {
    let source = fixture();
    let invalid_cases = vec![
        ("parse", "{\"secret_marker_personal\":".to_owned()),
        ("type", source.replace("\"score\": 0.5", "\"score\": \"secret_marker\"")),
        ("missing", source.replace("\"model_version\": \"synthetic-score-v1\",", "")),
        ("duplicate", source.replace("\"attempt_id\": \"trial-b\"", "\"attempt_id\": \"trial-a\"")),
        ("class", source.replace("\"acquisition\": \"succeeded\",\n      \"enrollment\": \"succeeded\",\n      \"comparison\"", "\"acquisition\": \"failed\",\n      \"enrollment\": \"succeeded\",\n      \"comparison\"")),
        ("acquisition-enrollment", source.replace("\"attempt_id\": \"trial-f\",\n      \"group\": \"cohort-b\",\n      \"acquisition\": \"failed\",\n      \"enrollment\": \"not_applicable\"", "\"attempt_id\": \"trial-f\",\n      \"group\": \"cohort-b\",\n      \"acquisition\": \"failed\",\n      \"enrollment\": \"failed\"")),
        ("failed-enrollment-pair", source.replace("\"enrollment\": \"succeeded\",\n      \"comparison\": { \"class\": \"genuine\", \"score\": 0.5", "\"enrollment\": \"failed\",\n      \"comparison\": { \"class\": \"genuine\", \"score\": 0.5")),
        ("species", source.replace("\"score\": 0.5, \"species\": \"screen_replay\"", "\"score\": 0.5")),
        ("domain", source.replace("\"score\": 0.5", "\"score\": 1.5")),
        ("non-finite-score", source.replace("\"score\": 0.5", "\"score\": 1e400")),
        ("threshold-domain", source.replace("\"pad\": 0.5", "\"pad\": 1.5")),
        ("non-finite", source.replace("\"verification\": 0.5", "\"verification\": 1e400")),
    ];

    for (name, contents) in invalid_cases {
        let scratch = Scratch::new();
        let input = scratch.path("invalid.json");
        let output = scratch.path("report.json");
        fs::write(&input, contents).unwrap();
        let result = invoke(&input, &output);
        assert!(
            !result.status.success(),
            "case {name} unexpectedly succeeded"
        );
        assert!(!output.exists(), "case {name} created a partial report");
        let logs = format!(
            "{}{}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
        assert!(
            !logs.contains("secret_marker"),
            "case {name} echoed input data"
        );
    }
}

#[test]
fn cli_refuses_input_output_collision_without_modifying_input() {
    let scratch = Scratch::new();
    let input = scratch.path("same.json");
    let original = fixture();
    fs::write(&input, &original).unwrap();
    let result = invoke(&input, &input);
    assert!(!result.status.success());
    assert_eq!(fs::read_to_string(input).unwrap(), original);
}

#[test]
fn cli_keeps_existing_report_untouched_when_validation_fails() {
    let scratch = Scratch::new();
    let input = scratch.path("invalid.json");
    let output = scratch.path("report.json");
    fs::write(
        &input,
        fixture().replace("\"verification\": 0.5", "\"verification\": 1.5"),
    )
    .unwrap();
    fs::write(&output, b"previous complete report\n").unwrap();
    let result = invoke(&input, &output);
    assert!(!result.status.success());
    assert_eq!(fs::read(output).unwrap(), b"previous complete report\n");
}

#[test]
fn cli_marks_empty_populations_unavailable() {
    let empty = r#"{
      "schema_version": 1,
      "metadata": {"dataset":"synthetic","dataset_version":"1","model_version":"m1","device":"host","conditions":"none","configuration":"none"},
      "thresholds": {"verification":0.5,"pad":0.5},
      "attempts": []
    }"#;
    let (report, _) = run_report(empty);
    assert_eq!(
        report["verification"]["far"]["value"],
        serde_json::Value::Null
    );
    assert_eq!(
        report["verification"]["frr"]["value"],
        serde_json::Value::Null
    );
    assert_eq!(
        report["verification"]["eer"]["estimate"],
        serde_json::Value::Null
    );
    assert_eq!(
        report["operational"]["fta"]["value"],
        serde_json::Value::Null
    );
    assert_eq!(report["pad"]["bpcer"]["value"], serde_json::Value::Null);
    assert_eq!(
        report["operational"]["by_group"]["unknown"]["far"]["value"],
        serde_json::Value::Null
    );
}
