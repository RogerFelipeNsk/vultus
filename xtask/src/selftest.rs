use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::gates::GateCtx;

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn create(prefix: &str) -> Result<Self, String> {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let pid = std::process::id();
        let path = std::env::temp_dir().join(format!("{prefix}-{pid}-{nanos}"));
        fs::create_dir_all(&path).map_err(|e| {
            format!(
                "falha ao criar diretório temporário {}: {e}",
                path.display()
            )
        })?;
        Ok(Self { path })
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

enum MutationGuard {
    Restore {
        path: PathBuf,
        original: Vec<u8>,
    },
    Remove {
        path: PathBuf,
    },
    /// Remove o arquivo e o repositório Git criado só na cópia temporária do selftest.
    RemoveWithGit {
        path: PathBuf,
        git_dir: PathBuf,
    },
}

impl MutationGuard {
    fn open_restore(path: PathBuf) -> Result<Self, String> {
        let original =
            fs::read(&path).map_err(|e| format!("falha ao ler arquivo {}: {e}", path.display()))?;
        Ok(Self::Restore { path, original })
    }
}

impl Drop for MutationGuard {
    fn drop(&mut self) {
        match self {
            Self::Restore { path, original } => {
                let _ = fs::write(path, original);
            }
            Self::Remove { path } => {
                let _ = fs::remove_file(path);
            }
            Self::RemoveWithGit { path, git_dir } => {
                let _ = fs::remove_file(path);
                let _ = fs::remove_dir_all(git_dir);
            }
        }
    }
}

enum CaseMutation {
    Append {
        rel_path: &'static str,
        snippet: &'static str,
    },
    Replace {
        rel_path: &'static str,
        from: &'static str,
        to: &'static str,
    },
    Create {
        rel_path: &'static str,
        contents: &'static [u8],
    },
    /// Grava o arquivo (restaura o original se existir; senão remove ao final).
    Write {
        rel_path: &'static str,
        contents: &'static [u8],
    },
    /// Cria o arquivo e o rastreia num repositório Git criado só na cópia temporária.
    GitTrack {
        rel_path: &'static str,
        contents: &'static [u8],
    },
}

struct NegativeCase {
    id: &'static str,
    gate: &'static str,
    expected_patterns: &'static [&'static str],
    reason_label: &'static str,
    mutation: CaseMutation,
}

struct CaseReport {
    id: &'static str,
    expected: String,
    obtained: String,
    reason: String,
    ok: bool,
    output_tail: String,
}

