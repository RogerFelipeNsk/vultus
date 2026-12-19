use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::android::run_android_gate;
use crate::api::gate_api;
use crate::budgets::gate_budgets;
use crate::docs::gate_docs;
use crate::ios::run_ios_gate;
use crate::models::gate_models;
use crate::perf::run_perf;
use crate::selftest::gate_selftest;
use crate::size::run_size;
use crate::status::gate_status;

/// Policy for `--update-baseline` on `cargo xtask perf`.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum BaselineMode {
    /// Validate against current limits without editing `bench/budgets.toml`.
    CheckOnly,
    /// Update `baseline` and tighten limits, never relaxing existing active limits.
    UpdateStrict,
    /// Update `baseline` and allow relaxing existing active limits (`--allow-relax`).
    UpdateAllowRelax,
}

/// Execution context shared across all gates.
pub struct GateCtx {
    /// Workspace root resolved at runtime.
    pub repo_root: PathBuf,
    /// Skip network advisory DB fetch in `deny`.
    pub offline: bool,
    /// Regenerate `docs/requirements/REQUIREMENTS.md` instead of only checking.
    pub write: bool,
    /// Include slow self-test cases (`S19`, `S20`) in `selftest`.
    pub slow: bool,
    /// Baseline update behavior for `perf`.
    pub baseline_mode: BaselineMode,
}

/// Declarative definition of a single quality gate.
pub struct GateSpec {
    /// CLI subcommand name.
    pub name: &'static str,
    /// Short human-readable summary for `--help`.
    pub description: &'static str,
    /// Whether `cargo xtask ci` executes this gate.
    pub in_ci: bool,
    /// Gate entrypoint.
    pub run: fn(&GateCtx) -> Result<(), String>,
}

/// Single source of truth for all `xtask` gates.
/// New gates (`models`, `api`, `perf`, `size`, `android`, `ios`, `eval`, etc.)
/// are registered by adding an entry here.
pub const GATES: &[GateSpec] = &[
    GateSpec {
        name: "fmt",
        description: "Verifica formatação Rust (`cargo fmt --check`)",
        in_ci: true,
        run: gate_fmt,
    },
    GateSpec {
        name: "policy",
        description: "Valida metadados do workspace e arquivos de licença",
        in_ci: true,
        run: gate_policy,
    },
    GateSpec {
        name: "docs",
        description: "Valida requisitos, ADRs, links Markdown e gera REQUIREMENTS.md",
        in_ci: true,
        run: gate_docs,
    },
    GateSpec {
        name: "models",
        description: "Valida registro de licenças, manifesto de modelos e fixtures faciais",
        in_ci: true,
        run: gate_models,
    },
    GateSpec {
        name: "budgets",
        description: "Valida esquema de bench/budgets.toml contra requisitos e estágios REQ-PRF-003",
        in_ci: true,
        run: gate_budgets,
    },
    GateSpec {
        name: "status",
        description: "Compara códigos de status do cofre: fonte única × VaultStatus.kt × VaultFailure",
        in_ci: true,
        run: gate_status,
    },
    GateSpec {
        name: "lint",
        description: "Roda `cargo clippy` com `-D warnings`",
        in_ci: true,
        run: gate_lint,
    },
    GateSpec {
        name: "test",
        description: "Roda testes unitários, de integração e doctests",
        in_ci: true,
        run: gate_test,
    },
    GateSpec {
        name: "api",
        description: "Compara snapshot normalizado da API pública de vultus-core",
        in_ci: true,
        run: gate_api,
    },
    GateSpec {
        name: "doc",
        description: "Gera documentação com `RUSTDOCFLAGS=-D warnings`",
        in_ci: true,
        run: gate_doc,
    },
    GateSpec {
        name: "deny",
        description: "Audita licenças, bans, fontes e advisories (`cargo deny`)",
        in_ci: true,
        run: gate_deny,
    },
    GateSpec {
        name: "perf",
        description: "Executa benchmark tract no host e verifica orçamentos de latência e RSS",
        in_ci: false,
        run: run_perf,
    },
    GateSpec {
        name: "size",
        description: "Compila probe release stripped, verifica orçamentos de tamanho e imprime top-10",
        in_ci: false,
        run: run_size,
    },
    GateSpec {
        name: "android",
        description: "Compila AAR Android release (arm64-v8a + armeabi-v7a), consumidor, ELF e orçamentos",
        in_ci: false,
        run: run_android_gate,
    },
    GateSpec {
        name: "ios",
        description: "Compila XCFramework iOS release (device + simulator arm64), consumidor Swift e simulador",
        in_ci: false,
        run: run_ios_gate,
    },
    GateSpec {
        name: "selftest",
        description: "Prova em cópia temporária que os gates reprovam violações",
        in_ci: false,
        run: gate_selftest,
    },
];

