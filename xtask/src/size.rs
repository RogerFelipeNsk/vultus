use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;

use sha2::{Digest, Sha256};

use crate::bench_runtime::{TempDirGuard, build_release_bin};
use crate::budgets::{
    BudgetEntry, BudgetEvalRow, collect_host_identity, is_size_metric, load_and_validate_budgets,
    print_budget_table,
};
use crate::gates::GateCtx;
use crate::models::resolve_model_artifact;

/// Compiles the minimal `rt-tract` release probe binary, checks component sizes against
/// `bench/budgets.toml`, and prints the top-10 largest contributors to the binary.
#[allow(clippy::too_many_lines)]
pub fn run_size(ctx: &GateCtx) -> Result<(), String> {
    let budgets_file = load_and_validate_budgets(&ctx.repo_root)?;
    let host = collect_host_identity();

    let matching: Vec<&BudgetEntry> = budgets_file
        .budget
        .iter()
        .filter(|b| {
            is_size_metric(&b.metric)
                && (b.status == "active" || b.status == "report")
                && (b.platform == host.platform || b.platform == "all")
        })
        .collect();

    if matching.is_empty() {
        println!(
            "AVISO: sem orçamentos de tamanho para esta plataforma ({}).",
            host.platform
        );
        return Ok(());
    }

    build_release_bin(
        &ctx.repo_root,
        "size_probe_tract",
        &["--no-default-features", "--features", "rt-tract"],
    )?;

    let target_root = resolve_target_root(&ctx.repo_root);
    let probe_bin = target_root.join("release").join("size_probe_tract");
    let probe_bytes = fs::metadata(&probe_bin)
        .map_err(|e| format!("falha ao inspecionar {}: {e}", probe_bin.display()))?
        .len();

    let (bf_bytes, bf_src) = measure_model_bytes(&ctx.repo_root, "blazeface-short-range-onnx")?;
    let (sf_bytes, sf_src) = measure_model_bytes(&ctx.repo_root, "sface-2021dec-onnx")?;

    let mut measured_map: BTreeMap<(&str, &str), u64> = BTreeMap::new();
    measured_map.insert(("core_probe", "stripped_bytes"), probe_bytes);
    measured_map.insert(("model_blazeface_onnx", "download_bytes"), bf_bytes);
    measured_map.insert(("model_blazeface_onnx", "installed_bytes"), bf_bytes);
    measured_map.insert(("model_sface_onnx", "download_bytes"), sf_bytes);
    measured_map.insert(("model_sface_onnx", "installed_bytes"), sf_bytes);

    let mut rows = Vec::with_capacity(matching.len());
    let mut failures = Vec::new();

    for b in &matching {
        let measured = measured_map
            .get(&(b.stage.as_str(), b.metric.as_str()))
            .copied()
            .ok_or_else(|| {
                format!(
                    "componente de tamanho ({}, {}) não medido para orçamento `{}`",
                    b.stage, b.metric, b.id
                )
            })?;
        #[allow(clippy::cast_precision_loss)]
        let measured_f = measured as f64;
        let measured_display = format_bytes(measured);
        let limit_display = b.limit.map_or_else(|| "-".to_owned(), format_limit_bytes);

        let (headroom_display, status_label) = match (b.status.as_str(), b.limit) {
            ("active", Some(limit_f)) => {
                let diff = limit_f - measured_f;
                let pct = if limit_f > 0.0 {
                    (diff / limit_f) * 100.0
                } else {
                    0.0
                };
                let ok = measured_f <= limit_f;
                if !ok {
                    failures.push(format!(
                        "estágio `{}` métrica `{}` medido={} > limite={} (orçamento `{}`)",
                        b.stage,
                        b.metric,
                        measured_display,
                        format_limit_bytes(limit_f),
                        b.id
                    ));
                }
                (
                    format!("{diff:+.0} B ({pct:+.1}%)"),
                    if ok {
                        "ok".to_owned()
                    } else {
                        "FAIL".to_owned()
                    },
                )
            }
            ("report", Some(limit_f)) => {
                let diff = limit_f - measured_f;
                let pct = if limit_f > 0.0 {
                    (diff / limit_f) * 100.0
                } else {
                    0.0
                };
                (format!("{diff:+.0} B ({pct:+.1}%)"), "report".to_owned())
            }
            ("report", None) => ("-".to_owned(), "report".to_owned()),
            _ => return Err(format!("estado inesperado `{}` em `{}`", b.status, b.id)),
        };

        rows.push(BudgetEvalRow {
            id: b.id.clone(),
            measured_display,
            limit_display,
            headroom_display,
            status_label,
        });
    }

    println!(
        "\n=== Vultus Size Gate (platform={}, {}, modelos: blazeface={}, sface={}) ===",
        host.platform, host.rustc_version, bf_src, sf_src
    );
    print_budget_table(&rows);

    print_top10_contributions(&ctx.repo_root, &target_root, &probe_bin)?;

    if failures.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "orçamento(s) de tamanho estourado(s):\n  - {}",
            failures.join("\n  - ")
        ))
    }
}

