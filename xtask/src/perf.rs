use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;

use crate::bench_runtime::{
    StageStats, TempDirGuard, WorkerOutput, build_release_bin, load_fixture_names,
    prepare_raw_frames_from_names, run_worker_with_rss,
};
use crate::budgets::{
    BUDGETS_REL_PATH, BudgetEntry, BudgetEvalRow, BudgetUpdate, HostIdentity,
    collect_host_identity, is_perf_metric, load_and_validate_budgets, print_budget_table,
    update_budgets_file,
};
use crate::gates::{BaselineMode, GateCtx};
use crate::models::{resolve_model_artifact, resolve_runtime_dylib};

const CONFIRMATION_RUNS: usize = 3;

#[derive(Serialize)]
struct PerfReport {
    schema_version: u32,
    generated_at_unix_s: u64,
    host: HostIdentity,
    runtime: String,
    thread_mode: String,
    models: Vec<PerfModelInfo>,
    runs_count: usize,
    median_measurements: PerfMeasurementSummary,
    runs: Vec<PerfMeasurementSummary>,
    budget_evaluations: Vec<PerfBudgetEvalJson>,
    passed: bool,
}

#[derive(Serialize)]
struct PerfModelInfo {
    id: String,
    format: String,
    sha256: String,
    size_bytes: u64,
}

#[derive(Serialize, Clone)]
struct PerfMeasurementSummary {
    cold_load_blazeface_ms: f64,
    cold_load_sface_ms: f64,
    cold_start_ms: f64,
    peak_rss_bytes: u64,
    peak_rss_mb: f64,
    preprocess_blazeface_us: StageStats,
    align_umeyama_112_us: StageStats,
    blazeface_infer_us: StageStats,
    sface_infer_us: StageStats,
    e2e_detect_align_embed_us: StageStats,
    frame_convert_us: StageStats,
    frame_convert_640x480_us: StageStats,
    frame_convert_1920x1080_us: StageStats,
    e2e_detect_align_embed_yuv_us: StageStats,
}

#[derive(Serialize)]
struct PerfBudgetEvalJson {
    id: String,
    status: String,
    stage: String,
    metric: String,
    measured: f64,
    limit: Option<f64>,
    headroom: Option<f64>,
    passed: bool,
}

struct MeasuredSample {
    worker: WorkerOutput,
    rss_bytes: u64,
}

