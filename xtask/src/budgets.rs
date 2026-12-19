use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::path::Path;
use std::process::Command;

use serde::{Deserialize, Serialize};

use crate::gates::GateCtx;

pub const BUDGETS_REL_PATH: &str = "bench/budgets.toml";

const VALID_STATUSES: &[&str] = &["active", "pending", "report"];
const VALID_TIERS: &[&str] = &["host-dev", "low", "mid", "high"];
const VALID_RUNTIMES: &[&str] = &["tract", "ort", "none"];
const VALID_METRICS: &[&str] = &[
    "p50_ms",
    "p95_ms",
    "p99_ms",
    "peak_rss_mb",
    "cold_ms",
    "stripped_bytes",
    "download_bytes",
    "installed_bytes",
];
const REQ_PRF_003_STAGES: &[&str] = &["frame_convert", "detect", "quality", "embed", "pad_passive"];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BudgetsFile {
    pub schema_version: u32,
    pub budget: Vec<BudgetEntry>,
}

#[derive(Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct BudgetEntry {
    pub id: String,
    pub status: String,
    #[serde(default)]
    pub owner_task: Option<String>,
    pub tier: String,
    pub platform: String,
    #[serde(default)]
    pub host: Option<String>,
    pub runtime: String,
    pub stage: String,
    pub metric: String,
    #[serde(default)]
    pub baseline: Option<f64>,
    #[serde(default)]
    pub limit: Option<f64>,
    #[serde(default)]
    #[allow(dead_code)]
    pub margin_rule: Option<String>,
    pub req: String,
    pub source: String,
    #[serde(default)]
    #[allow(dead_code)]
    pub notes: String,
}

#[derive(Deserialize)]
struct RequirementsIdsFile {
    req: Vec<RequirementIdOnly>,
}

#[derive(Deserialize)]
struct RequirementIdOnly {
    id: String,
}

#[derive(Serialize, Clone)]
pub struct HostIdentity {
    pub host_id: String,
    pub os: String,
    pub arch: String,
    pub platform: String,
    pub cpu_brand: String,
    pub host_slug: String,
    pub physical_cores: u64,
    pub logical_cores: u64,
    pub rustc_version: String,
}

pub struct BudgetEvalRow {
    pub id: String,
    pub measured_display: String,
    pub limit_display: String,
    pub headroom_display: String,
    pub status_label: String,
}

pub struct BudgetUpdate {
    pub id: String,
    pub new_baseline: f64,
    pub new_limit: f64,
    pub new_source: String,
}

/// Validates `bench/budgets.toml` schema, requirement references, host selectors, and
/// `REQ-PRF-003` stage coverage without running benchmarks or builds.
pub fn gate_budgets(ctx: &GateCtx) -> Result<(), String> {
    let _ = load_and_validate_budgets(&ctx.repo_root)?;
    Ok(())
}

/// Loads and validates `bench/budgets.toml` against `docs/requirements/requirements.toml`.
pub fn load_and_validate_budgets(repo_root: &Path) -> Result<BudgetsFile, String> {
    let budgets_path = repo_root.join(BUDGETS_REL_PATH);
    let raw = fs::read_to_string(&budgets_path)
        .map_err(|e| format!("{BUDGETS_REL_PATH}: falha ao ler arquivo: {e}"))?;
    let parsed: BudgetsFile =
        toml::from_str(&raw).map_err(|e| format!("{BUDGETS_REL_PATH}: TOML inválido: {e}"))?;

    let known_reqs = load_known_requirement_ids(repo_root)?;
    let mut violations = Vec::new();
    validate_budgets_file(&parsed, &known_reqs, &mut violations);

    if violations.is_empty() {
        Ok(parsed)
    } else {
        Err(format!(
            "violações em {BUDGETS_REL_PATH}:\n  - {}",
            violations.join("\n  - ")
        ))
    }
}

