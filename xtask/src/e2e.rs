use std::path::Path;
use std::process::Command;

use crate::gates::GateCtx;
use crate::models::{resolve_model_artifact, resolve_runtime_dylib, verify_cached_file};

const REQUIRED_E2E_ARTIFACTS: &[&str] = &[
    "blazeface-short-range-onnx",
    "sface-2021dec-onnx",
    "ediffiqa-tiny-2024jun-onnx",
];
const MIN_EXPECTED_E2E_TESTS: usize = 7;

/// Verifies offline that all required `PoC` ONNX weights exist in cache and match their SHA-256
/// digests in `models/manifest.toml`. Never performs network downloads.
pub fn verify_e2e_cache(repo_root: &Path) -> Result<(), String> {
    verify_e2e_cache_with_override(repo_root, None)
}

fn verify_e2e_cache_with_override(
    repo_root: &Path,
    cache_override: Option<&Path>,
) -> Result<(), String> {
    for artifact_id in REQUIRED_E2E_ARTIFACTS {
        let resolved = resolve_model_artifact(repo_root, artifact_id)?;
        let path = match cache_override {
            Some(dir) => {
                let filename = resolved
                    .path
                    .file_name()
                    .ok_or_else(|| format!("nome de arquivo ausente para `{artifact_id}`"))?;
                dir.join(artifact_id).join(filename)
            }
            None => resolved.path,
        };
        if !path.is_file() {
            return Err(format!(
                "artefato offline ausente para `{artifact_id}` em {}; rode explicitamente `cargo xtask fetch-models && cargo xtask convert-models` antes de `cargo xtask e2e`",
                path.display()
            ));
        }
        verify_cached_file(
            artifact_id,
            &path,
            resolved.size_bytes,
            &resolved.sha256_hex,
        )?;
    }
    Ok(())
}

/// Parses `cargo test` summary lines and fails if any test failed, any essential test was
/// ignored, or fewer than `min_passed` tests executed.
pub fn parse_cargo_test_summary(
    output: &str,
    min_passed: usize,
) -> Result<(usize, usize, usize), String> {
    let mut found_summary = false;
    let mut total_passed = 0_usize;
    let mut total_failed = 0_usize;
    let mut total_ignored = 0_usize;

    for line in output.lines() {
        let trimmed = line.trim();
        if !trimmed.starts_with("test result:") {
            continue;
        }
        found_summary = true;
        let passed = extract_count(trimmed, "passed").ok_or_else(|| {
            format!("linha de resumo `cargo test` sem contagem `passed`: `{trimmed}`")
        })?;
        let failed = extract_count(trimmed, "failed").ok_or_else(|| {
            format!("linha de resumo `cargo test` sem contagem `failed`: `{trimmed}`")
        })?;
        let ignored = extract_count(trimmed, "ignored").ok_or_else(|| {
            format!("linha de resumo `cargo test` sem contagem `ignored`: `{trimmed}`")
        })?;
        total_passed += passed;
        total_failed += failed;
        total_ignored += ignored;
    }

    if !found_summary {
        return Err("saída de `cargo test` não contém linha `test result:`".to_owned());
    }
    if total_failed > 0 {
        return Err(format!("suíte e2e teve {total_failed} falha(s)"));
    }
    if total_ignored > 0 {
        return Err(format!(
            "suíte e2e teve {total_ignored} teste(s) essencial(is) ignorado(s); abortando"
        ));
    }
    if total_passed < min_passed {
        return Err(format!(
            "suíte e2e executou apenas {total_passed} teste(s), esperado >= {min_passed}"
        ));
    }

    Ok((total_passed, total_failed, total_ignored))
}

fn extract_count(line: &str, label: &str) -> Option<usize> {
    let tokens: Vec<&str> = line.split_whitespace().collect();
    for pair in tokens.windows(2) {
        let count_str = pair[0];
        let tok_label = pair[1].trim_end_matches(';').trim_end_matches('.');
        if tok_label == label {
            return count_str.parse::<usize>().ok();
        }
    }
    None
}

/// Executes the offline T10 host e2e suite (`quality_verification_e2e`) in release mode with
/// strict cache and non-ignored checks.
pub fn run_e2e(ctx: &GateCtx) -> Result<(), String> {
    println!("=== [e2e] Verificando cache offline de modelos ===");
    verify_e2e_cache(&ctx.repo_root)?;
    crate::fixtures::run_fetch_fixtures(ctx, true)?;
    println!("ok: todos os modelos offline verificados por tamanho e SHA-256.");

    let ort_available = resolve_runtime_dylib(&ctx.repo_root, "onnxruntime-macos-arm64").is_ok();
    let features_args: Vec<&str> = if ort_available {
        vec!["--all-features"]
    } else {
        vec!["--no-default-features", "--features", "rt-tract"]
    };

    let mut args = vec!["test", "--release", "-p", "vultus-infer"];
    args.extend(features_args.iter().copied());
    args.extend([
        "--test",
        "quality_verification_e2e",
        "--",
        "--include-ignored",
        "--test-threads=1",
        "--nocapture",
    ]);

    println!("$ cargo {}", args.join(" "));
    let output = Command::new("cargo")
        .args(&args)
        .current_dir(&ctx.repo_root)
        .output()
        .map_err(|e| format!("falha ao executar `cargo test` e2e: {e}"))?;

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    if !stdout.is_empty() {
        print!("{stdout}");
    }
    if !stderr.is_empty() {
        eprint!("{stderr}");
    }

    if !output.status.success() {
        return Err(format!("`cargo test` e2e saiu com {}", output.status));
    }

    let combined = format!("{stdout}\n{stderr}");
    let (passed, _, ignored) = parse_cargo_test_summary(&combined, MIN_EXPECTED_E2E_TESTS)?;
    println!("ok: suíte e2e concluída ({passed} aprovados, {ignored} ignorados).");

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{parse_cargo_test_summary, verify_e2e_cache_with_override};
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn rejects_ignored_or_failed_essential_tests() {
        let ignored_out =
            "test result: ok. 3 passed; 0 failed; 4 ignored; 0 measured; 0 filtered out";
        assert!(parse_cargo_test_summary(ignored_out, 7).is_err());

        let low_count =
            "test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out";
        assert!(parse_cargo_test_summary(low_count, 7).is_err());

        let failed_out =
            "test result: FAILED. 6 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out";
        assert!(parse_cargo_test_summary(failed_out, 7).is_err());

        let ok_out = "test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out";
        assert_eq!(parse_cargo_test_summary(ok_out, 7).unwrap(), (7, 0, 0));
    }

    #[test]
    fn verify_e2e_cache_fails_cleanly_when_cache_missing_or_corrupted() {
        let repo_root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap();
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let empty_cache = std::env::temp_dir().join(format!("vultus-empty-cache-{nanos}"));
        fs::create_dir_all(&empty_cache).unwrap();

        let missing_err =
            verify_e2e_cache_with_override(repo_root, Some(&empty_cache)).unwrap_err();
        assert!(missing_err.contains("ausente"));

        let bad_file = empty_cache.join("corrupted.onnx");
        fs::write(&bad_file, b"tampered").unwrap();
        assert!(
            crate::models::verify_cached_file(
                "ediffiqa-tiny-2024jun-onnx",
                &bad_file,
                7_272_678,
                "9426c899cc0f01665240cb7d9e7f98e18e24e456c178326c771a43da289bfc6a",
            )
            .is_err()
        );
        let _ = fs::remove_dir_all(&empty_cache);
    }
}
