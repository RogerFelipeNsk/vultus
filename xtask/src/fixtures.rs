//! `cargo xtask fetch-fixtures`: baixa e verifica as fotos de `bench/fixtures/faces/` a partir do
//! `PROVENANCE.toml`. As fotos não são versionadas (`.gitignore`); só o `PROVENANCE.toml` é.

use std::fs;
use std::path::Path;
use std::process::Command;

use crate::gates::GateCtx;
use crate::models::{
    FixtureEntry, MAX_FIXTURE_BYTES, ProvenanceFile, curl_download, is_safe_fixture_filename,
    parse_toml, read_image_dimensions, stream_sha256,
};

const FACES_REL: &str = "bench/fixtures/faces";
const PROVENANCE_REL: &str = "bench/fixtures/faces/PROVENANCE.toml";

/// Variável que torna a ausência de fotos uma violação do gate `models` (usada no CI).
pub(crate) const REQUIRE_ENV: &str = "VULTUS_REQUIRE_FIXTURES";

/// `true` quando `VULTUS_REQUIRE_FIXTURES` está definida com valor diferente de vazio/`0`.
pub(crate) fn require_fixtures() -> bool {
    std::env::var_os(REQUIRE_ENV).is_some_and(|v| !v.is_empty() && v != "0")
}

/// Baixa (ou apenas verifica com `--verify`) cada foto declarada em `PROVENANCE.toml`.
pub fn run_fetch_fixtures(ctx: &GateCtx, verify_only: bool) -> Result<(), String> {
    let faces_dir = ctx.repo_root.join("bench").join("fixtures").join("faces");
    let provenance: ProvenanceFile =
        parse_toml(&faces_dir.join("PROVENANCE.toml"), PROVENANCE_REL)?;
    if provenance.schema_version != 1 {
        return Err(format!(
            "{PROVENANCE_REL}: `schema_version` esperado 1, obtido {}",
            provenance.schema_version
        ));
    }
    if provenance.fixture.is_empty() {
        return Err(format!("{PROVENANCE_REL}: nenhuma fixture declarada"));
    }
    for fix in &provenance.fixture {
        process_fixture(&faces_dir, fix, verify_only)?;
    }
    Ok(())
}

fn process_fixture(faces_dir: &Path, fix: &FixtureEntry, verify_only: bool) -> Result<(), String> {
    if !is_safe_fixture_filename(&fix.file) {
        return Err(format!(
            "{PROVENANCE_REL}: fixture `{}`: nome de arquivo inválido (use nome simples .jpg/.jpeg/.png)",
            fix.file
        ));
    }
    let final_path = faces_dir.join(&fix.file);

    if verify_only {
        if !final_path.is_file() {
            return Err(format!(
                "fixture `{}` ausente em {}; rode `cargo xtask fetch-fixtures`",
                fix.file,
                final_path.display()
            ));
        }
        verify_fixture_file(fix, &final_path)?;
        println!("ok (verificado): {} -> {}", fix.file, final_path.display());
        return Ok(());
    }

    if final_path.is_file() {
        match verify_fixture_file(fix, &final_path) {
            Ok(()) => {
                println!(
                    "ok (íntegro, sem download): {} -> {}",
                    fix.file,
                    final_path.display()
                );
                return Ok(());
            }
            Err(err) => {
                println!("aviso: foto local divergente, baixando de novo ({err})");
                let _ = fs::remove_file(&final_path);
            }
        }
    }

    let tmp_path = faces_dir.join(format!("{}.tmp", fix.file));
    curl_download(&fix.file, &fix.source_url, &tmp_path)?;
    if let Err(err) = verify_fixture_file(fix, &tmp_path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }
    fs::rename(&tmp_path, &final_path).map_err(|e| {
        let _ = fs::remove_file(&tmp_path);
        format!(
            "falha ao mover fixture `{}` para {}: {e}",
            fix.file,
            final_path.display()
        )
    })?;
    println!(
        "ok (baixado e verificado): {} (sha256={}, {}x{}) -> {}",
        fix.file,
        fix.sha256,
        fix.width,
        fix.height,
        final_path.display()
    );
    Ok(())
}