/// Runs `tract` host benchmarks (`bench_worker`), applies `bench/budgets.toml` limits matching
/// the current host (`platform` + `host`), writes `bench/results/perf/<host-id>.json`, and
/// optionally updates baselines (`--update-baseline`, `--allow-relax`).
#[allow(clippy::too_many_lines)]
pub fn run_perf(ctx: &GateCtx) -> Result<(), String> {
    let update_baseline = ctx.baseline_mode != BaselineMode::CheckOnly;
    let allow_relax = ctx.baseline_mode == BaselineMode::UpdateAllowRelax;

    let budgets_file = load_and_validate_budgets(&ctx.repo_root)?;
    let host = collect_host_identity();

    let matching: Vec<&BudgetEntry> = budgets_file
        .budget
        .iter()
        .filter(|b| {
            is_perf_metric(&b.metric)
                && b.runtime == "tract"
                && (b.status == "active" || b.status == "report")
                && (b.platform == host.platform || b.platform == "all")
                && b.host.as_deref() == Some(host.host_slug.as_str())
        })
        .collect();

    if matching.is_empty() {
        println!(
            "AVISO: sem orçamentos para esta máquina ({}, plataforma {}); nenhuma regressão avaliada.",
            host.host_slug, host.platform
        );
        return Ok(());
    }

    let bf = resolve_model_artifact(&ctx.repo_root, "blazeface-short-range-onnx")?;
    let sf = resolve_model_artifact(&ctx.repo_root, "sface-2021dec-onnx")?;
    if !bf.path.is_file() {
        return Err(format!(
            "BlazeFace ONNX ausente em {}; rode `cargo xtask fetch-models && cargo xtask convert-models`",
            bf.path.display()
        ));
    }
    if !sf.path.is_file() {
        return Err(format!(
            "SFace ONNX ausente em {}; rode `cargo xtask fetch-models`",
            sf.path.display()
        ));
    }
    let dylib_path = resolve_runtime_dylib(&ctx.repo_root, "onnxruntime-macos-arm64")
        .unwrap_or_else(|_| PathBuf::from("/nonexistent-unused-for-tract"));

    let frame_names = load_fixture_names(&ctx.repo_root)?;
    let temp = TempDirGuard::create("vultus-perf")?;
    let frames_dir = temp.path.join("frames");
    prepare_raw_frames_from_names(&ctx.repo_root, &frame_names, &frames_dir)?;
    let frames_arg = frame_names.join(",");

    build_release_bin(&ctx.repo_root, "bench_worker", &["--all-features"])?;
    let worker_bin = resolve_worker_bin(&ctx.repo_root)?;

    let mut samples = Vec::with_capacity(CONFIRMATION_RUNS);
    samples.push(execute_tract_run(
        &worker_bin,
        &bf.path,
        &bf.sha256_hex,
        &sf.path,
        &sf.sha256_hex,
        &dylib_path,
        &frames_dir,
        &frames_arg,
        &temp.path,
        0,
    )?);

    let need_extra_runs = if update_baseline {
        true
    } else {
        let initial_map = extract_metric_map(samples.first().ok_or("amostra ausente")?);
        any_active_budget_exceeded(&matching, &initial_map)
    };

    if need_extra_runs {
        if !update_baseline {
            println!(
                "AVISO: execução inicial excedeu ao menos um orçamento; rodando confirmação (mediana de {CONFIRMATION_RUNS} execuções)..."
            );
        }
        for run_idx in 1..CONFIRMATION_RUNS {
            samples.push(execute_tract_run(
                &worker_bin,
                &bf.path,
                &bf.sha256_hex,
                &sf.path,
                &sf.sha256_hex,
                &dylib_path,
                &frames_dir,
                &frames_arg,
                &temp.path,
                run_idx,
            )?);
        }
    }

    let median_summary = median_measurement_summary(&samples)?;
    let metric_map = extract_summary_metric_map(&median_summary);

    if update_baseline {
        apply_baseline_updates(ctx, allow_relax, &host, &matching, &metric_map)?;
        let refreshed = load_and_validate_budgets(&ctx.repo_root)?;
        let refreshed_matching: Vec<&BudgetEntry> = refreshed
            .budget
            .iter()
            .filter(|b| {
                is_perf_metric(&b.metric)
                    && b.runtime == "tract"
                    && (b.status == "active" || b.status == "report")
                    && (b.platform == host.platform || b.platform == "all")
                    && b.host.as_deref() == Some(host.host_slug.as_str())
            })
            .collect();
        return finalize_perf_report(
            ctx,
            &host,
            &bf,
            &sf,
            &samples,
            &median_summary,
            &refreshed_matching,
            &metric_map,
        );
    }

    finalize_perf_report(
        ctx,
        &host,
        &bf,
        &sf,
        &samples,
        &median_summary,
        &matching,
        &metric_map,
    )
}