fn resolve_target_root(repo_root: &Path) -> PathBuf {
    std::env::var_os("CARGO_TARGET_DIR")
        .filter(|v| !v.is_empty())
        .map_or_else(|| repo_root.join("target"), PathBuf::from)
}

fn measure_model_bytes(repo_root: &Path, artifact_id: &str) -> Result<(u64, &'static str), String> {
    let resolved = resolve_model_artifact(repo_root, artifact_id)?;
    if resolved.path.is_file() {
        let len = fs::metadata(&resolved.path)
            .map_err(|e| format!("falha ao medir {}: {e}", resolved.path.display()))?
            .len();
        Ok((len, "cache"))
    } else {
        Ok((resolved.size_bytes, "manifest"))
    }
}

fn format_bytes(bytes: u64) -> String {
    #[allow(clippy::cast_precision_loss)]
    let mb = bytes as f64 / (1024.0 * 1024.0);
    format!("{bytes} B ({mb:.2} MB)")
}

fn format_limit_bytes(limit: f64) -> String {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let bytes = limit.round().max(0.0) as u64;
    format_bytes(bytes)
}

fn print_top10_contributions(
    repo_root: &Path,
    target_root: &Path,
    probe_bin: &Path,
) -> Result<(), String> {
    if has_cargo_bloat() {
        println!("\n=== Top-10 contribuições ao binário (cargo bloat --crates) ===");
        let out = Command::new("cargo")
            .args([
                "bloat",
                "--release",
                "-p",
                "vultus-infer",
                "--bin",
                "size_probe_tract",
                "--no-default-features",
                "--features",
                "rt-tract",
                "--crates",
                "-n",
                "10",
            ])
            .current_dir(repo_root)
            .output();
        if let Ok(o) = out
            && o.status.success()
        {
            println!("{}", String::from_utf8_lossy(&o.stdout).trim_end());
            return Ok(());
        }
    }

    let bin_sha = sha256_file_hex(probe_bin)?;
    let release_dir = target_root.join("release");
    let cache_sha_path = release_dir.join("size_probe_tract.top10.sha256");
    let cache_txt_path = release_dir.join("size_probe_tract.top10.txt");

    if let (Ok(saved_sha), Ok(saved_txt)) = (
        fs::read_to_string(&cache_sha_path),
        fs::read_to_string(&cache_txt_path),
    ) && saved_sha.trim() == bin_sha
    {
        println!("\n{saved_txt}");
        return Ok(());
    }

    let temp = TempDirGuard::create("vultus-size-nm")?;
    let probe_backup = temp.path.join("size_probe_tract_stripped_bak");
    fs::copy(probe_bin, &probe_backup)
        .map_err(|e| format!("falha ao copiar backup de {}: {e}", probe_bin.display()))?;
    let unstripped_bin = temp.path.join("size_probe_tract_unstripped");
    let status = Command::new("cargo")
        .args([
            "rustc",
            "--release",
            "-p",
            "vultus-infer",
            "--bin",
            "size_probe_tract",
            "--no-default-features",
            "--features",
            "rt-tract",
            "--",
            "-C",
            "strip=none",
            "-o",
        ])
        .arg(&unstripped_bin)
        .current_dir(repo_root)
        .status()
        .map_err(|e| format!("falha ao linkar cópia não-stripped para análise top-10: {e}"))?;

    // Restore the authentic stripped binary in `target/release/` in case `cargo rustc` touched it.
    let _ = fs::copy(&probe_backup, probe_bin);

    if !status.success() {
        return Err(format!(
            "`cargo rustc -C strip=none` de `size_probe_tract` falhou ({status})"
        ));
    }

    let nm_args: &[&str] = if cfg!(target_os = "macos") {
        &["-n", "-U"]
    } else {
        &["-n", "--defined-only"]
    };
    let nm_out = Command::new("nm")
        .args(nm_args)
        .arg(&unstripped_bin)
        .output()
        .map_err(|e| format!("falha ao executar `nm`: {e}"))?;

    if !nm_out.status.success() {
        return Err(format!("`nm` falhou ({})", nm_out.status));
    }

    let nm_text = String::from_utf8_lossy(&nm_out.stdout);
    let report = format_nm_top10_report(&nm_text);
    let _ = fs::write(&cache_txt_path, &report);
    let _ = fs::write(&cache_sha_path, format!("{bin_sha}\n"));

    println!("\n{report}");
    Ok(())
}

