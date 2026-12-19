//! Gate `status`: the vault status codes must be identical in the single source of truth
//! (`crates/vultus-ffi/vault-status-codes.txt`), the Kotlin `VaultStatus` object and the Rust
//! `VaultFailure::code`/`from_code`. A missing block, an empty file or a malformed line is a
//! failure, never a silent pass.

use std::collections::BTreeMap;
use std::fs;

use crate::gates::GateCtx;

const CODES_REL: &str = "crates/vultus-ffi/vault-status-codes.txt";
const KOTLIN_REL: &str = "android/vultus-sdk/src/main/kotlin/com/vultus/sdk/storage/VaultStatus.kt";
const RUST_REL: &str = "crates/vultus-ffi/src/android_storage.rs";

type Table = BTreeMap<String, u32>;

pub fn gate_status(ctx: &GateCtx) -> Result<(), String> {
    let read = |rel: &str| {
        fs::read_to_string(ctx.repo_root.join(rel)).map_err(|e| format!("falha ao ler {rel}: {e}"))
    };
    let count = check_status(&read(CODES_REL)?, &read(KOTLIN_REL)?, &read(RUST_REL)?)?;
    println!("status do cofre: {count} códigos idênticos em txt, Kotlin e Rust");
    Ok(())
}

/// Compares the three sources; returns the number of codes on success.
pub fn check_status(codes_txt: &str, kotlin: &str, rust: &str) -> Result<usize, String> {
    let source = parse_codes(codes_txt)?;
    let kt = parse_kotlin(kotlin)?;
    diff("VaultStatus.kt", &source, &kt)?;

    let (code_fn, from_code_fn) = rust_tables(rust)?;
    // Rust has no `OK` (0 is handled by the caller) and `from_code` has no explicit `UNKNOWN`.
    let mut expected: Table = source.clone();
    expected.remove("OK");
    diff("android_storage.rs `code()`", &expected, &code_fn)?;
    expected.remove("UNKNOWN");
    diff("android_storage.rs `from_code()`", &expected, &from_code_fn)?;
    Ok(source.len())
}

fn diff(label: &str, source: &Table, other: &Table) -> Result<(), String> {
    let mut problems = Vec::new();
    for (name, value) in source {
        match other.get(name) {
            None => problems.push(format!("{name}={value} ausente")),
            Some(v) if v != value => {
                problems.push(format!("{name}: fonte única={value}, {label}={v}"));
            }
            Some(_) => {}
        }
    }
    for name in other.keys().filter(|n| !source.contains_key(*n)) {
        problems.push(format!("{name} não existe na fonte única"));
    }
    if problems.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "status do cofre diverge em {label} (fonte: {CODES_REL}): {}",
            problems.join("; ")
        ))
    }
}

fn parse_codes(text: &str) -> Result<Table, String> {
    let mut table = Table::new();
    for (i, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (name, value) = line.split_once('=').ok_or_else(|| {
            format!(
                "{CODES_REL}:{}: esperado NOME=número, achei `{line}`",
                i + 1
            )
        })?;
        let value: u32 = value
            .trim()
            .parse()
            .map_err(|_| format!("{CODES_REL}:{}: número inválido em `{line}`", i + 1))?;
        if value > 255 || name.trim().is_empty() {
            return Err(format!("{CODES_REL}:{}: entrada inválida `{line}`", i + 1));
        }
        if table.insert(name.trim().to_owned(), value).is_some() {
            return Err(format!(
                "{CODES_REL}:{}: nome repetido `{}`",
                i + 1,
                name.trim()
            ));
        }
    }
    if table.get("OK") != Some(&0) {
        return Err(format!("{CODES_REL}: vazio ou sem `OK=0`"));
    }
    let mut values: Vec<u32> = table.values().copied().collect();
    values.sort_unstable();
    values.dedup();
    if values.len() != table.len() {
        return Err(format!("{CODES_REL}: números repetidos"));
    }
    Ok(table)
}

fn parse_kotlin(text: &str) -> Result<Table, String> {
    let mut table = Table::new();
    for line in text.lines() {
        let Some(rest) = line.trim().strip_prefix("const val ") else {
            continue;
        };
        let (name, value) = rest
            .split_once('=')
            .ok_or_else(|| format!("{KOTLIN_REL}: constante malformada `{line}`"))?;
        let value: u32 = value
            .trim()
            .parse()
            .map_err(|_| format!("{KOTLIN_REL}: valor inválido em `{line}`"))?;
        table.insert(name.trim().to_owned(), value);
    }
    if table.is_empty() {
        return Err(format!("{KOTLIN_REL}: nenhuma `const val` encontrada"));
    }
    Ok(table)
}