#[allow(clippy::too_many_arguments)]
fn finalize_perf_report(
    ctx: &GateCtx,
    host: &HostIdentity,
    bf: &crate::models::ResolvedArtifact,
    sf: &crate::models::ResolvedArtifact,
    samples: &[MeasuredSample],
    median_summary: &PerfMeasurementSummary,
    matching: &[&BudgetEntry],
    metric_map: &BTreeMap<(&'static str, &'static str), f64>,
) -> Result<(), String> {
    let (rows, json_evals, failures) = evaluate_budgets(matching, metric_map)?;

    println!(
        "\n=== Vultus Perf Gate (host={} [{}], platform={}, runtime=tract, runs={}) ===",
        host.host_slug,
        host.cpu_brand,
        host.platform,
        samples.len()
    );
    print_budget_table(&rows);

    let now_s = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let out_dir = ctx.repo_root.join("bench/results/perf");
    fs::create_dir_all(&out_dir)
        .map_err(|e| format!("falha ao criar {}: {e}", out_dir.display()))?;
    let json_path = out_dir.join(format!("{}.json", host.host_id));

    let report = PerfReport {
        schema_version: 1,
        generated_at_unix_s: now_s,
        host: host.clone(),
        runtime: "tract".to_owned(),
        thread_mode: "1_thread".to_owned(),
        models: vec![
            PerfModelInfo {
                id: "blazeface-short-range-onnx".to_owned(),
                format: "onnx".to_owned(),
                sha256: bf.sha256_hex.clone(),
                size_bytes: bf.size_bytes,
            },
            PerfModelInfo {
                id: "sface-2021dec-onnx".to_owned(),
                format: "onnx".to_owned(),
                sha256: sf.sha256_hex.clone(),
                size_bytes: sf.size_bytes,
            },
        ],
        runs_count: samples.len(),
        median_measurements: median_summary.clone(),
        runs: samples.iter().map(sample_to_summary).collect(),
        budget_evaluations: json_evals,
        passed: failures.is_empty(),
    };

    let json_pretty = serde_json::to_string_pretty(&report)
        .map_err(|e| format!("falha ao serializar JSON de perf: {e}"))?;
    fs::write(&json_path, format!("{json_pretty}\n"))
        .map_err(|e| format!("falha ao gravar {}: {e}", json_path.display()))?;
    println!("\nResultado gravado em {}", json_path.display());

    if failures.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "orçamento(s) de performance estourado(s):\n  - {}",
            failures.join("\n  - ")
        ))
    }
}

fn resolve_worker_bin(repo_root: &Path) -> Result<PathBuf, String> {
    let target_root = std::env::var_os("CARGO_TARGET_DIR")
        .filter(|v| !v.is_empty())
        .map_or_else(|| repo_root.join("target"), PathBuf::from);
    let bin = target_root.join("release").join("bench_worker");
    if bin.is_file() {
        Ok(bin)
    } else {
        Err(format!(
            "binário `bench_worker` não encontrado em {}",
            bin.display()
        ))
    }
}

#[allow(clippy::too_many_arguments)]
fn execute_tract_run(
    worker_bin: &Path,
    bf_path: &Path,
    bf_sha: &str,
    sf_path: &Path,
    sf_sha: &str,
    dylib_path: &Path,
    frames_dir: &Path,
    frames_arg: &str,
    temp_dir: &Path,
    run_idx: usize,
) -> Result<MeasuredSample, String> {
    let out_json = temp_dir.join(format!("perf_tract_{run_idx}.json"));
    let rss_bytes = run_worker_with_rss(
        worker_bin, "tract", "1", bf_path, bf_sha, sf_path, sf_sha, dylib_path, frames_dir,
        frames_arg, &out_json,
    )?;
    let raw = fs::read_to_string(&out_json)
        .map_err(|e| format!("falha ao ler saída do worker {}: {e}", out_json.display()))?;
    let worker: WorkerOutput =
        serde_json::from_str(&raw).map_err(|e| format!("JSON inválido do worker: {e}"))?;
    Ok(MeasuredSample { worker, rss_bytes })
}