fn has_cargo_bloat() -> bool {
    Command::new("cargo")
        .args(["bloat", "--version"])
        .output()
        .is_ok_and(|o| o.status.success())
}

fn sha256_file_hex(path: &Path) -> Result<String, String> {
    let mut file =
        File::open(path).map_err(|e| format!("falha ao abrir {}: {e}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = [0_u8; 16 * 1024];
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| format!("falha ao ler {}: {e}", path.display()))?;
        if n == 0 {
            break;
        }
        if let Some(chunk) = buf.get(..n) {
            hasher.update(chunk);
        }
    }
    let digest: [u8; 32] = hasher.finalize().into();
    let mut out = String::with_capacity(64);
    for b in digest {
        let _ = write!(out, "{b:02x}");
    }
    Ok(out)
}

struct SymEntry {
    addr: u64,
    name: String,
}

fn format_nm_top10_report(nm_stdout: &str) -> String {
    let mut text_syms: Vec<SymEntry> = Vec::new();
    for line in nm_stdout.lines() {
        let mut parts = line.split_whitespace();
        let Some(addr_hex) = parts.next() else {
            continue;
        };
        let Some(sym_type) = parts.next() else {
            continue;
        };
        let Some(name) = parts.next() else {
            continue;
        };
        if sym_type != "t" && sym_type != "T" {
            continue;
        }
        if name == "__mh_execute_header" {
            continue;
        }
        if let Ok(addr) = u64::from_str_radix(addr_hex.trim_start_matches("0x"), 16) {
            text_syms.push(SymEntry {
                addr,
                name: name.to_owned(),
            });
        }
    }

    text_syms.sort_by_key(|s| s.addr);

    let mut by_crate: BTreeMap<String, u64> = BTreeMap::new();
    let mut sym_sizes: Vec<(u64, String, String)> = Vec::with_capacity(text_syms.len());
    let mut total_bytes: u64 = 0;

    for pair in text_syms.windows(2) {
        let (Some(cur), Some(next)) = (pair.first(), pair.get(1)) else {
            continue;
        };
        let span = next.addr.saturating_sub(cur.addr);
        // Ignore cross-section jumps if non-text addresses ever slipped in.
        if span == 0 || span > 8 * 1024 * 1024 {
            continue;
        }
        total_bytes = total_bytes.saturating_add(span);
        let crate_name = extract_crate_name(&cur.name);
        *by_crate.entry(crate_name.clone()).or_insert(0) += span;
        sym_sizes.push((span, crate_name, cur.name.clone()));
    }

    let mut crate_ranking: Vec<(String, u64)> = by_crate.into_iter().collect();
    crate_ranking.sort_by_key(|a| std::cmp::Reverse(a.1));

    sym_sizes.sort_by_key(|a| std::cmp::Reverse(a.0));

    let mut out = String::new();
    let _ = writeln!(
        out,
        "=== Top-10 contribuições ao binário `size_probe_tract` (via `nm -n` sem strip; texto medido = {}) ===",
        format_bytes(total_bytes)
    );
    let _ = writeln!(
        out,
        "{:<4} | {:<24} | {:>14} | {:>7}",
        "#", "crate", "bytes", "% texto"
    );
    let _ = writeln!(out, "{:-<4}-+-{:-<24}-+-{:-<14}-+-{:-<7}", "", "", "", "");
    for (idx, (crate_name, bytes)) in crate_ranking.iter().take(10).enumerate() {
        #[allow(clippy::cast_precision_loss)]
        let pct = if total_bytes > 0 {
            (*bytes as f64 / total_bytes as f64) * 100.0
        } else {
            0.0
        };
        let _ = writeln!(
            out,
            "{:<4} | {:<24} | {:>14} | {:>6.2}%",
            idx + 1,
            crate_name,
            bytes,
            pct
        );
    }

    let _ = writeln!(out, "\nTop-10 símbolos individuais (__text):");
    for (idx, (bytes, crate_name, sym)) in sym_sizes.iter().take(10).enumerate() {
        let short_sym = if sym.len() > 72 {
            format!("{}...", &sym[..72])
        } else {
            sym.clone()
        };
        let _ = writeln!(
            out,
            "  {:>2}. {:>8} B  [{:<16}] {}",
            idx + 1,
            bytes,
            crate_name,
            short_sym
        );
    }
    out
}