struct GateOutcome {
    name: &'static str,
    ok: bool,
    duration: Duration,
}

/// Resolves the workspace root at runtime from the current working directory.
pub fn discover_repo_root() -> Result<PathBuf, String> {
    let output = Command::new("cargo")
        .args(["locate-project", "--workspace", "--message-format", "plain"])
        .output()
        .map_err(|e| format!("falha ao executar `cargo locate-project`: {e}"))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "`cargo locate-project` falhou ({}): {}",
            output.status,
            stderr.trim()
        ));
    }

    let raw = String::from_utf8(output.stdout)
        .map_err(|e| format!("saída inválida de `cargo locate-project`: {e}"))?;
    let manifest_path = PathBuf::from(raw.trim());
    manifest_path
        .parent()
        .map(Path::to_path_buf)
        .ok_or_else(|| {
            format!(
                "caminho de manifesto sem diretório pai: {}",
                manifest_path.display()
            )
        })
}

/// Runs all CI gates in order without stopping at the first failure.
pub fn run_ci(ctx: &GateCtx) -> Result<(), String> {
    let total_start = Instant::now();
    let mut outcomes = Vec::new();

    for gate in GATES.iter().filter(|g| g.in_ci) {
        println!("\n=== [{}] ===", gate.name);
        let start = Instant::now();
        let result = (gate.run)(ctx);
        let duration = start.elapsed();

        let ok = match result {
            Ok(()) => true,
            Err(err) => {
                eprintln!("[{}] FAIL: {err}", gate.name);
                false
            }
        };

        outcomes.push(GateOutcome {
            name: gate.name,
            ok,
            duration,
        });
    }

    let total_duration = total_start.elapsed();
    print_ci_summary(&outcomes, total_duration);

    let failed: Vec<&str> = outcomes.iter().filter(|o| !o.ok).map(|o| o.name).collect();

    if failed.is_empty() {
        Ok(())
    } else {
        Err(format!("gates reprovados: {}", failed.join(", ")))
    }
}

fn print_ci_summary(outcomes: &[GateOutcome], total_duration: Duration) {
    println!();
    println!("{:<10} | {:<6} | {:>8}", "gate", "status", "duração");
    println!("{:-<10}-+-{:-<6}-+-{:-<8}", "", "", "");
    for outcome in outcomes {
        let status = if outcome.ok { "ok" } else { "FAIL" };
        println!(
            "{:<10} | {:<6} | {:>7.2}s",
            outcome.name,
            status,
            outcome.duration.as_secs_f64()
        );
    }
    println!("{:-<10}-+-{:-<6}-+-{:-<8}", "", "", "");
    println!(
        "{:<10} | {:<6} | {:>7.2}s",
        "total",
        if outcomes.iter().all(|o| o.ok) {
            "ok"
        } else {
            "FAIL"
        },
        total_duration.as_secs_f64()
    );
}

fn run_streaming(
    ctx: &GateCtx,
    program: &str,
    args: &[&str],
    extra_env: &[(&str, &str)],
) -> Result<(), String> {
    println!("$ {program} {}", args.join(" "));
    let mut cmd = Command::new(program);
    cmd.args(args).current_dir(&ctx.repo_root);
    for (k, v) in extra_env {
        cmd.env(k, v);
    }

    let status = cmd
        .status()
        .map_err(|e| format!("falha ao iniciar `{program}`: {e}"))?;

    if status.success() {
        Ok(())
    } else {
        Err(format!(
            "comando `{program} {}` saiu com {status}",
            args.join(" ")
        ))
    }
}

fn gate_fmt(ctx: &GateCtx) -> Result<(), String> {
    run_streaming(ctx, "cargo", &["fmt", "--all", "--", "--check"], &[])
}

fn gate_lint(ctx: &GateCtx) -> Result<(), String> {
    run_streaming(
        ctx,
        "cargo",
        &[
            "clippy",
            "--workspace",
            "--all-targets",
            "--all-features",
            "--",
            "-D",
            "warnings",
        ],
        &[],
    )
}

fn gate_test(ctx: &GateCtx) -> Result<(), String> {
    run_streaming(
        ctx,
        "cargo",
        &["test", "--workspace", "--all-features"],
        &[],
    )
}

fn gate_doc(ctx: &GateCtx) -> Result<(), String> {
    run_streaming(
        ctx,
        "cargo",
        &["doc", "--workspace", "--no-deps"],
        &[("RUSTDOCFLAGS", "-D warnings")],
    )
}

