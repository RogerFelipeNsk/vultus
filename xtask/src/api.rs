//! Public API snapshot extraction and verification (`cargo xtask api`).
//!
//! Uses `RUSTC_BOOTSTRAP=1` strictly inside the `cargo rustdoc` child process on the
//! pinned toolchain (`1.100.1`, rustdoc JSON `format_version = 61`) to extract a
//! deterministic public API snapshot for `vultus-core`.

use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

use serde_json::Value;

use crate::gates::GateCtx;

const EXPECTED_RUSTDOC_FORMAT_VERSION: u64 = 61;
const SNAPSHOT_REL_PATH: &str = "crates/vultus-core/api/public-api.txt";

/// Extracts the normalized public API of `vultus-core` and checks or updates `public-api.txt`.
pub fn gate_api(ctx: &GateCtx) -> Result<(), String> {
    let target_dir = std::env::var_os("CARGO_TARGET_DIR")
        .map_or_else(|| ctx.repo_root.join("target"), PathBuf::from);

    let args = [
        "rustdoc",
        "-p",
        "vultus-core",
        "--lib",
        "--",
        "-Z",
        "unstable-options",
        "--output-format",
        "json",
    ];
    println!("$ RUSTC_BOOTSTRAP=1 cargo {}", args.join(" "));

    let output = Command::new("cargo")
        .args(args)
        .current_dir(&ctx.repo_root)
        .env("RUSTC_BOOTSTRAP", "1")
        .output()
        .map_err(|e| format!("falha ao executar `cargo rustdoc` JSON: {e}"))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "`cargo rustdoc` JSON falhou ({}): {}",
            output.status,
            stderr.trim()
        ));
    }

    let json_path = target_dir.join("doc").join("vultus_core.json");
    let raw_json = fs::read_to_string(&json_path).map_err(|e| {
        format!(
            "falha ao ler JSON do rustdoc em {}: {e}",
            json_path.display()
        )
    })?;
    let doc: Value = serde_json::from_str(&raw_json)
        .map_err(|e| format!("JSON inválido do rustdoc {}: {e}", json_path.display()))?;

    let format_version = doc.get("format_version").and_then(Value::as_u64);
    if format_version != Some(EXPECTED_RUSTDOC_FORMAT_VERSION) {
        let found = format_version.map_or_else(|| "<ausente>".to_owned(), |v| v.to_string());
        return Err(format!(
            "toolchain mudou: format_version {found}, esperado {EXPECTED_RUSTDOC_FORMAT_VERSION}; atualize o extrator"
        ));
    }

    let lines = extract_public_api_lines(&doc)?;
    let rendered = render_snapshot(&lines);
    let snapshot_path = ctx.repo_root.join(SNAPSHOT_REL_PATH);

    if ctx.write {
        if let Some(parent) = snapshot_path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("falha ao criar diretório {}: {e}", parent.display()))?;
        }
        fs::write(&snapshot_path, rendered.as_bytes())
            .map_err(|e| format!("falha ao escrever {}: {e}", snapshot_path.display()))?;
        println!("Gerado {} ({} itens)", snapshot_path.display(), lines.len());
        return Ok(());
    }

    let existing = fs::read_to_string(&snapshot_path).map_err(|e| {
        format!("{SNAPSHOT_REL_PATH}: falha ao ler snapshot ({e}); rode `cargo xtask api --write`")
    })?;

    if existing == rendered {
        return Ok(());
    }

    let diff = format_line_diff(&existing, &rendered);
    Err(format!(
        "{SNAPSHOT_REL_PATH}: API pública divergiu do snapshot (rode `cargo xtask api --write` se a mudança for intencional):\n{diff}"
    ))
}

fn render_snapshot(lines: &BTreeSet<String>) -> String {
    let mut out = String::new();
    for line in lines {
        out.push_str(line);
        out.push('\n');
    }
    out
}

fn format_line_diff(expected: &str, actual: &str) -> String {
    let exp_set: BTreeSet<&str> = expected.lines().collect();
    let act_set: BTreeSet<&str> = actual.lines().collect();

    let mut diff_lines = Vec::new();
    for removed in exp_set.difference(&act_set) {
        diff_lines.push(format!("  - {removed}"));
    }
    for added in act_set.difference(&exp_set) {
        diff_lines.push(format!("  + {added}"));
    }
    diff_lines.join("\n")
}