const NEGATIVE_CASES: &[NegativeCase] = &[
    NegativeCase {
        id: "S1",
        gate: "fmt",
        expected_patterns: &["Diff in"],
        reason_label: "Diff in",
        mutation: CaseMutation::Append {
            rel_path: "crates/vultus-core/src/lib.rs",
            snippet: "\npub fn   selftest_bad_fmt(  ) -> u32{1}\n",
        },
    },
    NegativeCase {
        id: "S2",
        gate: "lint",
        expected_patterns: &["unwrap_used"],
        reason_label: "unwrap_used",
        mutation: CaseMutation::Append {
            rel_path: "crates/vultus-core/src/lib.rs",
            snippet: "\n/// Função temporária de selftest.\npub fn selftest_unwrap() -> u32 {\n    Some(1).unwrap()\n}\n",
        },
    },
    NegativeCase {
        id: "S3",
        gate: "test",
        expected_patterns: &["assertion"],
        reason_label: "assertion",
        mutation: CaseMutation::Append {
            rel_path: "crates/vultus-core/src/lib.rs",
            snippet: "\n#[cfg(test)]\nmod selftest_failing_test {\n    #[test]\n    fn fails() {\n        assert_eq!(1, 2);\n    }\n}\n",
        },
    },
    NegativeCase {
        id: "S4",
        gate: "lint",
        expected_patterns: &["unsafe_code", "forbid"],
        reason_label: "unsafe_code/forbid",
        mutation: CaseMutation::Append {
            rel_path: "crates/vultus-core/src/lib.rs",
            snippet: "\n/// Função temporária de selftest.\npub fn selftest_unsafe() {\n    unsafe {}\n}\n",
        },
    },
    NegativeCase {
        id: "S5",
        gate: "policy",
        expected_patterns: &["regra `publish`"],
        reason_label: "regra `publish`",
        mutation: CaseMutation::Replace {
            rel_path: "crates/vultus-core/Cargo.toml",
            from: "publish.workspace = true",
            to: "publish = true",
        },
    },
    NegativeCase {
        id: "S6",
        gate: "lint",
        expected_patterns: &["missing_docs", "missing documentation"],
        reason_label: "missing_docs",
        mutation: CaseMutation::Append {
            rel_path: "crates/vultus-core/src/lib.rs",
            snippet: "\npub fn selftest_undocumented() {}\n",
        },
    },
    NegativeCase {
        id: "S7",
        gate: "docs",
        expected_patterns: &["REQ-VER-001"],
        reason_label: "REQ-VER-001",
        mutation: CaseMutation::Append {
            rel_path: "docs/requirements/requirements.toml",
            snippet: "\n[[req]]\nid = \"REQ-VER-001\"\ntitle = \"Duplicado de selftest\"\nstatement = \"O SDK deve rejeitar identificador duplicado.\"\nkind = \"functional\"\npriority = \"must\"\nphase = \"poc\"\nsources = [\"plan.md §1\"]\nverification = \"test\"\nstatus = \"accepted\"\n",
        },
    },
    NegativeCase {
        id: "S8",
        gate: "docs",
        expected_patterns: &["docs-broken-link.md"],
        reason_label: "docs-broken-link.md",
        mutation: CaseMutation::Append {
            rel_path: "docs/adr/0001-repositorio-privado-e-licenca.md",
            snippet: "\n[link quebrado](docs-broken-link.md)\n",
        },
    },
    NegativeCase {
        id: "S9",
        gate: "docs",
        expected_patterns: &["desatualizado"],
        reason_label: "desatualizado",
        mutation: CaseMutation::Replace {
            rel_path: "docs/requirements/requirements.toml",
            from: "title = \"Verificação facial 1:1 offline\"",
            to: "title = \"Verificação facial 1:1 offline (selftest)\"",
        },
    },
    NegativeCase {
        id: "S10",
        gate: "docs",
        expected_patterns: &["§99"],
        reason_label: "§99",
        mutation: CaseMutation::Replace {
            rel_path: "docs/requirements/requirements.toml",
            from: "sources = [\"plan.md §1\"",
            to: "sources = [\"plan.md §99\"",
        },
    },
    NegativeCase {
        id: "S11",
        gate: "api",
        expected_patterns: &["selftest_api_drift"],
        reason_label: "selftest_api_drift",
        mutation: CaseMutation::Append {
            rel_path: "crates/vultus-core/src/lib.rs",
            snippet: "\n/// Função temporária de selftest.\npub fn selftest_api_drift() {}\n",
        },
    },
    NegativeCase {
        id: "S12",
        gate: "docs",
        expected_patterns: &["REQ-ZZZ-999"],
        reason_label: "REQ-ZZZ-999",
        mutation: CaseMutation::Append {
            rel_path: "crates/vultus-core/src/lib.rs",
            snippet: "\n// Comentário de selftest citando REQ-ZZZ-999 inexistente.\n",
        },
    },
    NegativeCase {
        id: "S13",
        gate: "lint",
        expected_patterns: &["indexing_slicing"],
        reason_label: "indexing_slicing",
        mutation: CaseMutation::Append {
            rel_path: "crates/vultus-core/src/lib.rs",
            snippet: "\n/// Função temporária de selftest.\n#[must_use]\npub fn selftest_indexing(bytes: &[u8]) -> u8 {\n    bytes[0]\n}\n",
        },
    },
    NegativeCase {
        id: "S14",
        gate: "models",
        expected_patterns: &["insightface-scrfd-500m`: `classification` divergente"],
        reason_label: "insightface-scrfd-500m+divergente",
        mutation: CaseMutation::Replace {
            rel_path: "models/registry.toml",
            from: "id = \"insightface-scrfd-500m\"\ntask = \"detection\"\nname = \"InsightFace SCRFD-500MF\"\nupstream = \"https://github.com/deepinsight/insightface/tree/master/detection/scrfd\"\nversion = \"buffalo_sc-det_500m\"\nformat = [\"onnx\"]\nsize_mb = \"unknown\"\ninput = \"640x640 RGB\"\ncode_license = \"MIT\"\nweights_license = \"non-commercial\"\ntraining_data = [\"widerface\"]\nreported_quality = \"90.57% (Easy), 88.12% (Medium), 68.51% (Hard) on WIDER FACE 640x480; 0.57 MParams (SCRFD README)\"\nmobile_fit = \"good\"\nclassification = \"red\"",
            to: "id = \"insightface-scrfd-500m\"\ntask = \"detection\"\nname = \"InsightFace SCRFD-500MF\"\nupstream = \"https://github.com/deepinsight/insightface/tree/master/detection/scrfd\"\nversion = \"buffalo_sc-det_500m\"\nformat = [\"onnx\"]\nsize_mb = \"unknown\"\ninput = \"640x640 RGB\"\ncode_license = \"MIT\"\nweights_license = \"non-commercial\"\ntraining_data = [\"widerface\"]\nreported_quality = \"90.57% (Easy), 88.12% (Medium), 68.51% (Hard) on WIDER FACE 640x480; 0.57 MParams (SCRFD README)\"\nmobile_fit = \"good\"\nclassification = \"green\"",
        },
    },
    NegativeCase {
        id: "S15",
        gate: "models",
        expected_patterns: &["\"internal-poc\"` (ADR-0010)"],
        reason_label: "internal-poc/ADR-0010",
        mutation: CaseMutation::Replace {
            rel_path: "models/manifest.toml",
            from: "id = \"sface-2021dec-onnx\"\nmodel = \"sface-2021dec\"\nusage = \"internal-poc\"",
            to: "id = \"sface-2021dec-onnx\"\nmodel = \"sface-2021dec\"\nusage = \"distributable\"",
        },
    },
    NegativeCase {
        id: "S16",
        gate: "models",
        expected_patterns: &[
            "artefato `sface-2021dec-onnx`: modelo `insightface-arcface-w600k-mbf` tem classificação `red`",
        ],
        reason_label: "id+red",
        mutation: CaseMutation::Replace {
            rel_path: "models/manifest.toml",
            from: "id = \"sface-2021dec-onnx\"\nmodel = \"sface-2021dec\"",
            to: "id = \"sface-2021dec-onnx\"\nmodel = \"insightface-arcface-w600k-mbf\"",
        },
    },
    NegativeCase {
        id: "S17",
        gate: "models",
        expected_patterns: &["selftest-untracked.jpg"],
        reason_label: "selftest-untracked.jpg",
        mutation: CaseMutation::Create {
            rel_path: "bench/fixtures/faces/selftest-untracked.jpg",
            contents: b"selftest-untracked",
        },
    },
    NegativeCase {
        id: "S24",
        gate: "models",
        expected_patterns: &["SHA-256 divergente"],
        reason_label: "foto com hash divergente",
        mutation: CaseMutation::Write {
            rel_path: "bench/fixtures/faces/id06_a.jpg",
            contents: b"selftest-hash-divergente",
        },
    },
    NegativeCase {
        id: "S25",
        gate: "models",
        expected_patterns: &["rastreada pelo Git"],
        reason_label: "foto rastreada pelo Git",
        mutation: CaseMutation::GitTrack {
            rel_path: "bench/fixtures/faces/selftest-tracked.jpg",
            contents: b"selftest-tracked",
        },
    },
    NegativeCase {
        id: "S18",
        gate: "policy",
        expected_patterns: &["core sem dependências de runtime"],
        reason_label: "core sem deps",
        mutation: CaseMutation::Append {
            rel_path: "crates/vultus-core/Cargo.toml",
            snippet: "\n[dependencies]\nsha2 = \"0.10\"\n",
        },
    },
    NegativeCase {
        id: "S21",
        gate: "budgets",
        expected_patterns: &["status = \"pending\""],
        reason_label: "status = pending",
        mutation: CaseMutation::Replace {
            rel_path: "bench/budgets.toml",
            from: "id = \"host-dev.all.none.quality.p95_ms\"\nstatus = \"pending\"\nowner_task = \"T10\"",
            to: "id = \"host-dev.all.none.quality.p95_ms\"\nstatus = \"active\"",
        },
    },
    NegativeCase {
        id: "S22",
        gate: "status",
        expected_patterns: &["KEY_LOST"],
        reason_label: "KEY_LOST (Kotlin)",
        mutation: CaseMutation::Replace {
            rel_path: "android/vultus-sdk/src/main/kotlin/com/vultus/sdk/storage/VaultStatus.kt",
            from: "const val KEY_LOST = 4",
            to: "const val KEY_LOST = 2",
        },
    },
    NegativeCase {
        id: "S23",
        gate: "status",
        expected_patterns: &["from_code", "KEY_LOST"],
        reason_label: "from_code KEY_LOST",
        mutation: CaseMutation::Replace {
            rel_path: "crates/vultus-ffi/src/android_storage.rs",
            from: "            4 => Self::KeyLost,",
            to: "            4 => Self::NotFound,",
        },
    },
];