fn gate_deny(ctx: &GateCtx) -> Result<(), String> {
    if ctx.offline {
        println!("AVISO: --offline ativo; pulando checagem de advisories (RustSec).");
        return run_streaming(
            ctx,
            "cargo",
            &["deny", "--offline", "check", "licenses", "bans", "sources"],
            &[],
        );
    }

    match run_streaming(ctx, "cargo", &["deny", "check"], &[]) {
        Ok(()) => Ok(()),
        Err(err) => {
            eprintln!(
                "Dica: se estiver sem acesso à rede para baixar a base de advisories, rode `cargo xtask ci --offline` (ou `cargo xtask deny --offline`)."
            );
            Err(err)
        }
    }
}

fn gate_policy(ctx: &GateCtx) -> Result<(), String> {
    let args = ["metadata", "--no-deps", "--format-version", "1"];
    println!("$ cargo {}", args.join(" "));

    let output = Command::new("cargo")
        .args(args)
        .current_dir(&ctx.repo_root)
        .output()
        .map_err(|e| format!("falha ao executar `cargo metadata`: {e}"))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "`cargo metadata` falhou ({}): {}",
            output.status,
            stderr.trim()
        ));
    }

    let meta: Value = serde_json::from_slice(&output.stdout)
        .map_err(|e| format!("falha ao analisar JSON de `cargo metadata`: {e}"))?;

    let mut violations = Vec::new();
    check_workspace_packages(&meta, &mut violations)?;
    check_root_license_files(&ctx.repo_root, &mut violations)?;

    if violations.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "violações de policy:\n  - {}",
            violations.join("\n  - ")
        ))
    }
}

fn check_workspace_packages(meta: &Value, violations: &mut Vec<String>) -> Result<(), String> {
    let member_ids: Vec<&str> = meta
        .get("workspace_members")
        .and_then(Value::as_array)
        .ok_or_else(|| "campo `workspace_members` ausente em `cargo metadata`".to_owned())?
        .iter()
        .filter_map(Value::as_str)
        .collect();

    let packages = meta
        .get("packages")
        .and_then(Value::as_array)
        .ok_or_else(|| "campo `packages` ausente em `cargo metadata`".to_owned())?;

    for pkg in packages {
        let Some(id) = pkg.get("id").and_then(Value::as_str) else {
            continue;
        };
        if !member_ids.contains(&id) {
            continue;
        }

        let name = pkg
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("<desconhecido>");

        let publish_ok = pkg
            .get("publish")
            .and_then(Value::as_array)
            .is_some_and(Vec::is_empty);
        if !publish_ok {
            violations.push(format!(
                "pacote `{name}` violou regra `publish`: esperado `publish = false` (\"publish\": [] em cargo metadata)"
            ));
        }

        let license = pkg.get("license").and_then(Value::as_str);
        if license != Some("LicenseRef-Proprietary") {
            violations.push(format!(
                "pacote `{name}` violou regra `license`: esperado \"LicenseRef-Proprietary\", obtido {license:?}"
            ));
        }

        let edition = pkg.get("edition").and_then(Value::as_str);
        if edition != Some("2024") {
            violations.push(format!(
                "pacote `{name}` violou regra `edition`: esperado \"2024\", obtido {edition:?}"
            ));
        }

        let rust_version_ok = pkg
            .get("rust_version")
            .and_then(Value::as_str)
            .is_some_and(|v| !v.is_empty());
        if !rust_version_ok {
            violations.push(format!(
                "pacote `{name}` violou regra `rust_version`: esperado campo `rust-version` definido"
            ));
        }

        if name == "vultus-core"
            && let Some(deps) = pkg.get("dependencies").and_then(Value::as_array)
        {
            for dep in deps {
                let is_runtime_dep = dep.get("kind").is_none_or(Value::is_null);
                if is_runtime_dep {
                    let dep_name = dep
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or("<desconhecida>");
                    violations.push(format!(
                        "pacote `vultus-core` violou regra \"core sem dependências de runtime\": dependência normal `{dep_name}` não permitida"
                    ));
                }
            }
        }
    }

    Ok(())
}

fn check_root_license_files(repo_root: &Path, violations: &mut Vec<String>) -> Result<(), String> {
    let entries = std::fs::read_dir(repo_root)
        .map_err(|e| format!("falha ao listar raiz {}: {e}", repo_root.display()))?;

    for entry in entries {
        let entry = entry.map_err(|e| format!("falha ao ler entrada da raiz: {e}"))?;
        let name_os = entry.file_name();
        let name = name_os.to_string_lossy();
        if name.to_ascii_uppercase().starts_with("LICENSE") && name != "LICENSE" {
            violations.push(format!(
                "arquivo de licença não permitido na raiz: `{name}` (apenas `LICENSE` é permitido)"
            ));
        }
    }

    Ok(())
}
