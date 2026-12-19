use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::gates::GateCtx;

const REQUIRED_PHASES: &[&str] = &["poc", "mvp", "alpha", "beta", "v1"];
const REQUIRED_STATUSES: &[&str] = &["accepted", "proposed", "deferred"];
const REQUIRED_KINDS: &[&str] = &[
    "functional",
    "performance",
    "security",
    "privacy",
    "compliance",
    "quality",
    "constraint",
];
const VALID_PRIORITIES: &[&str] = &["must", "should", "could"];
const VALID_VERIFICATIONS: &[&str] = &["test", "bench", "inspection", "analysis", "demo", "eval"];
const VALID_ADR_STATUSES: &[&str] = &["Proposto", "Aceito", "Rejeitado", "Substituído", "Obsoleto"];
const VALID_TIERS: &[&str] = &["low", "mid", "high"];
const REQUIRED_STAGES: &[&str] = &[
    "cold_start",
    "time_to_accepted_capture",
    "frame_to_decision",
    "active_challenge",
    "frame_convert",
    "detect",
    "quality",
    "embed",
    "pad_passive",
];
const VALID_STAGE_KINDS: &[&str] = &["end_to_end", "component"];
const VALID_SIZE_CATEGORIES: &[&str] = &["total", "core", "model", "bindings"];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RequirementsFile {
    req: Vec<Requirement>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Requirement {
    id: String,
    title: String,
    statement: String,
    kind: String,
    priority: String,
    phase: String,
    sources: Vec<String>,
    verification: String,
    status: String,
    #[serde(default)]
    adrs: Vec<String>,
    #[serde(default)]
    notes: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TargetsFile {
    device_tier: Vec<DeviceTier>,
    stage_target: Vec<StageTarget>,
    size_budget: Vec<SizeBudget>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DeviceTier {
    tier: String,
    criteria: String,
    reference_devices: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StageTarget {
    stage: String,
    kind: String,
    tier: String,
    req: String,
    provisional: bool,
    p50_ms: MetricValue,
    p95_ms: MetricValue,
    p99_ms: MetricValue,
    peak_rss_mb: MetricValue,
    #[serde(default)]
    notes: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SizeBudget {
    component: String,
    category: String,
    abi: String,
    req: String,
    provisional: bool,
    download_mb: MetricValue,
    installed_mb: MetricValue,
    #[serde(default)]
    notes: String,
}

#[derive(Clone, Deserialize)]
#[serde(untagged)]
enum MetricValue {
    Int(i64),
    Float(f64),
    Text(String),
}

impl MetricValue {
    fn validate(&self, file: &str, item: &str, field: &str, violations: &mut Vec<String>) -> bool {
        match self {
            Self::Int(v) => {
                if *v < 0 {
                    violations.push(format!(
                        "{file}: {item}: campo `{field}` não pode ser negativo ({v})"
                    ));
                }
                true
            }
            Self::Float(v) => {
                if !v.is_finite() || *v < 0.0 {
                    violations.push(format!(
                        "{file}: {item}: campo `{field}` deve ser número finito não negativo ({v})"
                    ));
                }
                true
            }
            Self::Text(s) => {
                if s != "TBD" {
                    violations.push(format!(
                        "{file}: {item}: campo `{field}` textual deve ser \"TBD\", obtido {s:?}"
                    ));
                }
                false
            }
        }
    }

    fn display_cell(&self) -> String {
        match self {
            Self::Int(v) => v.to_string(),
            Self::Float(v) => format!("{v}"),
            Self::Text(s) => s.clone(),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CoverageFile {
    item: Vec<CoverageItem>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CoverageItem {
    source: String,
    covered_by: Vec<String>,
}

/// Validates requirements, targets, coverage, ADRs, Markdown relative links, and `REQUIREMENTS.md` sync.
pub fn gate_docs(ctx: &GateCtx) -> Result<(), String> {
    let mut violations = Vec::new();

    let (plan_sections, revision_refs) = load_plan_refs(&ctx.repo_root, &mut violations)?;
    let known_adrs = validate_adrs(&ctx.repo_root, &mut violations)?;

    let req_file = parse_toml_file::<RequirementsFile>(
        &ctx.repo_root.join("docs/requirements/requirements.toml"),
        "docs/requirements/requirements.toml",
    )?;
    let targets_file = parse_toml_file::<TargetsFile>(
        &ctx.repo_root.join("docs/requirements/targets.toml"),
        "docs/requirements/targets.toml",
    )?;
    let coverage_file = parse_toml_file::<CoverageFile>(
        &ctx.repo_root.join("docs/requirements/coverage.toml"),
        "docs/requirements/coverage.toml",
    )?;

    let known_reqs = validate_requirements(
        &req_file,
        &plan_sections,
        &revision_refs,
        &known_adrs,
        &mut violations,
    );
    validate_targets(&targets_file, &known_reqs, &mut violations);
    validate_coverage(&coverage_file, &known_reqs, &known_adrs, &mut violations);
    validate_markdown_links(&ctx.repo_root, &mut violations)?;
    validate_crate_req_references(&ctx.repo_root, &known_reqs, &mut violations)?;

    if !violations.is_empty() {
        return Err(format!(
            "violações de documentação/requisitos:\n  - {}",
            violations.join("\n  - ")
        ));
    }

    let rendered = render_requirements_md(&req_file, &targets_file, &coverage_file);
    let output_path = ctx.repo_root.join("docs/requirements/REQUIREMENTS.md");

    if ctx.write {
        if let Some(parent) = output_path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("falha ao criar diretório {}: {e}", parent.display()))?;
        }
        fs::write(&output_path, rendered.as_bytes())
            .map_err(|e| format!("falha ao escrever {}: {e}", output_path.display()))?;
        println!("Gerado {}", output_path.display());
        return Ok(());
    }

    match fs::read_to_string(&output_path) {
        Ok(existing) => {
            if existing != rendered {
                return Err(
                    "docs/requirements/REQUIREMENTS.md: arquivo gerado desatualizado; rode `cargo xtask docs --write` para regenerar"
                        .to_owned(),
                );
            }
        }
        Err(err) => {
            return Err(format!(
                "docs/requirements/REQUIREMENTS.md: falha ao ler arquivo gerado ({err}); rode `cargo xtask docs --write`"
            ));
        }
    }

    Ok(())
}

fn parse_toml_file<T: for<'de> Deserialize<'de>>(path: &Path, rel: &str) -> Result<T, String> {
    let raw = fs::read_to_string(path).map_err(|e| format!("{rel}: falha ao ler arquivo: {e}"))?;
    toml::from_str(&raw).map_err(|e| format!("{rel}: TOML inválido: {e}"))
}

/// Identificadores citáveis do plano original e da revisão (`docs/requirements/plan-refs.toml`).
///
/// O conteúdo dos planos é local (`docs/plans/` não é versionado); o gate valida as citações
/// `plan.md §N` e `plan-revised.md P/L/A` apenas contra esta lista de identificadores.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PlanRefsFile {
    sections: Vec<u32>,
    revision_refs: Vec<String>,
}

fn load_plan_refs(
    repo_root: &Path,
    violations: &mut Vec<String>,
) -> Result<(BTreeSet<u32>, BTreeSet<String>), String> {
    const REL: &str = "docs/requirements/plan-refs.toml";
    let file = parse_toml_file::<PlanRefsFile>(&repo_root.join(REL), REL)?;
    let sections: BTreeSet<u32> = file.sections.into_iter().collect();
    let refs: BTreeSet<String> = file.revision_refs.into_iter().collect();
    if sections.is_empty() {
        violations.push(format!("{REL}: `sections` vazio"));
    }
    if refs.is_empty() {
        violations.push(format!("{REL}: `revision_refs` vazio"));
    }
    for r in &refs {
        let valid = r.len() >= 2
            && matches!(r.as_bytes()[0], b'P' | b'L' | b'A')
            && r[1..].bytes().all(|b| b.is_ascii_digit());
        if !valid {
            violations.push(format!(
                "{REL}: referência de revisão inválida `{r}` (esperado P<n>, L<n> ou A<n>)"
            ));
        }
    }
    Ok((sections, refs))
}

fn validate_adrs(
    repo_root: &Path,
    violations: &mut Vec<String>,
) -> Result<BTreeSet<String>, String> {
    let adr_dir = repo_root.join("docs/adr");
    let entries =
        fs::read_dir(&adr_dir).map_err(|e| format!("docs/adr: falha ao listar diretório: {e}"))?;

    let mut files = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|e| format!("docs/adr: falha ao ler entrada: {e}"))?;
        let path = entry.path();
        if path.is_file() {
            files.push(path);
        }
    }
    files.sort();

    let mut seen_numbers = BTreeSet::new();
    let mut known_adrs = BTreeSet::new();

    for path in files {
        let Some(file_name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !Path::new(file_name)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
        {
            violations.push(format!(
                "docs/adr/{file_name}: arquivo não Markdown não permitido em docs/adr"
            ));
            continue;
        }

        let Some(num) = parse_adr_filename(file_name) else {
            violations.push(format!(
                "docs/adr/{file_name}: nome fora do padrão `NNNN-slug.md`"
            ));
            continue;
        };

        if !seen_numbers.insert(num.clone()) {
            violations.push(format!(
                "docs/adr/{file_name}: número de ADR duplicado `{num}`"
            ));
        }

        known_adrs.insert(format!("ADR-{num}"));

        if file_name == "0000-template.md" {
            continue;
        }

        let content = fs::read_to_string(&path)
            .map_err(|e| format!("docs/adr/{file_name}: falha ao ler arquivo: {e}"))?;
        validate_adr_status(&format!("docs/adr/{file_name}"), &content, violations);
    }

    Ok(known_adrs)
}

fn parse_adr_filename(file_name: &str) -> Option<String> {
    let stem = file_name.strip_suffix(".md")?;
    if stem.len() < 6 {
        return None;
    }
    let (num, rest) = stem.split_at(4);
    if !num.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let slug = rest.strip_prefix('-')?;
    if slug.is_empty()
        || !slug
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    {
        return None;
    }
    Some(num.to_owned())
}

fn validate_adr_status(rel_path: &str, content: &str, violations: &mut Vec<String>) {
    let mut found = None;
    for line in content.lines() {
        let trimmed = line.trim_end_matches('\r').trim();
        if let Some(status) = trimmed.strip_prefix("- **Status:**") {
            found = Some(status.trim().to_owned());
            break;
        }
    }

    match found {
        None => {
            violations.push(format!(
                "{rel_path}: linha obrigatória `- **Status:** <valor>` ausente"
            ));
        }
        Some(status) => {
            if !VALID_ADR_STATUSES.contains(&status.as_str()) {
                violations.push(format!(
                    "{rel_path}: status de ADR inválido `{status}` (esperado um de: {})",
                    VALID_ADR_STATUSES.join(", ")
                ));
            }
        }
    }
}

fn validate_requirements(
    req_file: &RequirementsFile,
    plan_sections: &BTreeSet<u32>,
    revision_refs: &BTreeSet<String>,
    known_adrs: &BTreeSet<String>,
    violations: &mut Vec<String>,
) -> BTreeSet<String> {
    const FILE: &str = "docs/requirements/requirements.toml";
    let mut known_reqs = BTreeSet::new();

    if req_file.req.is_empty() {
        violations.push(format!("{FILE}: lista `[[req]]` não pode estar vazia"));
        return known_reqs;
    }

    for req in &req_file.req {
        let id = req.id.as_str();
        if !is_valid_req_id(id) {
            violations.push(format!(
                "{FILE}: `{id}`: ID fora do padrão `REQ-[A-Z]{{2,3}}-\\d{{3}}`"
            ));
        } else if !known_reqs.insert(req.id.clone()) {
            violations.push(format!("{FILE}: `{id}`: ID de requisito duplicado"));
        }

        if req.title.trim().is_empty() {
            violations.push(format!("{FILE}: `{id}`: campo `title` vazio"));
        }
        if req.statement.trim().is_empty() {
            violations.push(format!("{FILE}: `{id}`: campo `statement` vazio"));
        }
        validate_enum(FILE, id, "kind", &req.kind, REQUIRED_KINDS, violations);
        validate_enum(
            FILE,
            id,
            "priority",
            &req.priority,
            VALID_PRIORITIES,
            violations,
        );
        validate_enum(FILE, id, "phase", &req.phase, REQUIRED_PHASES, violations);
        validate_enum(
            FILE,
            id,
            "verification",
            &req.verification,
            VALID_VERIFICATIONS,
            violations,
        );
        validate_enum(
            FILE,
            id,
            "status",
            &req.status,
            REQUIRED_STATUSES,
            violations,
        );

        if req.sources.is_empty() {
            violations.push(format!(
                "{FILE}: `{id}`: campo `sources` deve ter ao menos 1 origem"
            ));
        }
        for src in &req.sources {
            validate_source(FILE, id, src, plan_sections, revision_refs, violations);
        }

        for adr in &req.adrs {
            if !is_valid_adr_id(adr) || !known_adrs.contains(adr) {
                violations.push(format!(
                    "{FILE}: `{id}`: ADR inexistente em `adrs`: `{adr}`"
                ));
            }
        }
    }

    known_reqs
}

fn validate_enum(
    file: &str,
    item: &str,
    field: &str,
    value: &str,
    allowed: &[&str],
    violations: &mut Vec<String>,
) {
    if !allowed.contains(&value) {
        violations.push(format!(
            "{file}: `{item}`: valor inválido `{value}` em `{field}` (esperado: {})",
            allowed.join(" | ")
        ));
    }
}

fn validate_source(
    file: &str,
    req_id: &str,
    src: &str,
    plan_sections: &BTreeSet<u32>,
    revision_refs: &BTreeSet<String>,
    violations: &mut Vec<String>,
) {
    if let Some(sec_str) = src.strip_prefix("plan.md §") {
        if sec_str.is_empty() || !sec_str.bytes().all(|b| b.is_ascii_digit()) {
            violations.push(format!(
                "{file}: `{req_id}`: referência de seção inválida `{src}` em `sources`"
            ));
            return;
        }
        match sec_str.parse::<u32>() {
            Ok(num) if plan_sections.contains(&num) => {}
            _ => {
                violations.push(format!(
                    "{file}: `{req_id}`: seção inexistente em `plan.md`: `{src}`"
                ));
            }
        }
    } else if let Some(rev_ref) = src.strip_prefix("plan-revised.md ") {
        if !revision_refs.contains(rev_ref) {
            violations.push(format!(
                "{file}: `{req_id}`: referência de revisão inválida `{src}` (esperado P1–P5, L1–L7 ou A1–A4)"
            ));
        }
    } else {
        violations.push(format!(
            "{file}: `{req_id}`: origem inválida ou arquivo inexistente em `sources`: `{src}`"
        ));
    }
}

fn validate_targets(
    targets: &TargetsFile,
    known_reqs: &BTreeSet<String>,
    violations: &mut Vec<String>,
) {
    validate_device_tiers(&targets.device_tier, violations);
    validate_stage_targets(&targets.stage_target, known_reqs, violations);
    validate_size_budgets(&targets.size_budget, known_reqs, violations);
}

fn validate_device_tiers(tiers: &[DeviceTier], violations: &mut Vec<String>) {
    const FILE: &str = "docs/requirements/targets.toml";
    let mut seen_tiers = BTreeSet::new();

    for tier in tiers {
        validate_enum(
            FILE,
            &format!("device_tier({})", tier.tier),
            "tier",
            &tier.tier,
            VALID_TIERS,
            violations,
        );
        if !seen_tiers.insert(tier.tier.as_str()) {
            violations.push(format!(
                "{FILE}: faixa duplicada em `device_tier`: `{}`",
                tier.tier
            ));
        }
        if tier.criteria.trim().is_empty() {
            violations.push(format!(
                "{FILE}: device_tier `{}` com `criteria` vazio",
                tier.tier
            ));
        }
        if tier.reference_devices.trim().is_empty() {
            violations.push(format!(
                "{FILE}: device_tier `{}` com `reference_devices` vazio",
                tier.tier
            ));
        }
    }
    for required in VALID_TIERS {
        if !seen_tiers.contains(required) {
            violations.push(format!(
                "{FILE}: faixa obrigatória ausente em `device_tier`: `{required}`"
            ));
        }
    }
}

fn validate_stage_targets(
    stage_targets: &[StageTarget],
    known_reqs: &BTreeSet<String>,
    violations: &mut Vec<String>,
) {
    const FILE: &str = "docs/requirements/targets.toml";
    let mut seen_stages = BTreeSet::new();
    let mut seen_stage_tiers = BTreeSet::new();

    for target in stage_targets {
        let label = format!("stage_target({}/{})", target.stage, target.tier);
        if target.stage.trim().is_empty() {
            violations.push(format!("{FILE}: `{label}` com `stage` vazio"));
        } else {
            seen_stages.insert(target.stage.as_str());
        }
        validate_enum(
            FILE,
            &label,
            "kind",
            &target.kind,
            VALID_STAGE_KINDS,
            violations,
        );
        validate_enum(FILE, &label, "tier", &target.tier, VALID_TIERS, violations);
        if !seen_stage_tiers.insert((target.stage.as_str(), target.tier.as_str())) {
            violations.push(format!("{FILE}: `{label}` duplicado"));
        }
        if !known_reqs.contains(&target.req) {
            violations.push(format!(
                "{FILE}: `{label}`: `req` inválido ou inexistente `{}`",
                target.req
            ));
        }
        if !target.provisional {
            violations.push(format!(
                "{FILE}: `{label}`: `provisional` deve ser `true` antes dos benchmarks"
            ));
        }
        let has_num = target.p50_ms.validate(FILE, &label, "p50_ms", violations)
            | target.p95_ms.validate(FILE, &label, "p95_ms", violations)
            | target.p99_ms.validate(FILE, &label, "p99_ms", violations)
            | target
                .peak_rss_mb
                .validate(FILE, &label, "peak_rss_mb", violations);
        if has_num && target.notes.trim().is_empty() {
            violations.push(format!(
                "{FILE}: `{label}`: valor numérico exige `notes` explicando a derivação"
            ));
        }
    }

    for required_stage in REQUIRED_STAGES {
        if !seen_stages.contains(required_stage) {
            violations.push(format!(
                "{FILE}: estágio obrigatório ausente em `stage_target`: `{required_stage}`"
            ));
        }
        for required_tier in VALID_TIERS {
            if !seen_stage_tiers.contains(&(required_stage, required_tier)) {
                violations.push(format!(
                    "{FILE}: combinação estágio×faixa ausente: `{required_stage}/{required_tier}`"
                ));
            }
        }
    }
}

fn validate_size_budgets(
    size_budgets: &[SizeBudget],
    known_reqs: &BTreeSet<String>,
    violations: &mut Vec<String>,
) {
    const FILE: &str = "docs/requirements/targets.toml";
    let mut seen_components = BTreeSet::new();

    for budget in size_budgets {
        let label = format!("size_budget({})", budget.component);
        if budget.component.trim().is_empty() {
            violations.push(format!("{FILE}: `size_budget` com `component` vazio"));
        } else if !seen_components.insert(budget.component.as_str()) {
            violations.push(format!(
                "{FILE}: componente duplicado em `size_budget`: `{}`",
                budget.component
            ));
        }
        validate_enum(
            FILE,
            &label,
            "category",
            &budget.category,
            VALID_SIZE_CATEGORIES,
            violations,
        );
        if budget.abi.trim().is_empty() {
            violations.push(format!("{FILE}: `{label}` com `abi` vazio"));
        }
        if !known_reqs.contains(&budget.req) {
            violations.push(format!(
                "{FILE}: `{label}`: `req` inválido ou inexistente `{}`",
                budget.req
            ));
        }
        if !budget.provisional {
            violations.push(format!(
                "{FILE}: `{label}`: `provisional` deve ser `true` antes das medições"
            ));
        }
        let has_num = budget
            .download_mb
            .validate(FILE, &label, "download_mb", violations)
            | budget
                .installed_mb
                .validate(FILE, &label, "installed_mb", violations);
        if has_num && budget.notes.trim().is_empty() {
            violations.push(format!(
                "{FILE}: `{label}`: valor numérico exige `notes` explicando a derivação"
            ));
        }
    }
}

fn validate_coverage(
    coverage: &CoverageFile,
    known_reqs: &BTreeSet<String>,
    known_adrs: &BTreeSet<String>,
    violations: &mut Vec<String>,
) {
    const FILE: &str = "docs/requirements/coverage.toml";
    let mut seen_sources = BTreeSet::new();

    if coverage.item.is_empty() {
        violations.push(format!("{FILE}: lista `[[item]]` não pode estar vazia"));
        return;
    }

    for item in &coverage.item {
        let src = item.source.trim();
        if src.is_empty() {
            violations.push(format!("{FILE}: item com `source` vazio"));
            continue;
        }
        if !seen_sources.insert(src.to_owned()) {
            violations.push(format!("{FILE}: `source` duplicada: `{src}`"));
        }
        if item.covered_by.is_empty() {
            violations.push(format!(
                "{FILE}: `{src}`: `covered_by` não pode estar vazio"
            ));
        }
        for target_id in &item.covered_by {
            let valid = known_reqs.contains(target_id) || known_adrs.contains(target_id);
            if !valid {
                violations.push(format!(
                    "{FILE}: `{src}`: referência inexistente em `covered_by`: `{target_id}`"
                ));
            }
        }
    }
}

fn validate_markdown_links(repo_root: &Path, violations: &mut Vec<String>) -> Result<(), String> {
    let mut md_files = Vec::new();

    for root_doc in ["README.md", "CONTRIBUTING.md"] {
        let path = repo_root.join(root_doc);
        if path.is_file() {
            md_files.push(path);
        }
    }

    let docs_dir = repo_root.join("docs");
    if docs_dir.is_dir() {
        collect_markdown_files(repo_root, &docs_dir, &mut md_files)?;
    }

    md_files.sort();

    for path in md_files {
        let rel = path
            .strip_prefix(repo_root)
            .unwrap_or(&path)
            .display()
            .to_string();
        let content =
            fs::read_to_string(&path).map_err(|e| format!("{rel}: falha ao ler arquivo: {e}"))?;
        let parent_dir = path.parent().unwrap_or(repo_root);

        for (line_no, raw_target) in extract_markdown_link_targets(&content) {
            let Some(clean_path) = normalize_relative_target(&raw_target) else {
                continue;
            };
            let resolved = parent_dir.join(clean_path);
            if !resolved.exists() {
                violations.push(format!(
                    "{rel}:{line_no}: link relativo quebrado `{raw_target}` (arquivo `{clean_path}` não encontrado)"
                ));
            }
        }
    }

    Ok(())
}

fn collect_markdown_files(
    repo_root: &Path,
    dir: &Path,
    out: &mut Vec<PathBuf>,
) -> Result<(), String> {
    let mut entries = Vec::new();
    for entry in fs::read_dir(dir).map_err(|e| format!("falha ao listar {}: {e}", dir.display()))? {
        let entry = entry.map_err(|e| format!("falha ao ler entrada: {e}"))?;
        entries.push(entry.path());
    }
    entries.sort();

    for path in entries {
        let rel = path.strip_prefix(repo_root).unwrap_or(&path);
        if rel == Path::new("docs/orchestration/tasks") {
            continue;
        }
        if path.is_dir() {
            collect_markdown_files(repo_root, &path, out)?;
        } else if path.extension().and_then(|e| e.to_str()) == Some("md") {
            out.push(path);
        }
    }

    Ok(())
}

fn extract_markdown_link_targets(content: &str) -> Vec<(usize, String)> {
    let mut results = Vec::new();
    let mut fence: Option<(char, usize)> = None;

    for (idx, raw_line) in content.lines().enumerate() {
        let line_no = idx + 1;
        let line = raw_line.trim_end_matches('\r');
        let trimmed = line.trim_start();

        if let Some((fc, flen)) = fence {
            let count = trimmed.chars().take_while(|&c| c == fc).count();
            if count >= flen && trimmed[count..].trim().is_empty() {
                fence = None;
            }
            continue;
        }

        if let Some(first) = trimmed.chars().next()
            && (first == '`' || first == '~')
        {
            let count = trimmed.chars().take_while(|&c| c == first).count();
            if count >= 3 {
                fence = Some((first, count));
                continue;
            }
        }

        scan_line_links(line, line_no, &mut results);
    }

    results
}

fn scan_line_links(line: &str, line_no: usize, out: &mut Vec<(usize, String)>) {
    let bytes = line.as_bytes();
    let mut i = 0;

    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i = next_char_boundary(line, i + 1);
            continue;
        }
        if bytes[i] == b'`' {
            i = skip_inline_code(bytes, i);
            continue;
        }
        if bytes[i] == b'['
            && let Some((close_bracket, target, after_paren)) = parse_link_at(line, i)
        {
            out.push((line_no, target));
            i = after_paren.max(close_bracket + 1);
            continue;
        }
        i = next_char_boundary(line, i);
    }
}

fn next_char_boundary(s: &str, idx: usize) -> usize {
    if idx >= s.len() {
        return s.len();
    }
    let mut next = idx + 1;
    while next < s.len() && !s.is_char_boundary(next) {
        next += 1;
    }
    next
}

fn skip_inline_code(bytes: &[u8], start: usize) -> usize {
    let mut ticks = 0;
    while start + ticks < bytes.len() && bytes[start + ticks] == b'`' {
        ticks += 1;
    }
    let mut j = start + ticks;
    while j < bytes.len() {
        if bytes[j] == b'`' {
            let mut close_ticks = 0;
            while j + close_ticks < bytes.len() && bytes[j + close_ticks] == b'`' {
                close_ticks += 1;
            }
            if close_ticks == ticks {
                return j + close_ticks;
            }
            j += close_ticks;
        } else {
            j += 1;
        }
    }
    start + ticks
}

fn parse_link_at(line: &str, open_bracket: usize) -> Option<(usize, String, usize)> {
    let bytes = line.as_bytes();
    let mut depth = 1_usize;
    let mut i = open_bracket + 1;

    while i < bytes.len() && depth > 0 {
        match bytes[i] {
            b'\\' => i += 2,
            b'`' => i = skip_inline_code(bytes, i),
            b'[' => {
                depth += 1;
                i += 1;
            }
            b']' => {
                depth -= 1;
                if depth == 0 {
                    break;
                }
                i += 1;
            }
            _ => i += 1,
        }
    }

    if depth != 0 || i + 1 >= bytes.len() || bytes[i + 1] != b'(' {
        return None;
    }

    let close_bracket = i;
    let mut p_depth = 1_usize;
    let mut j = i + 2;
    while j < bytes.len() && p_depth > 0 {
        match bytes[j] {
            b'\\' => j += 2,
            b'(' => {
                p_depth += 1;
                j += 1;
            }
            b')' => {
                p_depth -= 1;
                if p_depth == 0 {
                    let raw = &line[i + 2..j];
                    let target = extract_destination(raw);
                    return Some((close_bracket, target, j + 1));
                }
                j += 1;
            }
            _ => j += 1,
        }
    }

    None
}

fn extract_destination(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Some(after_lt) = trimmed.strip_prefix('<')
        && let Some(end) = after_lt.find('>')
    {
        return after_lt[..end].trim().to_owned();
    }
    trimmed
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .to_owned()
}

fn normalize_relative_target(raw: &str) -> Option<&str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.starts_with('#') {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("mailto:")
    {
        return None;
    }
    let without_fragment = trimmed.split('#').next().unwrap_or(trimmed);
    let without_query = without_fragment
        .split('?')
        .next()
        .unwrap_or(without_fragment);
    if without_query.is_empty() {
        None
    } else {
        Some(without_query)
    }
}

fn is_valid_req_id(id: &str) -> bool {
    let Some(rest) = id.strip_prefix("REQ-") else {
        return false;
    };
    let Some((area, num)) = rest.split_once('-') else {
        return false;
    };
    (2..=3).contains(&area.len())
        && area.bytes().all(|b| b.is_ascii_uppercase())
        && num.len() == 3
        && num.bytes().all(|b| b.is_ascii_digit())
}

fn is_valid_adr_id(id: &str) -> bool {
    let Some(num) = id.strip_prefix("ADR-") else {
        return false;
    };
    num.len() == 4 && num.bytes().all(|b| b.is_ascii_digit())
}

fn req_area(id: &str) -> &str {
    id.strip_prefix("REQ-")
        .and_then(|rest| rest.split_once('-'))
        .map_or("?", |(area, _)| area)
}

fn render_requirements_md(
    req_file: &RequirementsFile,
    targets: &TargetsFile,
    coverage: &CoverageFile,
) -> String {
    let mut out = String::new();
    out.push_str(
        "<!-- GERADO AUTOMATICAMENTE POR `cargo xtask docs --write`. NÃO EDITE À MÃO. -->\n\n",
    );
    out.push_str("# Requisitos e Rastreabilidade — Vultus\n\n");
    out.push_str("> Documento gerado automaticamente a partir de [requirements.toml](requirements.toml), [targets.toml](targets.toml) e [coverage.toml](coverage.toml). Não edite manualmente.\n\n");

    render_summary_sections(&mut out, req_file);
    render_requirements_by_area(&mut out, req_file);
    render_targets_section(&mut out, targets);
    render_coverage_section(&mut out, coverage);

    out
}

fn render_summary_sections(out: &mut String, req_file: &RequirementsFile) {
    let total = req_file.req.len();
    let mut by_phase: BTreeMap<&str, usize> = BTreeMap::new();
    let mut by_status: BTreeMap<&str, usize> = BTreeMap::new();
    let mut by_kind: BTreeMap<&str, usize> = BTreeMap::new();
    let mut by_area: BTreeMap<&str, usize> = BTreeMap::new();

    for req in &req_file.req {
        *by_phase.entry(req.phase.as_str()).or_default() += 1;
        *by_status.entry(req.status.as_str()).or_default() += 1;
        *by_kind.entry(req.kind.as_str()).or_default() += 1;
        *by_area.entry(req_area(&req.id)).or_default() += 1;
    }

    out.push_str("## 1. Resumo quantitativo\n\n");
    let _ = writeln!(out, "Total de requisitos: **{total}**\n");

    out.push_str("### Por fase (`phase`)\n\n| Fase | Quantidade |\n|---|---:|\n");
    for phase in REQUIRED_PHASES {
        let count = by_phase.get(phase).copied().unwrap_or(0);
        let _ = writeln!(out, "| `{phase}` | {count} |");
    }
    let _ = writeln!(out, "| **Total** | **{total}** |\n");

    out.push_str("### Por status (`status`)\n\n| Status | Quantidade |\n|---|---:|\n");
    for status in REQUIRED_STATUSES {
        let count = by_status.get(status).copied().unwrap_or(0);
        let _ = writeln!(out, "| `{status}` | {count} |");
    }
    let _ = writeln!(out, "| **Total** | **{total}** |\n");

    out.push_str("### Por tipo (`kind`)\n\n| Tipo | Quantidade |\n|---|---:|\n");
    for kind in REQUIRED_KINDS {
        let count = by_kind.get(kind).copied().unwrap_or(0);
        let _ = writeln!(out, "| `{kind}` | {count} |");
    }
    let _ = writeln!(out, "| **Total** | **{total}** |\n");

    out.push_str("### Por área\n\n| Área | Quantidade |\n|---|---:|\n");
    for (area, count) in by_area {
        let _ = writeln!(out, "| `{area}` | {count} |");
    }
    let _ = writeln!(out, "| **Total** | **{total}** |\n");
}

fn render_requirements_by_area(out: &mut String, req_file: &RequirementsFile) {
    let mut grouped: BTreeMap<&str, Vec<&Requirement>> = BTreeMap::new();
    for req in &req_file.req {
        grouped.entry(req_area(&req.id)).or_default().push(req);
    }

    out.push_str("## 2. Requisitos por área\n\n");
    for (area, mut items) in grouped {
        items.sort_by(|a, b| a.id.cmp(&b.id));
        let _ = writeln!(out, "### Área `{area}` ({})\n", items.len());
        out.push_str(
            "| ID | Título | Declaração | Tipo | Prioridade | Fase | Status | Verificação | Fontes | ADRs | Notas |\n",
        );
        out.push_str("|---|---|---|---|---|---|---|---|---|---|---|\n");
        for r in items {
            let mut sources = r.sources.clone();
            sources.sort();
            let mut adrs = r.adrs.clone();
            adrs.sort();
            let adrs_cell = if adrs.is_empty() {
                "-".to_owned()
            } else {
                adrs.join(", ")
            };
            let notes_cell = if r.notes.trim().is_empty() {
                "-".to_owned()
            } else {
                escape_md_cell(&r.notes)
            };
            let _ = writeln!(
                out,
                "| `{}` | {} | {} | `{}` | `{}` | `{}` | `{}` | `{}` | {} | {} | {} |",
                r.id,
                escape_md_cell(&r.title),
                escape_md_cell(&r.statement),
                r.kind,
                r.priority,
                r.phase,
                r.status,
                r.verification,
                escape_md_cell(&sources.join(", ")),
                escape_md_cell(&adrs_cell),
                notes_cell,
            );
        }
        out.push('\n');
    }
}

fn render_targets_section(out: &mut String, targets: &TargetsFile) {
    out.push_str("## 3. Metas de performance e tamanho (`targets.toml`)\n\n");

    let mut tiers: Vec<&DeviceTier> = targets.device_tier.iter().collect();
    tiers.sort_by_key(|t| tier_order(&t.tier));
    out.push_str("### Faixas de aparelho\n\n| Faixa | Critério de hardware | Aparelhos de referência |\n|---|---|---|\n");
    for t in tiers {
        let _ = writeln!(
            out,
            "| `{}` | {} | {} |",
            t.tier,
            escape_md_cell(&t.criteria),
            escape_md_cell(&t.reference_devices)
        );
    }
    out.push('\n');

    let mut stages: Vec<&StageTarget> = targets.stage_target.iter().collect();
    stages.sort_by_key(|s| (stage_order(&s.stage), s.stage.as_str(), tier_order(&s.tier)));
    out.push_str("### Latência e memória por estágio × faixa\n\n| Estágio | Escopo | Faixa | Requisito | p50 (ms) | p95 (ms) | p99 (ms) | Pico RSS (MB) | Notas |\n|---|---|---|---|---:|---:|---:|---:|---|\n");
    for s in stages {
        let _ = writeln!(
            out,
            "| `{}` | `{}` | `{}` | `{}` | {} | {} | {} | {} | {} |",
            s.stage,
            s.kind,
            s.tier,
            s.req,
            s.p50_ms.display_cell(),
            s.p95_ms.display_cell(),
            s.p99_ms.display_cell(),
            s.peak_rss_mb.display_cell(),
            escape_md_cell(&s.notes),
        );
    }
    out.push('\n');

    let mut budgets: Vec<&SizeBudget> = targets.size_budget.iter().collect();
    budgets.sort_by_key(|b| (size_category_order(&b.category), b.component.as_str()));
    out.push_str("### Orçamento de tamanho por componente\n\n| Componente | Categoria | ABI | Requisito | Download (MB) | Instalado (MB) | Notas |\n|---|---|---|---|---:|---:|---|\n");
    for b in budgets {
        let _ = writeln!(
            out,
            "| `{}` | `{}` | `{}` | `{}` | {} | {} | {} |",
            b.component,
            b.category,
            b.abi,
            b.req,
            b.download_mb.display_cell(),
            b.installed_mb.display_cell(),
            escape_md_cell(&b.notes),
        );
    }
    out.push('\n');
}

fn render_coverage_section(out: &mut String, coverage: &CoverageFile) {
    let mut items: Vec<&CoverageItem> = coverage.item.iter().collect();
    items.sort_by_key(|c| (coverage_sort_key(&c.source), c.source.as_str()));

    out.push_str("## 4. Matriz de cobertura (`coverage.toml`)\n\n");
    out.push_str("| Fonte | Coberto por |\n|---|---|\n");
    for item in items {
        let mut refs = item.covered_by.clone();
        refs.sort();
        let _ = writeln!(
            out,
            "| {} | {} |",
            escape_md_cell(&item.source),
            escape_md_cell(&refs.join(", "))
        );
    }
}

fn escape_md_cell(s: &str) -> String {
    s.replace('|', "\\|").replace('\n', " ")
}

fn tier_order(tier: &str) -> usize {
    VALID_TIERS
        .iter()
        .position(|&t| t == tier)
        .unwrap_or(usize::MAX)
}

fn stage_order(stage: &str) -> usize {
    REQUIRED_STAGES
        .iter()
        .position(|&s| s == stage)
        .unwrap_or(usize::MAX)
}

fn size_category_order(cat: &str) -> usize {
    VALID_SIZE_CATEGORIES
        .iter()
        .position(|&c| c == cat)
        .unwrap_or(usize::MAX)
}

fn coverage_sort_key(source: &str) -> (u8, u32) {
    if source.starts_with("plan.md §16") {
        (0, 0)
    } else if source.starts_with("plan.md §17") {
        let num = source
            .split_whitespace()
            .nth(2)
            .and_then(|s| s.trim_start_matches('R').parse::<u32>().ok())
            .unwrap_or(0);
        (1, num)
    } else if let Some(rest) = source.strip_prefix("plan-revised.md ") {
        let tag = rest.split_whitespace().next().unwrap_or("");
        let (group, num_str) = if let Some(n) = tag.strip_prefix('P') {
            (2, n)
        } else if let Some(n) = tag.strip_prefix('L') {
            (3, n)
        } else if let Some(n) = tag.strip_prefix('A') {
            (4, n)
        } else {
            (5, "0")
        };
        (group, num_str.parse::<u32>().unwrap_or(0))
    } else {
        (6, 0)
    }
}

fn validate_crate_req_references(
    repo_root: &Path,
    known_reqs: &BTreeSet<String>,
    violations: &mut Vec<String>,
) -> Result<(), String> {
    let crates_dir = repo_root.join("crates");
    if !crates_dir.is_dir() {
        return Ok(());
    }

    let mut rs_files = Vec::new();
    collect_rs_files(&crates_dir, &mut rs_files)?;
    rs_files.sort();

    for path in rs_files {
        let rel = path
            .strip_prefix(repo_root)
            .unwrap_or(&path)
            .display()
            .to_string();
        let content =
            fs::read_to_string(&path).map_err(|e| format!("{rel}: falha ao ler arquivo: {e}"))?;

        for (idx, line) in content.lines().enumerate() {
            let line_no = idx + 1;
            for req_id in extract_req_refs_from_line(line) {
                if !known_reqs.contains(&req_id) {
                    violations.push(format!(
                        "{rel}:{line_no}: requisito inexistente citado em código Rust: `{req_id}`"
                    ));
                }
            }
        }
    }

    Ok(())
}

fn collect_rs_files(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
    let mut entries = Vec::new();
    for entry in fs::read_dir(dir).map_err(|e| format!("falha ao listar {}: {e}", dir.display()))? {
        let entry = entry.map_err(|e| format!("falha ao ler entrada: {e}"))?;
        entries.push(entry.path());
    }
    entries.sort();

    for path in entries {
        if path.is_dir() {
            collect_rs_files(&path, out)?;
        } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
            out.push(path);
        }
    }
    Ok(())
}

fn extract_req_refs_from_line(line: &str) -> Vec<String> {
    let mut found = Vec::new();
    let bytes = line.as_bytes();
    let mut i = 0;

    while i + 4 <= bytes.len() {
        if bytes.get(i..i + 4) == Some(b"REQ-") {
            let start = i;
            let mut end = i + 4;
            while let Some(&b) = bytes.get(end) {
                if b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'-' {
                    end += 1;
                } else {
                    break;
                }
            }
            if let Some(candidate) = line.get(start..end) {
                let trimmed = candidate.trim_end_matches('-');
                if trimmed.len() > 4 {
                    found.push(trimmed.to_owned());
                }
            }
            i = end;
        } else {
            i += 1;
        }
    }

    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn req_id_validation() {
        assert!(is_valid_req_id("REQ-VER-001"));
        assert!(is_valid_req_id("REQ-QA-012"));
        assert!(!is_valid_req_id("REQ-V-001"));
        assert!(!is_valid_req_id("REQ-VER-01"));
        assert!(!is_valid_req_id("REQ-VER-0001"));
        assert!(!is_valid_req_id("REQ-ver-001"));
    }

    #[test]
    fn plan_refs_file_parses_identifiers_only() {
        let raw = "sections = [1, 16]\nrevision_refs = [\"P1\", \"L7\", \"A4\"]\n";
        let file: PlanRefsFile = toml::from_str(raw).unwrap();
        assert_eq!(file.sections, vec![1, 16]);
        assert_eq!(file.revision_refs, vec!["P1", "L7", "A4"]);
        assert!(toml::from_str::<PlanRefsFile>("sections = []\ntitulo = \"x\"\n").is_err());
    }

    #[test]
    fn markdown_links_ignore_code_and_external() {
        let md = concat!(
            "Texto `[ignorado](nao-existe.md)` e [ok](a.md#sec) e [web](https://example.com).\n",
            "```\n[fenced](nao-existe.md)\n```\n",
            "Mais [quebrado](b.md \"titulo\") e [ancora](#top) e [mail](mailto:a@b.com).\n",
        );
        let links = extract_markdown_link_targets(md);
        let rels: Vec<&str> = links
            .iter()
            .filter_map(|(_, t)| normalize_relative_target(t))
            .collect();
        assert_eq!(rels, vec!["a.md", "b.md"]);
    }

    #[test]
    fn adr_filename_validation() {
        assert_eq!(
            parse_adr_filename("0000-template.md"),
            Some("0000".to_owned())
        );
        assert_eq!(
            parse_adr_filename("0003-assurance.md"),
            Some("0003".to_owned())
        );
        assert_eq!(parse_adr_filename("003-curto.md"), None);
        assert_eq!(parse_adr_filename("0003-Maiuscula.md"), None);
        assert_eq!(parse_adr_filename("0003.md"), None);
    }

    #[test]
    fn crate_req_extraction_detects_valid_and_invalid_ids() {
        let line = "/// Refere `REQ-POL-001` e (REQ-ZZZ-999), ignora REQ_POL_001.";
        assert_eq!(
            extract_req_refs_from_line(line),
            vec!["REQ-POL-001", "REQ-ZZZ-999"]
        );
    }
}