/// Runs self-test cases (`S1`–`S18`, `S21`–`S25`, `S26`, plus `S19`–`S20` when `--slow`, and `S0` clean copy)
/// in an isolated temp directory.
pub fn gate_selftest(ctx: &GateCtx) -> Result<(), String> {
    let exe = std::env::current_exe()
        .map_err(|e| format!("falha ao localizar binário atual de xtask: {e}"))?;
    let target_dir = ctx.repo_root.join("target").join("selftest");
    fs::create_dir_all(&target_dir)
        .map_err(|e| format!("falha ao criar {}: {e}", target_dir.display()))?;

    let temp = TempDirGuard::create("vultus-selftest")?;
    copy_repo_for_selftest(&ctx.repo_root, &temp.path)?;

    let mut reports = Vec::with_capacity(NEGATIVE_CASES.len() + 3);

    for case in NEGATIVE_CASES {
        reports.push(run_negative_case(&exe, &temp.path, &target_dir, case, &[])?);
    }
    let s26_case = NegativeCase {
        id: "S26",
        gate: "models",
        expected_patterns: &["fotos ausentes"],
        reason_label: "foto ausente com VULTUS_REQUIRE_FIXTURES=1",
        mutation: CaseMutation::Replace {
            rel_path: "bench/fixtures/faces/PROVENANCE.toml",
            from: "file = \"id01_a.jpg\"",
            to: "file = \"selftest-ausente.jpg\"",
        },
    };
    reports.push(run_negative_case(
        &exe,
        &temp.path,
        &target_dir,
        &s26_case,
        &[("VULTUS_REQUIRE_FIXTURES", "1")],
    )?);
    if ctx.slow {
        let cache_dir = ctx
            .repo_root
            .join("models")
            .join("cache")
            .to_string_lossy()
            .into_owned();
        let s19_case = NegativeCase {
            id: "S19",
            gate: "perf",
            expected_patterns: &["embed"],
            reason_label: "embed+limite",
            mutation: CaseMutation::Replace {
                rel_path: "bench/budgets.toml",
                from: "schema_version = 1",
                to: "schema_version = 1",
            },
        };
        reports.push(run_negative_case(
            &exe,
            &temp.path,
            &target_dir,
            &s19_case,
            &[
                ("VULTUS_BENCH_INJECT_EMBED_DELAY_MS", "25"),
                ("VULTUS_MODELS_CACHE_DIR", &cache_dir),
            ],
        )?);

        let s20_case = NegativeCase {
            id: "S20",
            gate: "size",
            expected_patterns: &["core_probe"],
            reason_label: "core_probe",
            mutation: CaseMutation::Replace {
                rel_path: "bench/budgets.toml",
                from: "id = \"host-dev.macos-arm64.tract.core_probe.stripped_bytes\"\nstatus = \"active\"\ntier = \"host-dev\"\nplatform = \"macos-arm64\"\nruntime = \"tract\"\nstage = \"core_probe\"\nmetric = \"stripped_bytes\"\nbaseline = 13442816\nlimit = 14115840",
                to: "id = \"host-dev.macos-arm64.tract.core_probe.stripped_bytes\"\nstatus = \"active\"\ntier = \"host-dev\"\nplatform = \"macos-arm64\"\nruntime = \"tract\"\nstage = \"core_probe\"\nmetric = \"stripped_bytes\"\nbaseline = 1000\nlimit = 1000",
            },
        };
        reports.push(run_negative_case(
            &exe,
            &temp.path,
            &target_dir,
            &s20_case,
            &[("VULTUS_MODELS_CACHE_DIR", &cache_dir)],
        )?);
    }
    reports.push(run_clean_case(&exe, &temp.path, &target_dir)?);

    print_selftest_table(&reports);

    let failed: Vec<&CaseReport> = reports.iter().filter(|r| !r.ok).collect();
    for report in &failed {
        println!("\n--- saída de {} (últimas 40 linhas) ---", report.id);
        println!("{}", report.output_tail);
    }

    if failed.is_empty() {
        Ok(())
    } else {
        let ids: Vec<&str> = failed.iter().map(|r| r.id).collect();
        Err(format!("selftest falhou nos casos: {}", ids.join(", ")))
    }
}