fn load_known_requirement_ids(repo_root: &Path) -> Result<BTreeSet<String>, String> {
    const REQ_REL: &str = "docs/requirements/requirements.toml";
    let raw = fs::read_to_string(repo_root.join(REQ_REL))
        .map_err(|e| format!("{REQ_REL}: falha ao ler arquivo: {e}"))?;
    let parsed: RequirementsIdsFile =
        toml::from_str(&raw).map_err(|e| format!("{REQ_REL}: TOML inválido: {e}"))?;
    Ok(parsed.req.into_iter().map(|r| r.id).collect())
}

pub fn validate_budgets_file(
    file: &BudgetsFile,
    known_reqs: &BTreeSet<String>,
    violations: &mut Vec<String>,
) {
    if file.schema_version != 1 {
        violations.push(format!(
            "schema_version esperado = 1, obtido {}",
            file.schema_version
        ));
    }
    if file.budget.is_empty() {
        violations.push("lista `[[budget]]` não pode estar vazia".to_owned());
        return;
    }

    let mut seen_ids = BTreeSet::new();
    let mut stages_by_tier: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();

    for entry in &file.budget {
        validate_budget_entry(
            entry,
            known_reqs,
            &mut seen_ids,
            &mut stages_by_tier,
            violations,
        );
    }

    for (tier, stages) in &stages_by_tier {
        for required_stage in REQ_PRF_003_STAGES {
            if !stages.contains(*required_stage) {
                violations.push(format!(
                    "faixa `{tier}` não cobre o estágio `{required_stage}` de REQ-PRF-003 (orçamento ativo ou pendência)"
                ));
            }
        }
    }
}

fn validate_budget_entry(
    entry: &BudgetEntry,
    known_reqs: &BTreeSet<String>,
    seen_ids: &mut BTreeSet<String>,
    stages_by_tier: &mut BTreeMap<String, BTreeSet<String>>,
    violations: &mut Vec<String>,
) {
    let id = entry.id.as_str();
    if id.trim().is_empty() {
        violations.push("entrada `[[budget]]` com `id` vazio".to_owned());
    } else if !seen_ids.insert(entry.id.clone()) {
        violations.push(format!("`{id}`: `id` duplicado"));
    }

    validate_enum(id, "status", &entry.status, VALID_STATUSES, violations);
    validate_enum(id, "tier", &entry.tier, VALID_TIERS, violations);
    validate_enum(id, "runtime", &entry.runtime, VALID_RUNTIMES, violations);
    validate_enum(id, "metric", &entry.metric, VALID_METRICS, violations);

    if entry.platform.trim().is_empty() {
        violations.push(format!("`{id}`: campo `platform` vazio"));
    }
    if entry.stage.trim().is_empty() {
        violations.push(format!("`{id}`: campo `stage` vazio"));
    }
    if entry.source.trim().is_empty() {
        violations.push(format!("`{id}`: campo `source` vazio"));
    }
    if !known_reqs.contains(&entry.req) {
        violations.push(format!(
            "`{id}`: requisito `req = \"{}\"` inexistente em docs/requirements/requirements.toml",
            entry.req
        ));
    }

    validate_entry_host(entry, violations);
    validate_entry_status_numbers(entry, violations);

    if VALID_TIERS.contains(&entry.tier.as_str()) {
        stages_by_tier
            .entry(entry.tier.clone())
            .or_default()
            .insert(entry.stage.clone());
    }
}

fn validate_entry_host(entry: &BudgetEntry, violations: &mut Vec<String>) {
    let id = entry.id.as_str();
    if let Some(host) = &entry.host {
        if !is_valid_host_slug(host) {
            violations.push(format!(
                "`{id}`: `host = {host:?}` inválido (esperado slug lowercase `[a-z0-9-]+`)"
            ));
        }
        if is_size_metric(&entry.metric) {
            violations.push(format!(
                "`{id}`: orçamento de tamanho (`{}`) não deve definir `host` (depende de toolchain/target)",
                entry.metric
            ));
        }
    } else if is_perf_metric(&entry.metric)
        && (entry.status == "active" || entry.status == "report")
    {
        violations.push(format!(
            "`{id}`: orçamento `{}` de latência/RSS (`{}`) exige seletor `host` explícito",
            entry.status, entry.metric
        ));
    }
}