fn screaming(camel: &str) -> String {
    let mut out = String::new();
    for (i, c) in camel.chars().enumerate() {
        if c.is_ascii_uppercase() && i > 0 {
            out.push('_');
        }
        out.push(c.to_ascii_uppercase());
    }
    out
}

/// Returns (`code()` table, `from_code()` table) as NAME -> number.
fn rust_tables(rust: &str) -> Result<(Table, Table), String> {
    let block = |marker: &str| -> Result<&str, String> {
        let start = rust
            .find(marker)
            .ok_or_else(|| format!("{RUST_REL}: bloco `{marker}` não encontrado"))?;
        let body = &rust[start..];
        let open = body
            .find("match ")
            .ok_or_else(|| format!("{RUST_REL}: `{marker}` sem `match`"))?;
        let end = body[open..]
            .find("\n        }\n")
            .ok_or_else(|| format!("{RUST_REL}: fim do `match` de `{marker}` não encontrado"))?;
        Ok(&body[open..open + end])
    };

    let mut code_fn = Table::new();
    for line in block("pub const fn code(")?.lines() {
        if let Some((lhs, rhs)) = line.trim().split_once("=>")
            && let Some(variant) = lhs.trim().strip_prefix("Self::")
        {
            let n: u32 = rhs
                .trim()
                .trim_end_matches(',')
                .parse()
                .map_err(|_| format!("{RUST_REL}: `code()` linha inválida `{line}`"))?;
            code_fn.insert(screaming(variant), n);
        }
    }
    let mut from_code_fn = Table::new();
    for line in block("pub const fn from_code(")?.lines() {
        if let Some((lhs, rhs)) = line.trim().split_once("=>")
            && let (Ok(n), Some(variant)) = (
                lhs.trim().parse::<u32>(),
                rhs.trim().trim_end_matches(',').strip_prefix("Self::"),
            )
        {
            from_code_fn.insert(screaming(variant), n);
        }
    }
    if code_fn.is_empty() || from_code_fn.is_empty() {
        return Err(format!(
            "{RUST_REL}: `code()`/`from_code()` sem entradas reconhecidas"
        ));
    }
    Ok((code_fn, from_code_fn))
}

#[cfg(test)]
mod tests {
    use super::*;

    const TXT: &str = "OK=0\nNOT_FOUND=2\nKEY_LOST=4\nUNKNOWN=255\n";
    const KT: &str = "object S {\n const val OK = 0\n const val NOT_FOUND = 2\n const val KEY_LOST = 4\n const val UNKNOWN = 255\n}\n";
    const RS: &str = "    pub const fn from_code(code: u8) -> Self {\n        match code {\n            2 => Self::NotFound,\n            4 => Self::KeyLost,\n            _ => Self::Unknown,\n        }\n    }\n\n    pub const fn code(self) -> u8 {\n        match self {\n            Self::NotFound => 2,\n            Self::KeyLost => 4,\n            Self::Unknown => 255,\n        }\n    }\n";

    #[test]
    fn identical_sources_pass() {
        assert_eq!(check_status(TXT, KT, RS), Ok(4));
    }

    #[test]
    fn kotlin_divergence_fails() {
        let kt = KT.replace("KEY_LOST = 4", "KEY_LOST = 2");
        assert!(check_status(TXT, &kt, RS).unwrap_err().contains("KEY_LOST"));
    }

    #[test]
    fn rust_from_code_divergence_fails() {
        let rs = RS.replace("4 => Self::KeyLost", "4 => Self::NotFound");
        let err = check_status(TXT, KT, &rs).unwrap_err();
        assert!(
            err.contains("from_code") && err.contains("KEY_LOST"),
            "{err}"
        );
    }

    #[test]
    fn missing_blocks_and_empty_file_fail() {
        assert!(
            check_status(TXT, KT, "fn nada() {}")
                .unwrap_err()
                .contains("não encontrado")
        );
        assert!(check_status("# vazio\n", KT, RS).is_err());
        assert!(check_status(TXT, "object S {}", RS).is_err());
        assert!(check_status("OK=0\nlixo\n", KT, RS).is_err());
    }
}