fn extract_crate_name(sym: &str) -> String {
    let trimmed = sym.strip_prefix("__R").or_else(|| sym.strip_prefix("_R"));
    if let Some(rest) = trimmed
        && let Some(crate_name) = parse_rust_v0_crate(rest)
    {
        return crate_name;
    }
    if let Some(rest) = sym.strip_prefix("__ZN").or_else(|| sym.strip_prefix("_ZN"))
        && let Some((ident, _)) = parse_len_prefixed_ident(rest)
    {
        return ident.to_owned();
    }
    "[native/other]".to_owned()
}

fn parse_rust_v0_crate(s: &str) -> Option<String> {
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes.get(i) == Some(&b'C') {
            let mut j = i + 1;
            while j < bytes.len() && bytes.get(j).is_some_and(u8::is_ascii_alphanumeric) {
                j += 1;
            }
            if j > i + 1
                && bytes.get(j) == Some(&b'_')
                && let Some(after) = s.get(j + 1..)
                && let Some((ident, _)) = parse_len_prefixed_ident(after)
            {
                return Some(ident.to_owned());
            }
        }
        i += 1;
    }
    None
}

fn parse_len_prefixed_ident(s: &str) -> Option<(&str, &str)> {
    let bytes = s.as_bytes();
    let mut digits_end = 0;
    while digits_end < bytes.len() && bytes.get(digits_end).is_some_and(u8::is_ascii_digit) {
        digits_end += 1;
    }
    if digits_end == 0 {
        return None;
    }
    let len: usize = s.get(..digits_end)?.parse().ok()?;
    let rest = s.get(digits_end..)?;
    let ident = rest.get(..len)?;
    if ident
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'_')
    {
        Some((ident, rest.get(len..).unwrap_or("")))
    } else {
        None
    }
}