fn run_negative_case(
    exe: &Path,
    temp_root: &Path,
    target_dir: &Path,
    case: &NegativeCase,
    extra_env: &[(&str, &str)],
) -> Result<CaseReport, String> {
    let _restore = apply_mutation(temp_root, &case.mutation)?;
    let (passed, output) = run_gate_captured(exe, temp_root, target_dir, case.gate, extra_env)?;

    let matched_pattern = case
        .expected_patterns
        .iter()
        .find(|pat| output.contains(**pat))
        .copied();

    let case_ok = !passed && matched_pattern.is_some();
    let obtained = if passed {
        format!("{} pass", case.gate)
    } else {
        format!("{} fail", case.gate)
    };
    let reason = if let Some(pat) = matched_pattern {
        format!("ok ({pat})")
    } else if passed {
        "gate passou indevidamente".to_owned()
    } else {
        format!("faltou '{}'", case.reason_label)
    };

    Ok(CaseReport {
        id: case.id,
        expected: format!("{} fail", case.gate),
        obtained,
        reason,
        ok: case_ok,
        output_tail: tail_lines(&output, 40),
    })
}

fn run_clean_case(exe: &Path, temp_root: &Path, target_dir: &Path) -> Result<CaseReport, String> {
    let clean_gates = [
        "fmt", "policy", "docs", "models", "budgets", "lint", "test", "api",
    ];
    let mut combined_tail = String::new();

    for gate in clean_gates {
        let (passed, output) = run_gate_captured(exe, temp_root, target_dir, gate, &[])?;
        if !passed {
            combined_tail = tail_lines(&output, 40);
            return Ok(CaseReport {
                id: "S0",
                expected: "8 gates pass".to_owned(),
                obtained: format!("{gate} fail"),
                reason: "cópia limpa falhou".to_owned(),
                ok: false,
                output_tail: combined_tail,
            });
        }
    }

    Ok(CaseReport {
        id: "S0",
        expected: "8 gates pass".to_owned(),
        obtained: "8 gates pass".to_owned(),
        reason: "limpo".to_owned(),
        ok: true,
        output_tail: combined_tail,
    })
}