/// Confere SHA-256, largura e altura do arquivo contra o `PROVENANCE.toml`.
pub(crate) fn verify_fixture_file(fix: &FixtureEntry, path: &Path) -> Result<(), String> {
    let hint = format!(
        "a origem ({}) pode ter mudado ou o PROVENANCE.toml está desatualizado; confira a foto e corrija sha256/width/height. Nunca commite a foto",
        fix.source_url
    );
    let (_, actual_sha) = stream_sha256(path, Some(MAX_FIXTURE_BYTES))
        .map_err(|e| format!("fixture `{}`: {e}", fix.file))?;
    if actual_sha != fix.sha256 {
        return Err(format!(
            "fixture `{}`: SHA-256 divergente em {} (esperado {}, obtido {actual_sha}); {hint}",
            fix.file,
            path.display(),
            fix.sha256
        ));
    }
    let (w, h) = read_image_dimensions(path).map_err(|e| format!("fixture `{}`: {e}", fix.file))?;
    if w != fix.width || h != fix.height {
        return Err(format!(
            "fixture `{}`: dimensões divergentes em {} (declarado {}x{}, real {w}x{h}); {hint}",
            fix.file,
            path.display(),
            fix.width,
            fix.height
        ));
    }
    Ok(())
}

/// Imagens de `bench/fixtures/faces/` rastreadas pelo Git. `Ok(None)` quando `repo_root` não é um
/// repositório Git (por exemplo, a cópia temporária do `selftest`).
pub(crate) fn tracked_fixture_images(repo_root: &Path) -> Result<Option<Vec<String>>, String> {
    if !repo_root.join(".git").exists() {
        return Ok(None);
    }
    let output = Command::new("git")
        .arg("-C")
        .arg(repo_root)
        .args(["ls-files", "-z", "--", FACES_REL])
        .output()
        .map_err(|e| format!("falha ao executar `git ls-files`: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "`git ls-files` falhou: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(Some(parse_tracked_images(&String::from_utf8_lossy(
        &output.stdout,
    ))))
}

fn parse_tracked_images(ls_files_z: &str) -> Vec<String> {
    ls_files_z
        .split('\0')
        .filter(|p| !p.is_empty())
        .filter(|p| {
            Path::new(p).extension().is_some_and(|ext| {
                ext.eq_ignore_ascii_case("jpg")
                    || ext.eq_ignore_ascii_case("jpeg")
                    || ext.eq_ignore_ascii_case("png")
            })
        })
        .map(str::to_owned)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{parse_tracked_images, process_fixture, verify_fixture_file};
    use crate::models::{FixtureEntry, stream_sha256};
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "vultus-fixtures-{tag}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// JPEG sintético mínimo (SOI + SOF0 + EOI) com as dimensões pedidas.
    fn tiny_jpeg(width: u16, height: u16) -> Vec<u8> {
        let mut bytes = vec![0xFF, 0xD8, 0xFF, 0xC0, 0x00, 0x11, 0x08];
        bytes.extend_from_slice(&height.to_be_bytes());
        bytes.extend_from_slice(&width.to_be_bytes());
        bytes.extend_from_slice(&[0x03, 0x01, 0x22, 0x00, 0x02, 0x11, 0x01, 0x03, 0x11, 0x01]);
        bytes.extend_from_slice(&[0xFF, 0xD9]);
        bytes
    }

    fn entry(file: &str, sha256: &str, width: u32, height: u32, url: &str) -> FixtureEntry {
        FixtureEntry {
            file: file.to_owned(),
            identity: "id99".to_owned(),
            usage: "internal-test".to_owned(),
            session: "s".to_owned(),
            year: 2020,
            source_url: url.to_owned(),
            license: "public-domain".to_owned(),
            license_evidence_url: "https://example.org/e".to_owned(),
            author: "a".to_owned(),
            sha256: sha256.to_owned(),
            width,
            height,
            accessed: "2026-12-15".to_owned(),
        }
    }

    fn sha_of(path: &Path) -> String {
        stream_sha256(path, None).unwrap().1
    }

    #[test]
    fn verify_accepts_matching_hash_and_dimensions() {
        let dir = temp_dir("ok");
        let photo = dir.join("a.jpg");
        fs::write(&photo, tiny_jpeg(40, 60)).unwrap();
        let fix = entry(
            "a.jpg",
            &sha_of(&photo),
            40,
            60,
            "https://example.org/a.jpg",
        );
        verify_fixture_file(&fix, &photo).unwrap();
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn verify_rejects_hash_mismatch_with_actionable_error() {
        let dir = temp_dir("hash");
        let photo = dir.join("a.jpg");
        fs::write(&photo, tiny_jpeg(40, 60)).unwrap();
        let fix = entry(
            "a.jpg",
            &"0".repeat(64),
            40,
            60,
            "https://example.org/a.jpg",
        );
        let err = verify_fixture_file(&fix, &photo).unwrap_err();
        assert!(err.contains("SHA-256 divergente"), "{err}");
        assert!(err.contains("https://example.org/a.jpg"), "{err}");
        assert!(err.contains("Nunca commite a foto"), "{err}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn verify_rejects_dimension_mismatch() {
        let dir = temp_dir("dim");
        let photo = dir.join("a.jpg");
        fs::write(&photo, tiny_jpeg(40, 60)).unwrap();
        let fix = entry(
            "a.jpg",
            &sha_of(&photo),
            41,
            60,
            "https://example.org/a.jpg",
        );
        let err = verify_fixture_file(&fix, &photo).unwrap_err();
        assert!(err.contains("dimensões divergentes"), "{err}");
        assert!(err.contains("declarado 41x60, real 40x60"), "{err}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn intact_local_file_is_not_downloaded_again() {
        let dir = temp_dir("intact");
        let photo = dir.join("a.jpg");
        fs::write(&photo, tiny_jpeg(40, 60)).unwrap();
        // URL inválida: qualquer tentativa de download falharia.
        let fix = entry("a.jpg", &sha_of(&photo), 40, 60, "file:///nao/existe.jpg");
        process_fixture(&dir, &fix, false).unwrap();
        assert!(photo.is_file());
        assert!(!dir.join("a.jpg.tmp").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn verify_only_reports_missing_photo() {
        let dir = temp_dir("missing");
        let fix = entry(
            "a.jpg",
            &"0".repeat(64),
            40,
            60,
            "https://example.org/a.jpg",
        );
        let err = process_fixture(&dir, &fix, true).unwrap_err();
        assert!(err.contains("ausente"), "{err}");
        assert!(err.contains("cargo xtask fetch-fixtures"), "{err}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn download_from_local_source_verifies_before_publishing() {
        let src_dir = temp_dir("src");
        let dst_dir = temp_dir("dst");
        let source = src_dir.join("origem.jpg");
        fs::write(&source, tiny_jpeg(40, 60)).unwrap();
        let url = format!("file://{}", source.display());

        let good = entry("a.jpg", &sha_of(&source), 40, 60, &url);
        process_fixture(&dst_dir, &good, false).unwrap();
        assert!(dst_dir.join("a.jpg").is_file());

        let bad = entry("b.jpg", &"1".repeat(64), 40, 60, &url);
        let err = process_fixture(&dst_dir, &bad, false).unwrap_err();
        assert!(err.contains("SHA-256 divergente"), "{err}");
        assert!(!dst_dir.join("b.jpg").exists());
        assert!(!dst_dir.join("b.jpg.tmp").exists());

        let wrong_dim = entry("c.jpg", &sha_of(&source), 99, 60, &url);
        let err = process_fixture(&dst_dir, &wrong_dim, false).unwrap_err();
        assert!(err.contains("dimensões divergentes"), "{err}");
        assert!(!dst_dir.join("c.jpg").exists());

        let _ = fs::remove_dir_all(&src_dir);
        let _ = fs::remove_dir_all(&dst_dir);
    }

    #[test]
    fn diverging_local_file_is_replaced_by_verified_download() {
        let src_dir = temp_dir("src2");
        let dst_dir = temp_dir("dst2");
        let source = src_dir.join("origem.jpg");
        fs::write(&source, tiny_jpeg(40, 60)).unwrap();
        fs::write(dst_dir.join("a.jpg"), b"corrompido").unwrap();
        let url = format!("file://{}", source.display());
        let fix = entry("a.jpg", &sha_of(&source), 40, 60, &url);
        process_fixture(&dst_dir, &fix, false).unwrap();
        assert_eq!(sha_of(&dst_dir.join("a.jpg")), fix.sha256);
        let _ = fs::remove_dir_all(&src_dir);
        let _ = fs::remove_dir_all(&dst_dir);
    }

    #[test]
    fn tracked_images_ignore_provenance_and_other_files() {
        let out = "bench/fixtures/faces/PROVENANCE.toml\0bench/fixtures/faces/id01_a.jpg\0bench/fixtures/faces/x.PNG\0";
        assert_eq!(
            parse_tracked_images(out),
            vec![
                "bench/fixtures/faces/id01_a.jpg".to_owned(),
                "bench/fixtures/faces/x.PNG".to_owned()
            ]
        );
        assert_eq!(parse_tracked_images(""), Vec::<String>::new());
    }
}