struct Extractor<'a> {
    index: &'a serde_json::Map<String, Value>,
    paths: &'a serde_json::Map<String, Value>,
    lines: BTreeSet<String>,
    visited_modules: BTreeSet<String>,
}

fn extract_public_api_lines(doc: &Value) -> Result<BTreeSet<String>, String> {
    let root_id = doc
        .get("root")
        .and_then(Value::as_u64)
        .ok_or_else(|| "campo `root` ausente no JSON do rustdoc".to_owned())?
        .to_string();

    let index = doc
        .get("index")
        .and_then(Value::as_object)
        .ok_or_else(|| "campo `index` ausente no JSON do rustdoc".to_owned())?;

    let paths = doc
        .get("paths")
        .and_then(Value::as_object)
        .ok_or_else(|| "campo `paths` ausente no JSON do rustdoc".to_owned())?;

    let mut extractor = Extractor {
        index,
        paths,
        lines: BTreeSet::new(),
        visited_modules: BTreeSet::new(),
    };

    extractor.visit_module(&root_id, "vultus_core")?;
    Ok(extractor.lines)
}

impl<'a> Extractor<'a> {
    fn get_item(&self, id: &str) -> Option<&'a Value> {
        self.index.get(id)
    }

    fn visit_module(&mut self, mod_id: &str, mod_path: &str) -> Result<(), String> {
        if !self.visited_modules.insert(mod_id.to_owned()) {
            return Ok(());
        }

        let Some(item) = self.get_item(mod_id) else {
            return Ok(());
        };
        let Some(mod_obj) = item.get("inner").and_then(|v| v.get("module")) else {
            return Ok(());
        };

        let is_crate = mod_obj
            .get("is_crate")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if !is_crate {
            self.lines.insert(format!("pub mod {mod_path}"));
        }

        let Some(items) = mod_obj.get("items").and_then(Value::as_array) else {
            return Ok(());
        };

        for child_val in items {
            let Some(child_id) = id_to_string(child_val) else {
                continue;
            };
            self.visit_item(&child_id, mod_path)?;
        }

        Ok(())
    }

    fn visit_item(&mut self, item_id: &str, parent_path: &str) -> Result<(), String> {
        let Some(item) = self.get_item(item_id) else {
            return Ok(());
        };
        if !is_public_item(item) {
            return Ok(());
        }

        let name = item.get("name").and_then(Value::as_str).unwrap_or("");
        let item_path = if name.is_empty() {
            parent_path.to_owned()
        } else {
            format!("{parent_path}::{name}")
        };
        let non_exhaustive = if has_non_exhaustive(item) {
            " #[non_exhaustive]"
        } else {
            ""
        };

        let Some(inner) = item.get("inner").and_then(Value::as_object) else {
            return Ok(());
        };

        if inner.contains_key("module") {
            return self.visit_module(item_id, &item_path);
        }

        if let Some(st) = inner.get("struct") {
            self.lines
                .insert(format!("pub struct {item_path}{non_exhaustive}"));
            self.extract_struct_fields(&item_path, st);
            if let Some(impls) = st.get("impls").and_then(Value::as_array) {
                self.extract_impls(&item_path, impls);
            }
            return Ok(());
        }

        if let Some(en) = inner.get("enum") {
            self.lines
                .insert(format!("pub enum {item_path}{non_exhaustive}"));
            self.extract_enum_variants(&item_path, en);
            if let Some(impls) = en.get("impls").and_then(Value::as_array) {
                self.extract_impls(&item_path, impls);
            }
            return Ok(());
        }

        if let Some(tr) = inner.get("trait") {
            self.lines
                .insert(format!("pub trait {item_path}{non_exhaustive}"));
            if let Some(tr_items) = tr.get("items").and_then(Value::as_array) {
                for tid_val in tr_items {
                    if let Some(tid) = id_to_string(tid_val)
                        && let Some(sub) = self.get_item(&tid)
                    {
                        self.extract_assoc_item(&item_path, sub, false);
                    }
                }
            }
            return Ok(());
        }

        if let Some(func) = inner.get("function") {
            let sig = self.format_fn_sig(&item_path, func);
            self.lines.insert(format!("pub {sig}"));
            return Ok(());
        }

        if let Some(constant) = inner.get("constant") {
            let ty = constant
                .get("type")
                .map_or_else(|| "_".to_owned(), |t| self.format_type(t));
            self.lines.insert(format!("pub const {item_path}: {ty}"));
            return Ok(());
        }

        if let Some(ta) = inner.get("type_alias") {
            let ty = ta
                .get("type")
                .map_or_else(|| "_".to_owned(), |t| self.format_type(t));
            self.lines.insert(format!("pub type {item_path} = {ty}"));
            return Ok(());
        }

        if let Some(use_item) = inner.get("use")
            && let Some(alias) = use_item.get("name").and_then(Value::as_str)
        {
            let source = use_item
                .get("source")
                .and_then(Value::as_str)
                .unwrap_or("?");
            self.lines
                .insert(format!("pub use {parent_path}::{alias} = {source}"));
        }

        Ok(())
    }

    fn extract_struct_fields(&mut self, struct_path: &str, st: &Value) {
        let Some(kind) = st.get("kind").and_then(Value::as_object) else {
            return;
        };

        if let Some(plain) = kind.get("plain")
            && let Some(fields) = plain.get("fields").and_then(Value::as_array)
        {
            for fid_val in fields {
                let Some(fid) = id_to_string(fid_val) else {
                    continue;
                };
                let Some(field) = self.get_item(&fid) else {
                    continue;
                };
                if !is_public_item(field) {
                    continue;
                }
                let fname = field.get("name").and_then(Value::as_str).unwrap_or("_");
                let fty = field
                    .get("inner")
                    .and_then(|i| i.get("struct_field"))
                    .map_or_else(|| "_".to_owned(), |t| self.format_type(t));
                self.lines
                    .insert(format!("pub field {struct_path}::{fname}: {fty}"));
            }
        } else if let Some(tuple_fields) = kind.get("tuple").and_then(Value::as_array) {
            for (idx, fid_val) in tuple_fields.iter().enumerate() {
                let Some(fid) = id_to_string(fid_val) else {
                    continue;
                };
                let Some(field) = self.get_item(&fid) else {
                    continue;
                };
                if !is_public_item(field) {
                    continue;
                }
                let fty = field
                    .get("inner")
                    .and_then(|i| i.get("struct_field"))
                    .map_or_else(|| "_".to_owned(), |t| self.format_type(t));
                self.lines
                    .insert(format!("pub field {struct_path}::{idx}: {fty}"));
            }
        }
    }

    fn extract_enum_variants(&mut self, enum_path: &str, en: &Value) {
        let Some(variants) = en.get("variants").and_then(Value::as_array) else {
            return;
        };
        for vid_val in variants {
            let Some(vid) = id_to_string(vid_val) else {
                continue;
            };
            let Some(var_item) = self.get_item(&vid) else {
                continue;
            };
            let vname = var_item.get("name").and_then(Value::as_str).unwrap_or("_");
            let Some(var_inner) = var_item.get("inner").and_then(|i| i.get("variant")) else {
                continue;
            };
            let Some(vkind) = var_inner.get("kind") else {
                continue;
            };
            if vkind.as_str() == Some("plain") || vkind.get("plain").is_some() {
                self.lines
                    .insert(format!("pub variant {enum_path}::{vname}"));
            } else if let Some(tuple_ids) = vkind.get("tuple").and_then(Value::as_array) {
                let mut types = Vec::new();
                for fid_val in tuple_ids {
                    if let Some(fid) = id_to_string(fid_val)
                        && let Some(field) = self.get_item(&fid)
                    {
                        let fty = field
                            .get("inner")
                            .and_then(|i| i.get("struct_field"))
                            .map_or_else(|| "_".to_owned(), |t| self.format_type(t));
                        types.push(fty);
                    }
                }
                self.lines.insert(format!(
                    "pub variant {enum_path}::{vname}({})",
                    types.join(", ")
                ));
            } else if let Some(st_kind) = vkind.get("struct")
                && let Some(fields) = st_kind.get("fields").and_then(Value::as_array)
            {
                let mut field_strs = Vec::new();
                for fid_val in fields {
                    if let Some(fid) = id_to_string(fid_val)
                        && let Some(field) = self.get_item(&fid)
                    {
                        let fname = field.get("name").and_then(Value::as_str).unwrap_or("_");
                        let fty = field
                            .get("inner")
                            .and_then(|i| i.get("struct_field"))
                            .map_or_else(|| "_".to_owned(), |t| self.format_type(t));
                        field_strs.push(format!("{fname}: {fty}"));
                    }
                }
                self.lines.insert(format!(
                    "pub variant {enum_path}::{vname} {{ {} }}",
                    field_strs.join(", ")
                ));
            }
        }
    }

    fn extract_impls(&mut self, type_path: &str, impls: &[Value]) {
        for imp_id_val in impls {
            let Some(imp_id) = id_to_string(imp_id_val) else {
                continue;
            };
            let Some(imp_item) = self.get_item(&imp_id) else {
                continue;
            };
            let Some(imp) = imp_item.get("inner").and_then(|i| i.get("impl")) else {
                continue;
            };

            if imp
                .get("is_synthetic")
                .and_then(Value::as_bool)
                .unwrap_or(false)
            {
                continue;
            }
            if imp.get("blanket_impl").is_some_and(|v| !v.is_null()) {
                continue;
            }
            if imp
                .get("is_negative")
                .and_then(Value::as_bool)
                .unwrap_or(false)
            {
                continue;
            }

            if let Some(trait_ref) = imp.get("trait").filter(|v| !v.is_null()) {
                if self.is_compiler_noise_trait(trait_ref) {
                    continue;
                }
                let trait_str = self.format_path(trait_ref);
                self.lines
                    .insert(format!("impl {trait_str} for {type_path}"));
                continue;
            }

            // Inherent impl: emit public methods and associated constants
            if let Some(items) = imp.get("items").and_then(Value::as_array) {
                for sub_id_val in items {
                    if let Some(sub_id) = id_to_string(sub_id_val)
                        && let Some(sub) = self.get_item(&sub_id)
                    {
                        self.extract_assoc_item(type_path, sub, true);
                    }
                }
            }
        }
    }

    fn is_compiler_noise_trait(&self, trait_ref: &Value) -> bool {
        if let Some(id_str) = trait_ref.get("id").and_then(id_to_string)
            && let Some(path_entry) = self.paths.get(&id_str)
            && let Some(segs) = path_entry.get("path").and_then(Value::as_array)
        {
            let joined: Vec<&str> = segs.iter().filter_map(Value::as_str).collect();
            if joined == ["core", "marker", "StructuralPartialEq"]
                || joined == ["core", "marker", "Freeze"]
                || joined == ["core", "marker", "Send"]
                || joined == ["core", "marker", "Sync"]
                || joined == ["core", "marker", "Unpin"]
                || joined == ["core", "marker", "UnsafeUnpin"]
                || joined == ["core", "panic", "unwind_safe", "UnwindSafe"]
                || joined == ["core", "panic", "unwind_safe", "RefUnwindSafe"]
            {
                return true;
            }
        }

        trait_ref.get("path").and_then(Value::as_str) == Some("StructuralPartialEq")
    }

    fn extract_assoc_item(&mut self, owner_path: &str, item: &Value, require_public: bool) {
        if require_public && !is_public_item(item) {
            return;
        }
        let Some(name) = item.get("name").and_then(Value::as_str) else {
            return;
        };
        let full_path = format!("{owner_path}::{name}");
        let Some(inner) = item.get("inner").and_then(Value::as_object) else {
            return;
        };

        if let Some(func) = inner.get("function") {
            let sig = self.format_fn_sig(&full_path, func);
            let prefix = if require_public { "pub " } else { "" };
            self.lines.insert(format!("{prefix}{sig}"));
        } else if let Some(ac) = inner.get("assoc_const") {
            let ty = ac
                .get("type")
                .map_or_else(|| "_".to_owned(), |t| self.format_type(t));
            self.lines.insert(format!("const {full_path}: {ty}"));
        } else if let Some(at) = inner.get("assoc_type") {
            let _ = at;
            self.lines.insert(format!("type {full_path}"));
        }
    }

    fn format_fn_sig(&self, fn_path: &str, func: &Value) -> String {
        let mut quals = Vec::new();
        if let Some(header) = func.get("header") {
            if header
                .get("is_const")
                .and_then(Value::as_bool)
                .unwrap_or(false)
            {
                quals.push("const");
            }
            if header
                .get("is_async")
                .and_then(Value::as_bool)
                .unwrap_or(false)
            {
                quals.push("async");
            }
            if header
                .get("is_unsafe")
                .and_then(Value::as_bool)
                .unwrap_or(false)
            {
                quals.push("unsafe");
            }
        }

        let generics = func.get("generics").map_or_default(format_generics);

        let mut params = Vec::new();
        if let Some(inputs) = func
            .get("sig")
            .and_then(|s| s.get("inputs"))
            .and_then(Value::as_array)
        {
            for pair in inputs {
                let Some(arr) = pair.as_array() else {
                    continue;
                };
                let pname = arr.first().and_then(Value::as_str).unwrap_or("_");
                let pty = arr
                    .get(1)
                    .map_or_else(|| "_".to_owned(), |t| self.format_type(t));
                if pname == "self" {
                    params.push(format_self_param(&pty));
                } else {
                    params.push(format!("{pname}: {pty}"));
                }
            }
        }

        let ret = func
            .get("sig")
            .and_then(|s| s.get("output"))
            .filter(|v| !v.is_null())
            .map_or_else(String::new, |t| format!(" -> {}", self.format_type(t)));

        let qual_prefix = if quals.is_empty() {
            String::new()
        } else {
            format!("{} ", quals.join(" "))
        };

        format!(
            "{qual_prefix}fn {fn_path}{generics}({}){ret}",
            params.join(", ")
        )
    }

    fn format_path(&self, path_obj: &Value) -> String {
        let base = if let Some(id_str) = path_obj.get("id").and_then(id_to_string)
            && let Some(entry) = self.paths.get(&id_str)
            && let Some(segs) = entry.get("path").and_then(Value::as_array)
        {
            let parts: Vec<&str> = segs.iter().filter_map(Value::as_str).collect();
            if parts.is_empty() {
                path_obj
                    .get("path")
                    .and_then(Value::as_str)
                    .unwrap_or("?")
                    .to_owned()
            } else {
                parts.join("::")
            }
        } else {
            path_obj
                .get("path")
                .and_then(Value::as_str)
                .unwrap_or("?")
                .to_owned()
        };

        let args_str = path_obj
            .get("args")
            .filter(|v| !v.is_null())
            .map_or_default(|a| self.format_generic_args(a));

        format!("{base}{args_str}")
    }

    fn format_generic_args(&self, args: &Value) -> String {
        if let Some(ab) = args.get("angle_bracketed") {
            let mut items = Vec::new();
            if let Some(list) = ab.get("args").and_then(Value::as_array) {
                for arg in list {
                    if let Some(lt) = arg.get("lifetime").and_then(Value::as_str) {
                        if lt != "'_" {
                            items.push(lt.to_owned());
                        }
                    } else if let Some(ty) = arg.get("type") {
                        items.push(self.format_type(ty));
                    } else if let Some(ct) = arg.get("const") {
                        let expr = ct.get("expr").and_then(Value::as_str).unwrap_or("_");
                        items.push(expr.to_owned());
                    }
                }
            }
            if items.is_empty() {
                String::new()
            } else {
                format!("<{}>", items.join(", "))
            }
        } else if let Some(paren) = args.get("parenthesized") {
            let inputs = paren
                .get("inputs")
                .and_then(Value::as_array)
                .map_or_default(|arr| {
                    arr.iter()
                        .map(|t| self.format_type(t))
                        .collect::<Vec<_>>()
                        .join(", ")
                });
            let output = paren
                .get("output")
                .filter(|v| !v.is_null())
                .map_or_else(String::new, |t| format!(" -> {}", self.format_type(t)));
            format!("({inputs}){output}")
        } else {
            String::new()
        }
    }

    fn format_type(&self, ty: &Value) -> String {
        if let Some(prim) = ty.get("primitive").and_then(Value::as_str) {
            return prim.to_owned();
        }
        if let Some(gen_name) = ty.get("generic").and_then(Value::as_str) {
            return gen_name.to_owned();
        }
        if let Some(rp) = ty.get("resolved_path") {
            return self.format_path(rp);
        }
        if let Some(br) = ty.get("borrowed_ref") {
            let lt = br
                .get("lifetime")
                .and_then(Value::as_str)
                .filter(|l| *l != "'_")
                .map_or_else(String::new, |l| format!("{l} "));
            let mut_kw = if br
                .get("is_mutable")
                .and_then(Value::as_bool)
                .unwrap_or(false)
            {
                "mut "
            } else {
                ""
            };
            let inner = br
                .get("type")
                .map_or_else(|| "_".to_owned(), |t| self.format_type(t));
            return format!("&{lt}{mut_kw}{inner}");
        }
        if let Some(slice) = ty.get("slice") {
            return format!("[{}]", self.format_type(slice));
        }
        if let Some(arr) = ty.get("array") {
            let inner = arr
                .get("type")
                .map_or_else(|| "_".to_owned(), |t| self.format_type(t));
            let len = arr.get("len").and_then(Value::as_str).unwrap_or("_");
            return format!("[{inner}; {len}]");
        }
        if let Some(tup) = ty.get("tuple").and_then(Value::as_array) {
            let elems: Vec<String> = tup.iter().map(|t| self.format_type(t)).collect();
            return format!("({})", elems.join(", "));
        }
        if let Some(dyn_tr) = ty.get("dyn_trait") {
            let traits = dyn_tr
                .get("traits")
                .and_then(Value::as_array)
                .map_or_default(|arr| {
                    arr.iter()
                        .filter_map(|pt| pt.get("trait"))
                        .map(|tr| self.format_path(tr))
                        .collect::<Vec<_>>()
                        .join(" + ")
                });
            return format!("dyn {traits}");
        }
        if let Some(impl_tr) = ty.get("impl_trait").and_then(Value::as_array) {
            let bounds: Vec<String> = impl_tr
                .iter()
                .filter_map(|b| b.get("trait_bound").and_then(|tb| tb.get("trait")))
                .map(|tr| self.format_path(tr))
                .collect();
            return format!("impl {}", bounds.join(" + "));
        }
        if let Some(qp) = ty.get("qualified_path") {
            let self_ty = qp
                .get("self_type")
                .map_or_else(|| "_".to_owned(), |t| self.format_type(t));
            let name = qp.get("name").and_then(Value::as_str).unwrap_or("_");
            return format!("{self_ty}::{name}");
        }
        "_".to_owned()
    }
}