fn validate_entry_status_numbers(entry: &BudgetEntry, violations: &mut Vec<String>) {
    let id = entry.id.as_str();
    match entry.status.as_str() {
        "pending" => {
            let has_owner = entry
                .owner_task
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty());
            if !has_owner {
                violations.push(format!(
                    "`{id}`: `status = \"pending\"` exige `owner_task` não vazio"
                ));
            }
            if entry.baseline.is_some() || entry.limit.is_some() {
                violations.push(format!(
                    "`{id}`: `status = \"pending\"` não pode definir `baseline` nem `limit`"
                ));
            }
        }
        "active" => {
            if entry.owner_task.is_some() {
                violations.push(format!(
                    "`{id}`: `status = \"active\"` não deve definir `owner_task`"
                ));
            }
            let Some(limit) = entry.limit else {
                violations.push(format!(
                    "`{id}`: orçamento sem `limit` deve declarar `status = \"pending\"` com `owner_task`"
                ));
                return;
            };
            if !limit.is_finite() || limit < 0.0 {
                violations.push(format!(
                    "`{id}`: `limit` deve ser número finito não negativo ({limit})"
                ));
            }
            let Some(baseline) = entry.baseline else {
                violations.push(format!(
                    "`{id}`: `status = \"active\"` exige `baseline` registrada"
                ));
                return;
            };
            if !baseline.is_finite() || baseline < 0.0 {
                violations.push(format!(
                    "`{id}`: `baseline` deve ser número finito não negativo ({baseline})"
                ));
            } else if limit.is_finite() && limit < baseline {
                violations.push(format!(
                    "`{id}`: `limit` ({limit}) não pode ser menor que `baseline` ({baseline})"
                ));
            }
        }
        "report" => {
            if entry.owner_task.is_some() {
                violations.push(format!(
                    "`{id}`: `status = \"report\"` não deve definir `owner_task`"
                ));
            }
            let Some(baseline) = entry.baseline else {
                violations.push(format!(
                    "`{id}`: `status = \"report\"` exige `baseline` registrada"
                ));
                return;
            };
            if !baseline.is_finite() || baseline < 0.0 {
                violations.push(format!(
                    "`{id}`: `baseline` deve ser número finito não negativo ({baseline})"
                ));
            }
            if let Some(limit) = entry.limit
                && (!limit.is_finite() || limit < baseline)
            {
                violations.push(format!(
                    "`{id}`: `limit` informativo ({limit}) inválido em relação a `baseline` ({baseline})"
                ));
            }
        }
        _ => {}
    }
}

fn validate_enum(
    id: &str,
    field: &str,
    value: &str,
    allowed: &[&str],
    violations: &mut Vec<String>,
) {
    if !allowed.contains(&value) {
        violations.push(format!(
            "`{id}`: valor inválido `{value}` em `{field}` (esperado: {})",
            allowed.join(" | ")
        ));
    }
}

fn is_valid_host_slug(slug: &str) -> bool {
    !slug.is_empty()
        && !slug.starts_with('-')
        && !slug.ends_with('-')
        && slug
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

#[must_use]
pub fn is_perf_metric(metric: &str) -> bool {
    matches!(
        metric,
        "p50_ms" | "p95_ms" | "p99_ms" | "peak_rss_mb" | "cold_ms"
    )
}

#[must_use]
pub fn is_size_metric(metric: &str) -> bool {
    matches!(
        metric,
        "stripped_bytes" | "download_bytes" | "installed_bytes"
    )
}

/// Normalizes a raw CPU/host string (e.g. `"Apple M1 Pro"`) into a deterministic lowercase slug
/// (`"apple-m1-pro"`): ASCII alphanumeric characters are kept in lowercase and any contiguous run
/// of other characters becomes a single `-`, with leading/trailing `-` trimmed.
#[must_use]
pub fn normalize_host_slug(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut prev_dash = true;
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash {
            out.push('-');
            prev_dash = true;
        }
    }
    if out.ends_with('-') {
        out.pop();
    }
    if out.is_empty() {
        "unknown-host".to_owned()
    } else {
        out
    }
}