fn sample_to_summary(s: &MeasuredSample) -> PerfMeasurementSummary {
    #[allow(clippy::cast_precision_loss)]
    let rss_mb = s.rss_bytes as f64 / (1024.0 * 1024.0);
    PerfMeasurementSummary {
        cold_load_blazeface_ms: s.worker.cold_load_blazeface_ms,
        cold_load_sface_ms: s.worker.cold_load_sface_ms,
        cold_start_ms: s.worker.cold_load_blazeface_ms + s.worker.cold_load_sface_ms,
        peak_rss_bytes: s.rss_bytes,
        peak_rss_mb: rss_mb,
        preprocess_blazeface_us: s.worker.preprocess_blazeface_us.clone(),
        align_umeyama_112_us: s.worker.align_umeyama_112_us.clone(),
        blazeface_infer_us: s.worker.blazeface_infer_us.clone(),
        sface_infer_us: s.worker.sface_infer_us.clone(),
        e2e_detect_align_embed_us: s.worker.e2e_detect_align_embed_us.clone(),
        frame_convert_us: s.worker.frame_convert_us.clone(),
        frame_convert_640x480_us: s.worker.frame_convert_640x480_us.clone(),
        frame_convert_1920x1080_us: s.worker.frame_convert_1920x1080_us.clone(),
        e2e_detect_align_embed_yuv_us: s.worker.e2e_detect_align_embed_yuv_us.clone(),
    }
}

fn median_f64(mut vals: Vec<f64>) -> f64 {
    vals.sort_by(f64::total_cmp);
    vals.get(vals.len() / 2).copied().unwrap_or(0.0)
}

fn median_u64(mut vals: Vec<u64>) -> u64 {
    vals.sort_unstable();
    vals.get(vals.len() / 2).copied().unwrap_or(0)
}

fn median_stage_stats<'a>(items: impl Iterator<Item = &'a StageStats> + Clone) -> StageStats {
    StageStats {
        p50: median_f64(items.clone().map(|s| s.p50).collect()),
        p95: median_f64(items.clone().map(|s| s.p95).collect()),
        p99: median_f64(items.clone().map(|s| s.p99).collect()),
        mean: median_f64(items.map(|s| s.mean).collect()),
    }
}

fn median_measurement_summary(
    samples: &[MeasuredSample],
) -> Result<PerfMeasurementSummary, String> {
    if samples.is_empty() {
        return Err("nenhuma amostra coletada".to_owned());
    }
    let summaries: Vec<PerfMeasurementSummary> = samples.iter().map(sample_to_summary).collect();
    let rss_bytes = median_u64(summaries.iter().map(|s| s.peak_rss_bytes).collect());
    #[allow(clippy::cast_precision_loss)]
    let rss_mb = rss_bytes as f64 / (1024.0 * 1024.0);
    Ok(PerfMeasurementSummary {
        cold_load_blazeface_ms: median_f64(
            summaries.iter().map(|s| s.cold_load_blazeface_ms).collect(),
        ),
        cold_load_sface_ms: median_f64(summaries.iter().map(|s| s.cold_load_sface_ms).collect()),
        cold_start_ms: median_f64(summaries.iter().map(|s| s.cold_start_ms).collect()),
        peak_rss_bytes: rss_bytes,
        peak_rss_mb: rss_mb,
        preprocess_blazeface_us: median_stage_stats(
            summaries.iter().map(|s| &s.preprocess_blazeface_us),
        ),
        align_umeyama_112_us: median_stage_stats(summaries.iter().map(|s| &s.align_umeyama_112_us)),
        blazeface_infer_us: median_stage_stats(summaries.iter().map(|s| &s.blazeface_infer_us)),
        sface_infer_us: median_stage_stats(summaries.iter().map(|s| &s.sface_infer_us)),
        e2e_detect_align_embed_us: median_stage_stats(
            summaries.iter().map(|s| &s.e2e_detect_align_embed_us),
        ),
        frame_convert_us: median_stage_stats(summaries.iter().map(|s| &s.frame_convert_us)),
        frame_convert_640x480_us: median_stage_stats(
            summaries.iter().map(|s| &s.frame_convert_640x480_us),
        ),
        frame_convert_1920x1080_us: median_stage_stats(
            summaries.iter().map(|s| &s.frame_convert_1920x1080_us),
        ),
        e2e_detect_align_embed_yuv_us: median_stage_stats(
            summaries.iter().map(|s| &s.e2e_detect_align_embed_yuv_us),
        ),
    })
}

