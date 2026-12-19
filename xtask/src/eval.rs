//! Offline evaluation of externally labelled biometric and PAD trials.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

const UNKNOWN_GROUP: &str = "unknown";

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct EvalInput {
    schema_version: u32,
    metadata: Metadata,
    thresholds: Thresholds,
    attempts: Vec<Attempt>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Metadata {
    dataset: String,
    dataset_version: String,
    model_version: String,
    device: String,
    conditions: String,
    configuration: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Thresholds {
    verification: f64,
    pad: f64,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Attempt {
    #[serde(rename = "attempt_id")]
    id: String,
    #[serde(default)]
    group: Option<String>,
    acquisition: Acquisition,
    enrollment: Enrollment,
    #[serde(default)]
    comparison: Option<Comparison>,
    #[serde(default)]
    presentation: Option<Presentation>,
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Acquisition {
    Succeeded,
    Failed,
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Enrollment {
    Succeeded,
    Failed,
    NotApplicable,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Comparison {
    class: ComparisonClass,
    score: f64,
    #[serde(default)]
    subject_groups: Option<[Option<String>; 2]>,
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
enum ComparisonClass {
    Genuine,
    Impostor,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Presentation {
    class: PresentationClass,
    score: f64,
    #[serde(default)]
    species: Option<String>,
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
enum PresentationClass {
    BonaFide,
    Attack,
}

#[derive(Debug, Serialize)]
struct EvalReport {
    report_version: u32,
    metadata: Metadata,
    thresholds: ThresholdsReport,
    verification: VerificationReport,
    pad: PadReport,
    operational: OperationalReport,
    limitations: Vec<&'static str>,
}

#[derive(Debug, Serialize)]
struct ThresholdsReport {
    verification: f64,
    pad: f64,
    verification_decision: &'static str,
    pad_decision: &'static str,
}

#[derive(Debug, Serialize)]
struct Rate {
    numerator: usize,
    denominator: usize,
    value: Option<f64>,
    unit: &'static str,
}

#[derive(Debug, Serialize)]
struct Eer {
    estimate: Option<f64>,
    genuine_pairs: usize,
    impostor_pairs: usize,
    method: &'static str,
}

#[derive(Debug, Serialize)]
struct VerificationReport {
    far: Rate,
    frr: Rate,
    eer: Eer,
    genuine_pairs: usize,
    impostor_pairs: usize,
}

#[derive(Debug, Serialize)]
struct PadReport {
    apcer_by_species: BTreeMap<String, Rate>,
    bpcer: Rate,
    acer_by_species: BTreeMap<String, Option<f64>>,
    attack_presentations: usize,
    bona_fide_presentations: usize,
}

#[derive(Debug, Serialize)]
struct GroupReport {
    far: Rate,
    frr: Rate,
    fta: Rate,
    fte: Rate,
}

#[derive(Debug, Serialize)]
struct OperationalReport {
    fta: Rate,
    fte: Rate,
    attempts: usize,
    enrollment_attempts: usize,
    by_group: BTreeMap<String, GroupReport>,
}

#[derive(Default)]
struct Counts {
    far_n: usize,
    far_d: usize,
    frr_n: usize,
    frr_d: usize,
    fta_n: usize,
    fta_d: usize,
    fte_n: usize,
    fte_d: usize,
}

#[derive(Default)]
struct SpeciesCounts {
    apcer_n: usize,
    apcer_d: usize,
}

impl Counts {
    fn report(&self) -> GroupReport {
        GroupReport {
            far: rate(self.far_n, self.far_d, "impostor_pairs"),
            frr: rate(self.frr_n, self.frr_d, "genuine_pairs"),
            fta: rate(self.fta_n, self.fta_d, "acquisition_attempts"),
            fte: rate(self.fte_n, self.fte_d, "enrollment_attempts"),
        }
    }
}

fn rate(numerator: usize, denominator: usize, unit: &'static str) -> Rate {
    Rate {
        numerator,
        denominator,
        value: (denominator != 0).then(|| fraction(numerator, denominator)),
        unit,
    }
}

fn fraction(numerator: usize, denominator: usize) -> f64 {
    // A floating rate is approximate for counts above f64's 52-bit integer precision.
    #[allow(clippy::cast_precision_loss)]
    {
        numerator as f64 / denominator as f64
    }
}

fn fail(message: &'static str) -> String {
    message.to_owned()
}

fn validate_text(value: &str) -> bool {
    !value.trim().is_empty()
}

fn comparison_group(groups: Option<&[Option<String>; 2]>) -> String {
    match groups {
        Some([Some(first), Some(second)]) if first == second => first.clone(),
        _ => UNKNOWN_GROUP.to_owned(),
    }
}

fn validate(input: &EvalInput) -> Result<(), String> {
    if input.schema_version != 1 {
        return Err(fail("versão de schema não suportada"));
    }
    let metadata = &input.metadata;
    if ![
        &metadata.dataset,
        &metadata.dataset_version,
        &metadata.model_version,
        &metadata.device,
        &metadata.conditions,
        &metadata.configuration,
    ]
    .into_iter()
    .all(|field| validate_text(field))
    {
        return Err(fail("metadado obrigatório ausente ou vazio"));
    }
    if !valid_unit(input.thresholds.verification) || !valid_unit(input.thresholds.pad) {
        return Err(fail("limiar não finito ou fora de [0,1]"));
    }

    let mut ids = BTreeSet::new();
    for attempt in &input.attempts {
        if !validate_text(&attempt.id) || !ids.insert(&attempt.id) {
            return Err(fail("identificador de tentativa vazio ou duplicado"));
        }
        if attempt
            .group
            .as_deref()
            .is_some_and(|group| !validate_text(group))
        {
            return Err(fail("grupo vazio"));
        }
        if matches!(attempt.acquisition, Acquisition::Failed)
            && !matches!(attempt.enrollment, Enrollment::NotApplicable)
        {
            return Err(fail("cadastro incompatível com falha de aquisição"));
        }
        if let Some(comparison) = &attempt.comparison {
            if !valid_unit(comparison.score) {
                return Err(fail("score de verificação não finito ou fora de [0,1]"));
            }
            if !matches!(attempt.acquisition, Acquisition::Succeeded) {
                return Err(fail("comparação incompatível com falha de aquisição"));
            }
            if matches!(attempt.enrollment, Enrollment::Failed) {
                return Err(fail("comparação incompatível com falha de cadastro"));
            }
            if let Some(groups) = &comparison.subject_groups
                && groups.iter().flatten().any(|group| !validate_text(group))
            {
                return Err(fail("grupo de sujeito vazio"));
            }
        }
        if let Some(presentation) = &attempt.presentation {
            if !valid_unit(presentation.score) {
                return Err(fail("score PAD não finito ou fora de [0,1]"));
            }
            match (&presentation.class, &presentation.species) {
                (PresentationClass::Attack, Some(species)) if validate_text(species) => {}
                (PresentationClass::Attack, _) => {
                    return Err(fail("espécie ausente em apresentação de ataque"));
                }
                (PresentationClass::BonaFide, None) => {}
                (PresentationClass::BonaFide, Some(_)) => {
                    return Err(fail("espécie incompatível com apresentação bona fide"));
                }
            }
            if !matches!(attempt.acquisition, Acquisition::Succeeded) {
                return Err(fail("apresentação incompatível com falha de aquisição"));
            }
        }
    }
    Ok(())
}

fn valid_unit(value: f64) -> bool {
    value.is_finite() && (0.0..=1.0).contains(&value)
}

#[allow(clippy::too_many_lines)] // One aggregation pass keeps each attempt countable once per population.
fn build_report(input: EvalInput) -> EvalReport {
    let mut all = Counts::default();
    let mut groups: BTreeMap<String, Counts> = BTreeMap::new();
    groups.entry(UNKNOWN_GROUP.to_owned()).or_default();
    let mut genuine_scores = Vec::new();
    let mut impostor_scores = Vec::new();
    let mut bona_fide_total = 0;
    let mut attack_total = 0;
    let mut species_counts: BTreeMap<String, SpeciesCounts> = BTreeMap::new();

    for attempt in &input.attempts {
        let attempt_group = attempt
            .group
            .clone()
            .unwrap_or_else(|| UNKNOWN_GROUP.to_owned());
        let group_counts = groups.entry(attempt_group).or_default();
        all.fta_d += 1;
        group_counts.fta_d += 1;
        if matches!(attempt.acquisition, Acquisition::Failed) {
            all.fta_n += 1;
            group_counts.fta_n += 1;
        }
        if !matches!(attempt.enrollment, Enrollment::NotApplicable) {
            all.fte_d += 1;
            group_counts.fte_d += 1;
            if matches!(attempt.enrollment, Enrollment::Failed) {
                all.fte_n += 1;
                group_counts.fte_n += 1;
            }
        }

        if let Some(comparison) = &attempt.comparison {
            let pair_group = comparison_group(comparison.subject_groups.as_ref());
            let pair_counts = groups.entry(pair_group).or_default();
            let accepted = comparison.score >= input.thresholds.verification;
            match comparison.class {
                ComparisonClass::Genuine => {
                    genuine_scores.push(comparison.score);
                    all.frr_d += 1;
                    pair_counts.frr_d += 1;
                    if !accepted {
                        all.frr_n += 1;
                        pair_counts.frr_n += 1;
                    }
                }
                ComparisonClass::Impostor => {
                    impostor_scores.push(comparison.score);
                    all.far_d += 1;
                    pair_counts.far_d += 1;
                    if accepted {
                        all.far_n += 1;
                        pair_counts.far_n += 1;
                    }
                }
            }
        }

        if let Some(presentation) = &attempt.presentation {
            let bona_fide = presentation.score >= input.thresholds.pad;
            match presentation.class {
                PresentationClass::BonaFide => {
                    bona_fide_total += 1;
                }
                PresentationClass::Attack => {
                    attack_total += 1;
                    if let Some(species) = &presentation.species {
                        let counts = species_counts.entry(species.clone()).or_default();
                        counts.apcer_d += 1;
                        if bona_fide {
                            counts.apcer_n += 1;
                        }
                    }
                }
            }
        }
    }

    // PAD BPCER has its own population; keep its errors separate from verification FRR.
    let mut bpcer_n = 0;
    for attempt in &input.attempts {
        if let Some(presentation) = &attempt.presentation
            && matches!(presentation.class, PresentationClass::BonaFide)
            && presentation.score < input.thresholds.pad
        {
            bpcer_n += 1;
        }
    }
    let attack_species_rates: BTreeMap<String, Rate> = species_counts
        .iter()
        .map(|(species, counts)| {
            (
                species.clone(),
                rate(
                    counts.apcer_n,
                    counts.apcer_d,
                    "attack_presentations_for_species",
                ),
            )
        })
        .collect();
    let bpcer = rate(bpcer_n, bona_fide_total, "bona_fide_presentations");
    let combined_species_rates = species_counts
        .iter()
        .map(|(species, counts)| {
            let attack_presentation_error = rate(
                counts.apcer_n,
                counts.apcer_d,
                "attack_presentations_for_species",
            );
            let combined_error = match (attack_presentation_error.value, bpcer.value) {
                (Some(attack_error), Some(bona_fide_error)) => {
                    Some(f64::midpoint(attack_error, bona_fide_error))
                }
                _ => None,
            };
            (species.clone(), combined_error)
        })
        .collect();
    let by_group = groups
        .iter()
        .map(|(group, counts)| (group.clone(), counts.report()))
        .collect();
    let eer = compute_eer(&genuine_scores, &impostor_scores);

    EvalReport {
        report_version: 1,
        metadata: input.metadata,
        thresholds: ThresholdsReport {
            verification: input.thresholds.verification,
            pad: input.thresholds.pad,
            verification_decision: "accept when score >= threshold",
            pad_decision: "classify as bona fide when score >= threshold",
        },
        verification: VerificationReport {
            far: rate(all.far_n, all.far_d, "impostor_pairs"),
            frr: rate(all.frr_n, all.frr_d, "genuine_pairs"),
            eer,
            genuine_pairs: all.frr_d,
            impostor_pairs: all.far_d,
        },
        pad: PadReport {
            apcer_by_species: attack_species_rates,
            bpcer,
            acer_by_species: combined_species_rates,
            attack_presentations: attack_total,
            bona_fide_presentations: bona_fide_total,
        },
        operational: OperationalReport {
            fta: rate(all.fta_n, all.fta_d, "acquisition_attempts"),
            fte: rate(all.fte_n, all.fte_d, "enrollment_attempts"),
            attempts: input.attempts.len(),
            enrollment_attempts: all.fte_d,
            by_group,
        },
        limitations: vec![
            "offline calculations over labelled records; no capture, inference, or attribute estimation",
            "synthetic fixtures do not establish real-world performance, fairness, or field validity",
            "results are not certification or formal conformity assessment",
            "calibration and final testing require separate licensed, representative datasets",
            "zero-denominator rates are unavailable and excluded failures are not silently counted as comparisons",
        ],
    }
}

#[allow(clippy::similar_names)] // FAR and FRR are paired sweep coordinates.
fn compute_eer(genuine: &[f64], impostor: &[f64]) -> Eer {
    const METHOD: &str = "empirical threshold sweep; score ties move as a block; linear interpolation at FAR/FRR crossing; otherwise nearest point, lower FAR on tie";
    if genuine.is_empty() || impostor.is_empty() {
        return Eer {
            estimate: None,
            genuine_pairs: genuine.len(),
            impostor_pairs: impostor.len(),
            method: METHOD,
        };
    }
    let mut scores = genuine.iter().chain(impostor).copied().collect::<Vec<_>>();
    scores.sort_by(f64::total_cmp);
    scores.dedup_by(|left, right| left.total_cmp(right).is_eq());

    let mut points = vec![(0.0, 1.0)]; // threshold above the maximum: reject every pair
    for threshold in scores.into_iter().rev() {
        let fa = impostor.iter().filter(|score| **score >= threshold).count();
        let fr = genuine.iter().filter(|score| **score < threshold).count();
        points.push((fraction(fa, impostor.len()), fraction(fr, genuine.len())));
    }
    points.push((1.0, 0.0)); // threshold below the minimum: accept every pair

    for point in &points {
        if (point.0 - point.1).abs() <= f64::EPSILON {
            return Eer {
                estimate: Some(f64::midpoint(point.0, point.1)),
                genuine_pairs: genuine.len(),
                impostor_pairs: impostor.len(),
                method: METHOD,
            };
        }
    }
    for pair in points.windows(2) {
        let (far_before, frr_before) = pair[0];
        let (far_after, frr_after) = pair[1];
        let delta_before = far_before - frr_before;
        let delta_after = far_after - frr_after;
        if delta_before.is_sign_positive() != delta_after.is_sign_positive() {
            let fraction = delta_before / (delta_before - delta_after);
            let far = far_before + fraction * (far_after - far_before);
            let frr = frr_before + fraction * (frr_after - frr_before);
            return Eer {
                estimate: Some(f64::midpoint(far, frr)),
                genuine_pairs: genuine.len(),
                impostor_pairs: impostor.len(),
                method: METHOD,
            };
        }
    }
    let nearest = points
        .iter()
        .map(|(far, frr)| (*far, *frr))
        .min_by(|(far_a, frr_a), (far_b, frr_b)| {
            (far_a - frr_a)
                .abs()
                .total_cmp(&(far_b - frr_b).abs())
                .then_with(|| far_a.total_cmp(far_b))
        })
        .unwrap_or((0.5, 0.5));
    Eer {
        estimate: Some(f64::midpoint(nearest.0, nearest.1)),
        genuine_pairs: genuine.len(),
        impostor_pairs: impostor.len(),
        method: METHOD,
    }
}

fn paths_refer_to_same_file(input: &Path, output: &Path) -> bool {
    if let (Ok(input), Ok(output)) = (fs::canonicalize(input), fs::canonicalize(output)) {
        return input == output;
    }
    let Some(parent) = output.parent() else {
        return false;
    };
    match (fs::canonicalize(input), fs::canonicalize(parent)) {
        (Ok(input), Ok(parent)) => parent.join(output.file_name().unwrap_or_default()) == input,
        _ => false,
    }
}

fn write_atomic(path: &Path, content: &[u8]) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| fail("diretório de saída inválido"))?;
    let name = path
        .file_name()
        .ok_or_else(|| fail("caminho de saída inválido"))?;
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let temp_path = parent.join(format!(
        ".{}.{}.{}.tmp",
        name.to_string_lossy(),
        std::process::id(),
        nonce
    ));
    let result = (|| {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp_path)
            .map_err(|_| fail("não foi possível criar relatório temporário"))?;
        file.write_all(content)
            .map_err(|_| fail("não foi possível gravar relatório"))?;
        file.sync_all()
            .map_err(|_| fail("não foi possível concluir relatório"))?;
        fs::rename(&temp_path, path).map_err(|_| fail("não foi possível finalizar relatório"))?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(temp_path);
    }
    result
}

fn parse_args(args: &[String]) -> Result<(PathBuf, PathBuf), String> {
    let mut input = None;
    let mut output = None;
    let mut index = 0;
    while index < args.len() {
        let destination = match args[index].as_str() {
            "--input" if input.is_none() => &mut input,
            "--output" if output.is_none() => &mut output,
            _ => {
                return Err(fail(
                    "uso: cargo xtask eval --input <arquivo.json> --output <relatorio.json>",
                ));
            }
        };
        index += 1;
        let value = args.get(index).ok_or_else(|| fail("opção sem caminho"))?;
        if value.starts_with('-') {
            return Err(fail("opção sem caminho"));
        }
        *destination = Some(PathBuf::from(value));
        index += 1;
    }
    Ok((
        input.ok_or_else(|| fail("entrada obrigatória ausente"))?,
        output.ok_or_else(|| fail("saída obrigatória ausente"))?,
    ))
}

/// Evaluates a versioned JSON input and writes one aggregate report atomically.
pub fn run_eval(args: &[String]) -> Result<(), String> {
    let (input_path, output_path) = parse_args(args)?;
    if paths_refer_to_same_file(&input_path, &output_path) {
        return Err(fail("entrada e saída devem ser arquivos diferentes"));
    }
    let input_bytes = fs::read(&input_path).map_err(|_| fail("não foi possível ler entrada"))?;
    let input: EvalInput = serde_json::from_slice(&input_bytes)
        .map_err(|_| fail("entrada JSON inválida ou incompatível com o schema"))?;
    validate(&input)?;
    let report = build_report(input);
    let mut bytes = serde_json::to_vec_pretty(&report)
        .map_err(|_| fail("não foi possível serializar relatório"))?;
    bytes.push(b'\n');
    write_atomic(&output_path, &bytes)?;
    println!(
        "relatório agregado escrito; tentativas avaliadas: {}",
        report.operational.attempts
    );
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn eer_interpolates_crossing_and_total_tie() {
        let genuine = [0.5, 0.4, 0.9];
        let impostor = [0.5, 0.2];
        assert!((compute_eer(&genuine, &impostor).estimate.unwrap() - 0.4).abs() < 1e-12);
        assert!((compute_eer(&[0.5], &[0.5]).estimate.unwrap() - 0.5).abs() < 1e-12);
    }

    #[test]
    fn eer_is_order_invariant_and_missing_class_is_unavailable() {
        let left = compute_eer(&[0.9, 0.4, 0.5], &[0.2, 0.5]);
        let right = compute_eer(&[0.5, 0.9, 0.4], &[0.5, 0.2]);
        assert_eq!(left.estimate, right.estimate);
        assert_eq!(compute_eer(&[], &[0.4]).estimate, None);
    }

    #[test]
    fn eer_reports_perfect_separation_and_equal_scores() {
        assert_eq!(compute_eer(&[0.8, 0.9], &[0.1, 0.2]).estimate, Some(0.0));
        assert_eq!(compute_eer(&[0.5, 0.5], &[0.5, 0.5]).estimate, Some(0.5));
    }

    #[test]
    fn pair_group_requires_equal_supplied_subject_labels() {
        let comparison: Comparison = serde_json::from_str(
            r#"{"class":"impostor","score":0.2,"subject_groups":["cohort-a","cohort-a"]}"#,
        )
        .unwrap();
        assert_eq!(
            comparison_group(comparison.subject_groups.as_ref()),
            "cohort-a"
        );
        assert_eq!(
            comparison_group(Some(&[Some("a".to_owned()), Some("b".to_owned())])),
            UNKNOWN_GROUP
        );
    }
}