#[must_use]
pub fn current_platform() -> String {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => "macos-arm64".to_owned(),
        ("linux", "aarch64") => "linux-arm64".to_owned(),
        (os, arch) => format!("{os}-{arch}"),
    }
}

#[must_use]
pub fn collect_host_identity() -> HostIdentity {
    let os = std::env::consts::OS.to_owned();
    let arch = std::env::consts::ARCH.to_owned();
    let platform = current_platform();
    let cpu_brand = detect_cpu_brand().unwrap_or_else(|| format!("{os}-{arch}"));
    let host_slug = normalize_host_slug(&cpu_brand);
    let physical_cores = sysctl_u64("hw.physicalcpu").unwrap_or(0);
    let logical_cores = sysctl_u64("hw.logicalcpu")
        .unwrap_or_else(|| std::thread::available_parallelism().map_or(0, |n| n.get() as u64));
    let rustc_version = Command::new("rustc")
        .arg("--version")
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map_or_else(|| "unknown".to_owned(), |s| s.trim().to_owned());

    HostIdentity {
        host_id: format!("{os}-{arch}"),
        os,
        arch,
        platform,
        cpu_brand,
        host_slug,
        physical_cores,
        logical_cores,
        rustc_version,
    }
}

fn detect_cpu_brand() -> Option<String> {
    if let Some(brand) = sysctl_str("machdep.cpu.brand_string")
        && !brand.is_empty()
    {
        return Some(brand);
    }
    if let Ok(cpuinfo) = fs::read_to_string("/proc/cpuinfo") {
        for prefix in ["model name", "Model", "Hardware"] {
            for line in cpuinfo.lines() {
                if let Some(rest) = line.strip_prefix(prefix)
                    && let Some((_, val)) = rest.split_once(':')
                {
                    let trimmed = val.trim();
                    if !trimmed.is_empty() {
                        return Some(trimmed.to_owned());
                    }
                }
            }
        }
    }
    None
}