fn extract_metric_map(sample: &MeasuredSample) -> BTreeMap<(&'static str, &'static str), f64> {
    extract_summary_metric_map(&sample_to_summary(sample))
}

fn extract_summary_metric_map(
    s: &PerfMeasurementSummary,
) -> BTreeMap<(&'static str, &'static str), f64> {
    let mut m = BTreeMap::new();
    m.insert(("cold_start", "cold_ms"), s.cold_start_ms);
    m.insert(("process", "peak_rss_mb"), s.peak_rss_mb);

    insert_stage_ms(&mut m, "preprocess", &s.preprocess_blazeface_us);
    insert_stage_ms(&mut m, "align", &s.align_umeyama_112_us);
    insert_stage_ms(&mut m, "detect", &s.blazeface_infer_us);
    insert_stage_ms(&mut m, "embed", &s.sface_infer_us);
    insert_stage_ms(&mut m, "detect_align_embed", &s.e2e_detect_align_embed_us);
    insert_stage_ms(&mut m, "frame_convert", &s.frame_convert_us);
    insert_stage_ms(&mut m, "frame_convert_640x480", &s.frame_convert_640x480_us);
    insert_stage_ms(
        &mut m,
        "frame_convert_1920x1080",
        &s.frame_convert_1920x1080_us,
    );
    insert_stage_ms(
        &mut m,
        "detect_align_embed_yuv",
        &s.e2e_detect_align_embed_yuv_us,
    );
    m
}

fn insert_stage_ms(
    m: &mut BTreeMap<(&'static str, &'static str), f64>,
    stage: &'static str,
    stats: &StageStats,
) {
    m.insert((stage, "p50_ms"), stats.p50 / 1000.0);
    m.insert((stage, "p95_ms"), stats.p95 / 1000.0);
    m.insert((stage, "p99_ms"), stats.p99 / 1000.0);
}

fn any_active_budget_exceeded(
    matching: &[&BudgetEntry],
    metric_map: &BTreeMap<(&'static str, &'static str), f64>,
) -> bool {
    for b in matching {
        if b.status != "active" {
            continue;
        }
        let Some(limit) = b.limit else {
            return true;
        };
        let Some(&measured) = metric_map.get(&(b.stage.as_str(), b.metric.as_str())) else {
            return true;
        };
        if measured > limit {
            return true;
        }
    }
    false
}

type EvalBundle = (Vec<BudgetEvalRow>, Vec<PerfBudgetEvalJson>, Vec<String>);

fn evaluate_budgets(
    matching: &[&BudgetEntry],
    metric_map: &BTreeMap<(&'static str, &'static str), f64>,
) -> Result<EvalBundle, String> {
    let mut rows = Vec::with_capacity(matching.len());
    let mut json_evals = Vec::with_capacity(matching.len());
    let mut failures = Vec::new();

    for b in matching {
        let measured = metric_map
            .get(&(b.stage.as_str(), b.metric.as_str()))
            .copied()
            .ok_or_else(|| {
                format!(
                    "métrica ({}, {}) não produzida pelo bench_worker para orçamento `{}`",
                    b.stage, b.metric, b.id
                )
            })?;

        let unit = metric_unit(&b.metric);
        let measured_display = format_val(measured, unit);
        let limit_display = b
            .limit
            .map_or_else(|| "-".to_owned(), |l| format_val(l, unit));

        let (headroom, headroom_display, passed, status_label) = match (b.status.as_str(), b.limit)
        {
            ("active", Some(limit)) => {
                let diff = limit - measured;
                let pct = if limit > 0.0 {
                    (diff / limit) * 100.0
                } else {
                    0.0
                };
                let ok = measured <= limit;
                let head_disp = format!("{diff:+.2} {unit} ({pct:+.1}%)");
                if !ok {
                    failures.push(format!(
                        "estágio `{}` métrica `{}` medido={} > limite={} (orçamento `{}`)",
                        b.stage,
                        b.metric,
                        format_val(measured, unit),
                        format_val(limit, unit),
                        b.id
                    ));
                }
                (
                    Some(diff),
                    head_disp,
                    ok,
                    if ok {
                        "ok".to_owned()
                    } else {
                        "FAIL".to_owned()
                    },
                )
            }
            ("report", Some(limit)) => {
                let diff = limit - measured;
                let pct = if limit > 0.0 {
                    (diff / limit) * 100.0
                } else {
                    0.0
                };
                (
                    Some(diff),
                    format!("{diff:+.2} {unit} ({pct:+.1}%)"),
                    true,
                    "report".to_owned(),
                )
            }
            ("report", None) => (None, "-".to_owned(), true, "report".to_owned()),
            _ => return Err(format!("estado inesperado `{}` em `{}`", b.status, b.id)),
        };

        json_evals.push(PerfBudgetEvalJson {
            id: b.id.clone(),
            status: b.status.clone(),
            stage: b.stage.clone(),
            metric: b.metric.clone(),
            measured,
            limit: b.limit,
            headroom,
            passed,
        });
        rows.push(BudgetEvalRow {
            id: b.id.clone(),
            measured_display,
            limit_display,
            headroom_display,
            status_label,
        });
    }

    Ok((rows, json_evals, failures))
}

