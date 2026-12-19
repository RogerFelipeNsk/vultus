//! Workspace automation (`cargo xtask`) for Vultus quality gates and self-tests.

// `xtask` is an interactive/CI CLI tool whose primary purpose is printing status,
// commands, and summary tables to stdout/stderr.
#![allow(clippy::print_stdout, clippy::print_stderr)]

mod android;
mod api;
mod bench_runtime;
mod budgets;
mod docs;
mod e2e;
mod eval;
mod fixtures;
mod gates;
mod ios;
mod models;
mod perf;
mod selftest;
mod size;
mod status;
mod yuv_vectors;

use std::process::ExitCode;

use gates::{BaselineMode, GATES, GateCtx, discover_repo_root, run_ci};

fn print_usage() {
    println!("Uso: cargo xtask <comando> [opções]");
    println!();
    println!("Comandos:");
    println!("  ci [--offline]       Roda todos os gates de CI em sequência sem parar no 1º erro");
    for gate in GATES {
        let tag = if gate.in_ci { "ci" } else { "extra" };
        println!("  {:<20} {} [{}]", gate.name, gate.description, tag);
    }
    println!(
        "  {:<20} Baixa e verifica SHA-256 dos artefatos de models/manifest.toml [extra]",
        "fetch-models"
    );
    println!(
        "  {:<20} Baixa e verifica SHA-256/dimensões das fotos de bench/fixtures/faces/ [extra]",
        "fetch-fixtures"
    );
    println!(
        "  {:<20} Converte artefatos derivados declarados em models/manifest.toml [extra]",
        "convert-models"
    );
    println!(
        "  {:<20} Executa benchmark ort vs tract, consistência e sanidade 1:1 no host [extra]",
        "bench-runtime"
    );
    println!(
        "  {:<20} Executa prova offline T10 (qualidade, gate, cadastro e 1:1) no host [extra]",
        "e2e"
    );
    println!(
        "  eval --input <json> --output <json> Avalia resultados biométricos rotulados no host [extra]"
    );
    println!(
        "  {:<20} Gera vetores de referência OpenCV (YUV→RGB) via uv [extra]",
        "gen-yuv-vectors"
    );
    println!();
    println!("Opções:");
    println!("  --offline            Pula checagem de advisories no gate `deny`");
    println!("  --write              Regenera REQUIREMENTS.md (`docs`) ou public-api.txt (`api`)");
    println!("  --only <id>          Restringe `fetch-models` a um único artefato do manifesto");
    println!(
        "  --verify             Apenas verifica `models/cache/` ou as fotos de fixtures, sem rede (`fetch-models`, `fetch-fixtures`)"
    );
    println!(
        "  --slow               Inclui casos lentos S19 e S20 no `selftest` (compila release / mede perf)"
    );
    println!("  --inspect-aar <path> Apenas inspeciona um AAR existente no comando `android`");
    println!(
        "  --inspect-xcframework <path> Apenas inspeciona um XCFramework existente no comando `ios`"
    );
    println!(
        "  --selftest           Executa provas negativas em cópias temporárias (`android` ou `ios`)"
    );
    println!(
        "  --update-baseline    Atualiza linhas de base em `bench/budgets.toml` no `perf` (não afrouxa limites)"
    );
    println!(
        "  --allow-relax        Permite que `perf --update-baseline` afrouxe limites existentes"
    );
    println!("  -h, --help           Mostra esta ajuda");
}