fn apply_mutation(temp_root: &Path, mutation: &CaseMutation) -> Result<MutationGuard, String> {
    match mutation {
        CaseMutation::Append { rel_path, snippet } => {
            let path = temp_root.join(rel_path);
            let guard = MutationGuard::open_restore(path.clone())?;
            let original = match &guard {
                MutationGuard::Restore { original, .. } => original,
                MutationGuard::Remove { .. } | MutationGuard::RemoveWithGit { .. } => {
                    return Err("guard inválido".to_owned());
                }
            };
            let mut updated = String::from_utf8(original.clone())
                .map_err(|e| format!("{rel_path} não é UTF-8 válido: {e}"))?;
            updated.push_str(snippet);
            fs::write(&path, updated)
                .map_err(|e| format!("falha ao escrever {}: {e}", path.display()))?;
            Ok(guard)
        }
        CaseMutation::Replace { rel_path, from, to } => {
            let path = temp_root.join(rel_path);
            let guard = MutationGuard::open_restore(path.clone())?;
            let original = match &guard {
                MutationGuard::Restore { original, .. } => original,
                MutationGuard::Remove { .. } | MutationGuard::RemoveWithGit { .. } => {
                    return Err("guard inválido".to_owned());
                }
            };
            let text = String::from_utf8(original.clone())
                .map_err(|e| format!("{rel_path} não é UTF-8 válido: {e}"))?;
            if !text.contains(from) {
                return Err(format!(
                    "trecho '{from}' não encontrado em {}",
                    path.display()
                ));
            }
            let updated = text.replacen(from, to, 1);
            fs::write(&path, updated)
                .map_err(|e| format!("falha ao escrever {}: {e}", path.display()))?;
            Ok(guard)
        }
        CaseMutation::Write { rel_path, contents } => {
            let path = temp_root.join(rel_path);
            let guard = if path.exists() {
                MutationGuard::open_restore(path.clone())?
            } else {
                MutationGuard::Remove { path: path.clone() }
            };
            fs::write(&path, contents)
                .map_err(|e| format!("falha ao escrever {}: {e}", path.display()))?;
            Ok(guard)
        }
        CaseMutation::GitTrack { rel_path, contents } => {
            let path = temp_root.join(rel_path);
            let git_dir = temp_root.join(".git");
            if path.exists() || git_dir.exists() {
                return Err(format!(
                    "mutação GitTrack exige cópia sem `.git` e sem {}",
                    path.display()
                ));
            }
            fs::write(&path, contents)
                .map_err(|e| format!("falha ao criar {}: {e}", path.display()))?;
            let guard = MutationGuard::RemoveWithGit { path, git_dir };
            run_git_in_copy(temp_root, &["init", "-q"])?;
            run_git_in_copy(temp_root, &["add", "-f", "--", rel_path])?;
            Ok(guard)
        }
        CaseMutation::Create { rel_path, contents } => {
            let path = temp_root.join(rel_path);
            if path.exists() {
                return Err(format!("arquivo de mutação já existe: {}", path.display()));
            }
            fs::write(&path, contents)
                .map_err(|e| format!("falha ao criar {}: {e}", path.display()))?;
            Ok(MutationGuard::Remove { path })
        }
    }
}