fn format_generics(generics: &Value) -> String {
    let Some(params) = generics.get("params").and_then(Value::as_array) else {
        return String::new();
    };
    let mut rendered = Vec::new();
    for p in params {
        let name = p.get("name").and_then(Value::as_str).unwrap_or("_");
        if name == "Self" || name.starts_with("impl ") {
            continue;
        }
        let is_synthetic = p
            .get("kind")
            .and_then(|k| k.get("type"))
            .and_then(|t| t.get("is_synthetic"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if is_synthetic {
            continue;
        }
        rendered.push(name.to_owned());
    }
    if rendered.is_empty() {
        String::new()
    } else {
        format!("<{}>", rendered.join(", "))
    }
}

fn format_self_param(pty: &str) -> String {
    match pty {
        "Self" => "self".to_owned(),
        "&Self" => "&self".to_owned(),
        "&mut Self" => "&mut self".to_owned(),
        other => format!("self: {other}"),
    }
}

fn id_to_string(v: &Value) -> Option<String> {
    if let Some(n) = v.as_u64() {
        Some(n.to_string())
    } else {
        v.as_str().map(str::to_owned)
    }
}

fn is_public_item(item: &Value) -> bool {
    item.get("visibility").and_then(Value::as_str) == Some("public")
}

fn has_non_exhaustive(item: &Value) -> bool {
    item.get("attrs")
        .and_then(Value::as_array)
        .is_some_and(|attrs| {
            attrs.iter().any(|a| {
                a.as_str() == Some("non_exhaustive")
                    || a.as_object()
                        .is_some_and(|obj| obj.contains_key("non_exhaustive"))
            })
        })
}

#[cfg(test)]
mod tests {
    use super::{format_line_diff, render_snapshot};
    use std::collections::BTreeSet;

    #[test]
    fn line_diff_lists_removed_and_added_lines() {
        let a = render_snapshot(&BTreeSet::from(["line_a".to_owned(), "line_b".to_owned()]));
        let b = render_snapshot(&BTreeSet::from(["line_b".to_owned(), "line_c".to_owned()]));
        let diff = format_line_diff(&a, &b);
        assert!(diff.contains("- line_a"));
        assert!(diff.contains("+ line_c"));
    }
}