#[allow(clippy::too_many_lines)]
fn run() -> Result<(), String> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    if arguments.first().is_some_and(|arg| arg == "eval") {
        return eval::run_eval(&arguments[1..]);
    }
    let mut args = arguments.into_iter();
    let mut command: Option<String> = None;
    let mut offline = false;
    let mut write = false;
    let mut only: Option<String> = None;
    let mut verify = false;
    let mut slow = false;
    let mut update_baseline = false;
    let mut allow_relax = false;
    let mut inspect_aar: Option<std::path::PathBuf> = None;
    let mut inspect_xcframework: Option<std::path::PathBuf> = None;
    let mut selftest_flag = false;

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                print_usage();
                return Ok(());
            }
            "--offline" => offline = true,
            "--write" => write = true,
            "--verify" => verify = true,
            "--slow" => slow = true,
            "--selftest" => selftest_flag = true,
            "--inspect-aar" => {
                let val = args
                    .next()
                    .ok_or_else(|| "opção `--inspect-aar` requer um `<path>`".to_owned())?;
                inspect_aar = Some(std::path::PathBuf::from(val));
            }
            "--inspect-xcframework" => {
                let val = args
                    .next()
                    .ok_or_else(|| "opção `--inspect-xcframework` requer um `<path>`".to_owned())?;
                inspect_xcframework = Some(std::path::PathBuf::from(val));
            }
            "--update-baseline" => update_baseline = true,
            "--allow-relax" => allow_relax = true,
            "--only" => {
                let val = args
                    .next()
                    .ok_or_else(|| "opção `--only` requer um `<id>`".to_owned())?;
                only = Some(val);
            }
            flag if flag.starts_with('-') => {
                return Err(format!("opção desconhecida: {flag}"));
            }
            pos => {
                if command.is_some() {
                    return Err(format!("argumento inesperado: {pos}"));
                }
                command = Some(pos.to_owned());
            }
        }
    }

    let Some(cmd) = command else {
        print_usage();
        return Err("nenhum subcomando informado".to_owned());
    };

    if write && cmd != "docs" && cmd != "api" {
        return Err(format!(
            "opção `--write` só é suportada pelos comandos `docs` e `api`, não `{cmd}`"
        ));
    }
    if only.is_some() && cmd != "fetch-models" {
        return Err(format!(
            "opção `--only` é suportada apenas por `fetch-models`, não `{cmd}`"
        ));
    }
    if verify && cmd != "fetch-models" && cmd != "fetch-fixtures" {
        return Err(format!(
            "opção `--verify` é suportada apenas por `fetch-models` e `fetch-fixtures`, não `{cmd}`"
        ));
    }
    if slow && cmd != "selftest" {
        return Err(format!(
            "opção `--slow` é suportada apenas por `selftest`, não `{cmd}`"
        ));
    }
    if (update_baseline || allow_relax) && cmd != "perf" {
        return Err(format!(
            "opções `--update-baseline` e `--allow-relax` são suportadas apenas por `perf`, não `{cmd}`"
        ));
    }
    if allow_relax && !update_baseline {
        return Err("opção `--allow-relax` requer `--update-baseline`".to_owned());
    }
    if inspect_aar.is_some() && cmd != "android" {
        return Err(format!(
            "opção `--inspect-aar` é suportada apenas por `android`, não `{cmd}`"
        ));
    }
    if inspect_xcframework.is_some() && cmd != "ios" {
        return Err(format!(
            "opção `--inspect-xcframework` é suportada apenas por `ios`, não `{cmd}`"
        ));
    }
    if selftest_flag && cmd != "android" && cmd != "ios" {
        return Err(format!(
            "opção `--selftest` é suportada apenas por `android` e `ios`, não `{cmd}`"
        ));
    }
    if inspect_aar.is_some() && selftest_flag {
        return Err("opções `--inspect-aar` e `--selftest` são mutuamente exclusivas".to_owned());
    }
    if inspect_xcframework.is_some() && selftest_flag {
        return Err(
            "opções `--inspect-xcframework` e `--selftest` são mutuamente exclusivas".to_owned(),
        );
    }

    let baseline_mode = match (update_baseline, allow_relax) {
        (false, _) => BaselineMode::CheckOnly,
        (true, false) => BaselineMode::UpdateStrict,
        (true, true) => BaselineMode::UpdateAllowRelax,
    };

    let repo_root = discover_repo_root()?;
    let ctx = GateCtx {
        repo_root,
        offline,
        write,
        slow,
        baseline_mode,
    };

    if cmd == "ci" {
        return run_ci(&ctx);
    }

    if cmd == "fetch-models" {
        return models::run_fetch_models(&ctx, only.as_deref(), verify);
    }

    if cmd == "fetch-fixtures" {
        return fixtures::run_fetch_fixtures(&ctx, verify);
    }

    if cmd == "convert-models" {
        return models::run_convert_models(&ctx);
    }

    if cmd == "bench-runtime" {
        return bench_runtime::run_bench_runtime(&ctx);
    }

    if cmd == "e2e" {
        return e2e::run_e2e(&ctx);
    }

    if cmd == "gen-yuv-vectors" {
        return yuv_vectors::run_gen_yuv_vectors(&ctx);
    }

    if cmd == "android" {
        return android::run_android_cli(&ctx, inspect_aar.as_deref(), selftest_flag);
    }

    if cmd == "ios" {
        return ios::run_ios_cli(&ctx, inspect_xcframework.as_deref(), selftest_flag);
    }

    if let Some(gate) = GATES.iter().find(|g| g.name == cmd) {
        return (gate.run)(&ctx);
    }

    print_usage();
    Err(format!("subcomando desconhecido: {cmd}"))
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("erro: {err}");
            ExitCode::FAILURE
        }
    }
}