/// Executa `git` apenas dentro da cópia temporária do selftest (nunca no repositório real).
fn run_git_in_copy(temp_root: &Path, args: &[&str]) -> Result<(), String> {
    let output = Command::new("git")
        .args(args)
        .current_dir(temp_root)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .output()
        .map_err(|e| {
            format!(
                "falha ao executar `git {}` no selftest: {e}",
                args.join(" ")
            )
        })?;
    if output.status.success() {
        Ok(())
    } else {
        Err(format!(
            "`git {}` falhou no selftest: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        ))
    }
}

fn run_gate_captured(
    exe: &Path,
    temp_root: &Path,
    target_dir: &Path,
    gate: &str,
    extra_env: &[(&str, &str)],
) -> Result<(bool, String), String> {
    let mut cmd = Command::new(exe);
    cmd.arg(gate)
        .current_dir(temp_root)
        .env("CARGO_TARGET_DIR", target_dir)
        .env_remove("VULTUS_REQUIRE_FIXTURES");
    for (k, v) in extra_env {
        cmd.env(k, v);
    }
    let output = cmd
        .output()
        .map_err(|e| format!("falha ao executar `{gate}` no selftest: {e}"))?;

    let mut combined = String::from_utf8_lossy(&output.stdout).into_owned();
    if !combined.is_empty() && !combined.ends_with('\n') {
        combined.push('\n');
    }
    combined.push_str(&String::from_utf8_lossy(&output.stderr));

    Ok((output.status.success(), combined))
}

fn copy_repo_for_selftest(src: &Path, dst: &Path) -> Result<(), String> {
    let entries =
        fs::read_dir(src).map_err(|e| format!("falha ao ler diretório {}: {e}", src.display()))?;

    for entry in entries {
        let entry = entry.map_err(|e| format!("falha ao ler entrada: {e}"))?;
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if name_str == ".git" || name_str == "target" || name_str == ".DS_Store" {
            continue;
        }

        let src_path = entry.path();
        if src_path.ends_with(Path::new("models").join("cache")) {
            continue;
        }
        let dst_path = dst.join(&name);
        let file_type = entry
            .file_type()
            .map_err(|e| format!("falha ao inspecionar {}: {e}", src_path.display()))?;

        if file_type.is_dir() {
            fs::create_dir_all(&dst_path)
                .map_err(|e| format!("falha ao criar {}: {e}", dst_path.display()))?;
            copy_repo_for_selftest(&src_path, &dst_path)?;
        } else if file_type.is_file() {
            fs::copy(&src_path, &dst_path).map_err(|e| {
                format!(
                    "falha ao copiar {} -> {}: {e}",
                    src_path.display(),
                    dst_path.display()
                )
            })?;
        }
    }

    Ok(())
}

fn tail_lines(text: &str, max_lines: usize) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let start = lines.len().saturating_sub(max_lines);
    lines[start..].join("\n")
}

fn print_selftest_table(reports: &[CaseReport]) {
    println!();
    println!(
        "{:<4} | {:<13} | {:<13} | {:<24} | ok",
        "caso", "esperado", "obtido", "motivo"
    );
    println!(
        "{:-<4}-+-{:-<13}-+-{:-<13}-+-{:-<24}-+-{:-<4}",
        "", "", "", "", ""
    );
    for r in reports {
        println!(
            "{:<4} | {:<13} | {:<13} | {:<24} | {}",
            r.id,
            r.expected,
            r.obtained,
            r.reason,
            if r.ok { "ok" } else { "FAIL" }
        );
    }
}