fn sysctl_str(key: &str) -> Option<String> {
    let out = Command::new("sysctl").args(["-n", key]).output().ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

fn sysctl_u64(key: &str) -> Option<u64> {
    sysctl_str(key)?.parse::<u64>().ok()
}

pub fn print_budget_table(rows: &[BudgetEvalRow]) {
    let id_w = rows
        .iter()
        .map(|r| r.id.len())
        .max()
        .unwrap_or(9)
        .max("orçamento".len());
    let meas_w = rows
        .iter()
        .map(|r| r.measured_display.len())
        .max()
        .unwrap_or(6)
        .max("medido".len());
    let lim_w = rows
        .iter()
        .map(|r| r.limit_display.len())
        .max()
        .unwrap_or(6)
        .max("limite".len());
    let head_w = rows
        .iter()
        .map(|r| r.headroom_display.len())
        .max()
        .unwrap_or(5)
        .max("folga".len());

    println!();
    println!(
        "{:<id_w$} | {:>meas_w$} | {:>lim_w$} | {:>head_w$} | status",
        "orçamento", "medido", "limite", "folga"
    );
    println!(
        "{:-<id_w$}-+-{:-<meas_w$}-+-{:-<lim_w$}-+-{:-<head_w$}-+-{:-<6}",
        "", "", "", "", ""
    );
    for r in rows {
        println!(
            "{:<id_w$} | {:>meas_w$} | {:>lim_w$} | {:>head_w$} | {}",
            r.id, r.measured_display, r.limit_display, r.headroom_display, r.status_label
        );
    }
}

/// Applies targeted numeric updates to matching `[[budget]]` blocks in `bench/budgets.toml`
/// while preserving comments and formatting.
pub fn update_budgets_file(path: &Path, updates: &[BudgetUpdate]) -> Result<(), String> {
    if updates.is_empty() {
        return Ok(());
    }
    let raw =
        fs::read_to_string(path).map_err(|e| format!("falha ao ler {}: {e}", path.display()))?;

    let mut sections: Vec<String> = Vec::new();
    let mut current = String::new();
    for line in raw.split_inclusive('\n') {
        if line.trim() == "[[budget]]" && !current.is_empty() {
            sections.push(current);
            current = String::new();
        }
        current.push_str(line);
    }
    if !current.is_empty() {
        sections.push(current);
    }

    for section in &mut sections {
        let Some(id_val) = extract_toml_string_field(section, "id") else {
            continue;
        };
        let Some(upd) = updates.iter().find(|u| u.id == id_val) else {
            continue;
        };
        let baseline_fmt = format_metric_number(upd.new_baseline);
        let limit_fmt = format_metric_number(upd.new_limit);
        *section = replace_toml_field_line(section, "baseline", &baseline_fmt);
        *section = replace_toml_field_line(section, "limit", &limit_fmt);
        *section = replace_toml_field_line(
            section,
            "source",
            &format!("\"{}\"", escape_toml_str(&upd.new_source)),
        );
    }

    let rewritten: String = sections.concat();
    fs::write(path, rewritten).map_err(|e| format!("falha ao gravar {}: {e}", path.display()))
}

fn format_metric_number(v: f64) -> String {
    if (v - v.round()).abs() < 1e-9 && v >= 0.0 {
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            clippy::cast_precision_loss
        )]
        let int_v = v.round() as u64;
        #[allow(clippy::cast_precision_loss)]
        if (v - (int_v as f64)).abs() < 1e-9 && v >= 1000.0 {
            return int_v.to_string();
        }
    }
    let s = format!("{v:.3}");
    let trimmed = s.trim_end_matches('0').trim_end_matches('.');
    if trimmed.contains('.') || s.contains('.') {
        format!("{v:.3}")
    } else {
        s
    }
}

fn extract_toml_string_field(section: &str, key: &str) -> Option<String> {
    for line in section.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix(key) {
            let rest = rest.trim_start();
            if let Some(val_part) = rest.strip_prefix('=') {
                let val_part = val_part.trim();
                if let Some(inner) = val_part.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
                    return Some(inner.to_owned());
                }
            }
        }
    }
    None
}

fn replace_toml_field_line(section: &str, key: &str, new_rhs: &str) -> String {
    let mut out = String::with_capacity(section.len() + 32);
    for line in section.split_inclusive('\n') {
        let line_no_nl = line.strip_suffix('\n').unwrap_or(line);
        let nl = if line.ends_with('\n') { "\n" } else { "" };
        let trimmed = line_no_nl.trim_start();
        let is_match = trimmed
            .strip_prefix(key)
            .is_some_and(|rest| rest.trim_start().starts_with('='));
        if is_match {
            let _ = write!(out, "{key} = {new_rhs}{nl}");
        } else {
            out.push_str(line);
        }
    }
    out
}