fn apply_baseline_updates(
    ctx: &GateCtx,
    allow_relax: bool,
    host: &HostIdentity,
    matching: &[&BudgetEntry],
    metric_map: &BTreeMap<(&'static str, &'static str), f64>,
) -> Result<(), String> {
    let mut updates = Vec::new();
    for b in matching {
        let measured = metric_map
            .get(&(b.stage.as_str(), b.metric.as_str()))
            .copied()
            .ok_or_else(|| format!("métrica ausente para `{}`", b.id))?;
        let proposed = propose_limit(&b.stage, &b.metric, measured);
        let final_limit = match b.limit {
            Some(old_limit) if proposed > old_limit && !allow_relax => {
                println!(
                    "AVISO: `{}` teria limite afrouxado ({old_limit:.3} -> {proposed:.3}); mantido {old_limit:.3} (use --allow-relax para afrouxar).",
                    b.id
                );
                old_limit
            }
            _ => proposed,
        };
        updates.push(BudgetUpdate {
            id: b.id.clone(),
            new_baseline: round3(measured),
            new_limit: final_limit,
            new_source: format!(
                "mediana {CONFIRMATION_RUNS} execuções cargo xtask perf em {} (host {})",
                host.cpu_brand, host.host_slug
            ),
        });
    }

    update_budgets_file(&ctx.repo_root.join(BUDGETS_REL_PATH), &updates)
}

fn propose_limit(stage: &str, metric: &str, baseline: f64) -> f64 {
    match metric {
        "peak_rss_mb" => (baseline * 1.15).ceil(),
        "p99_ms" => {
            if baseline < 1.0 || stage == "preprocess" || stage == "align" {
                ceil_step((baseline * 1.50).max(baseline + 0.25), 0.05)
            } else {
                ceil_step((baseline * 1.50).max(baseline + 0.50), 0.5)
            }
        }
        _ => {
            if baseline < 1.0 || stage == "preprocess" || stage == "align" {
                ceil_step((baseline * 1.50).max(baseline + 0.15), 0.05)
            } else {
                ceil_step(baseline * 1.25, 0.5)
            }
        }
    }
}

fn ceil_step(val: f64, step: f64) -> f64 {
    round3((val / step).ceil() * step)
}

fn round3(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

fn metric_unit(metric: &str) -> &'static str {
    if metric == "peak_rss_mb" { "MB" } else { "ms" }
}

fn format_val(val: f64, unit: &str) -> String {
    if unit == "MB" {
        format!("{val:.1} MB")
    } else if val < 1.0 {
        format!("{val:.3} ms")
    } else {
        format!("{val:.2} ms")
    }
}