fn escape_toml_str(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::{BudgetEntry, BudgetsFile, normalize_host_slug, validate_budgets_file};

    fn sample_req_set() -> BTreeSet<String> {
        ["REQ-PRF-001", "REQ-PRF-003", "REQ-PRF-004", "REQ-PRF-005"]
            .into_iter()
            .map(str::to_owned)
            .collect()
    }

    fn pending_entry(tier: &str, stage: &str, req: &str) -> BudgetEntry {
        BudgetEntry {
            id: format!("{tier}.{stage}"),
            status: "pending".to_owned(),
            owner_task: Some("T08".to_owned()),
            tier: tier.to_owned(),
            platform: "all".to_owned(),
            host: None,
            runtime: "tract".to_owned(),
            stage: stage.to_owned(),
            metric: "p95_ms".to_owned(),
            baseline: None,
            limit: None,
            margin_rule: None,
            req: req.to_owned(),
            source: "targets.toml".to_owned(),
            notes: String::new(),
        }
    }

    fn valid_host_dev_file() -> BudgetsFile {
        BudgetsFile {
            schema_version: 1,
            budget: vec![
                BudgetEntry {
                    id: "host-dev.detect".to_owned(),
                    status: "active".to_owned(),
                    owner_task: None,
                    tier: "host-dev".to_owned(),
                    platform: "macos-arm64".to_owned(),
                    host: Some("apple-m1-pro".to_owned()),
                    runtime: "tract".to_owned(),
                    stage: "detect".to_owned(),
                    metric: "p95_ms".to_owned(),
                    baseline: Some(2.1),
                    limit: Some(3.0),
                    margin_rule: Some("ceil_0.5(baseline * 1.25)".to_owned()),
                    req: "REQ-PRF-003".to_owned(),
                    source: "test".to_owned(),
                    notes: String::new(),
                },
                BudgetEntry {
                    id: "host-dev.embed".to_owned(),
                    status: "active".to_owned(),
                    owner_task: None,
                    tier: "host-dev".to_owned(),
                    platform: "macos-arm64".to_owned(),
                    host: Some("apple-m1-pro".to_owned()),
                    runtime: "tract".to_owned(),
                    stage: "embed".to_owned(),
                    metric: "p95_ms".to_owned(),
                    baseline: Some(17.2),
                    limit: Some(22.0),
                    margin_rule: Some("ceil_0.5(baseline * 1.25)".to_owned()),
                    req: "REQ-PRF-003".to_owned(),
                    source: "test".to_owned(),
                    notes: String::new(),
                },
                pending_entry("host-dev", "frame_convert", "REQ-PRF-003"),
                pending_entry("host-dev", "quality", "REQ-PRF-003"),
                pending_entry("host-dev", "pad_passive", "REQ-PRF-003"),
            ],
        }
    }

    #[test]
    fn host_slug_normalization_matches_specification() {
        assert_eq!(normalize_host_slug("Apple M1 Pro"), "apple-m1-pro");
        assert_eq!(
            normalize_host_slug("AMD Ryzen 9 7950X 16-Core Processor"),
            "amd-ryzen-9-7950x-16-core-processor"
        );
    }

    #[test]
    fn rejects_nonexistent_requirement_id() {
        let mut file = valid_host_dev_file();
        if let Some(first) = file.budget.first_mut() {
            first.req = "REQ-ZZZ-999".to_owned();
        }
        let mut violations = Vec::new();
        validate_budgets_file(&file, &sample_req_set(), &mut violations);
        assert!(
            violations.iter().any(|v| v.contains("REQ-ZZZ-999")),
            "esperada falha para req inexistente, obtido: {violations:?}"
        );
    }

    #[test]
    fn rejects_missing_limit_without_pending_status() {
        let mut file = valid_host_dev_file();
        if let Some(first) = file.budget.first_mut() {
            first.limit = None;
        }
        let mut violations = Vec::new();
        validate_budgets_file(&file, &sample_req_set(), &mut violations);
        assert!(
            violations.iter().any(|v| v.contains("pending")),
            "esperada falha para orçamento sem número e sem pending, obtido: {violations:?}"
        );
    }

    #[test]
    fn rejects_active_perf_budget_without_host_selector() {
        let mut file = valid_host_dev_file();
        if let Some(first) = file.budget.first_mut() {
            first.host = None;
        }
        let mut violations = Vec::new();
        validate_budgets_file(&file, &sample_req_set(), &mut violations);
        assert!(
            violations.iter().any(|v| v.contains("host")),
            "esperada falha para orçamento de latência sem host, obtido: {violations:?}"
        );
    }
}
