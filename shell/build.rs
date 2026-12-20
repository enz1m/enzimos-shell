//! Builds sandboxed native helpers, embeds discovered locales, and publishes paths to desktop binaries.
use std::{
    collections::{BTreeMap, BTreeSet},
    env,
    fmt::Write as _,
    fs,
    path::{Path, PathBuf},
    process::Command,
};

fn is_valid_bcp47(tag: &str) -> bool {
    let mut parts = tag.split('-');
    let Some(lang) = parts.next() else {
        return false;
    };
    if !(2..=3).contains(&lang.len()) || !lang.bytes().all(|b| b.is_ascii_alphabetic()) {
        return false;
    }
    for sub in parts {
        if !(1..=8).contains(&sub.len()) || !sub.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return false;
        }
    }
    true
}

fn strip_toml_comment(line: &str) -> &str {
    let mut in_quotes = false;
    let mut escaped = false;
    for (idx, ch) in line.char_indices() {
        if in_quotes {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_quotes = false;
            }
        } else if ch == '"' {
            in_quotes = true;
        } else if ch == '#' {
            return line
                .get(..idx)
                .expect("char_indices yields UTF-8 boundaries");
        }
    }
    line
}

type LanguageRegistry = BTreeMap<String, (Option<String>, Option<String>)>;

fn parse_languages_toml(path: &Path) -> (Vec<String>, LanguageRegistry) {
    let mut order = Vec::new();
    let mut map = LanguageRegistry::new();
    let Ok(content) = fs::read_to_string(path) else {
        return (order, map);
    };
    let mut current: Option<String> = None;
    for raw in content.lines() {
        let line = strip_toml_comment(raw).trim();
        if line.is_empty() {
            continue;
        }
        if let Some(rest) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            let tag = rest.trim().trim_matches('"').to_owned();
            if !map.contains_key(&tag) {
                order.push(tag.clone());
                map.insert(tag.clone(), (None, None));
            }
            current = Some(tag);
            continue;
        }
        if let (Some(tag), Some((k, v))) = (current.as_ref(), line.split_once('=')) {
            let key = k.trim();
            let val = v.trim().trim_matches('"').to_owned();
            if let Some(entry) = map.get_mut(tag) {
                match key {
                    "label" => entry.0 = Some(val),
                    "posix" => entry.1 = Some(val),
                    _ => {}
                }
            }
        }
    }
    (order, map)
}

fn native_name_from_ftl(path: &Path) -> Option<String> {
    let content = fs::read_to_string(path).ok()?;
    for line in content.lines() {
        if let Some((_, val)) = line
            .strip_prefix("language-native-name")
            .and_then(|rest| rest.split_once('='))
        {
            let name = val.trim();
            if !name.is_empty() {
                return Some(name.to_owned());
            }
        }
    }
    None
}

fn default_posix_locale(tag: &str) -> String {
    format!("{}.UTF-8", tag.replace('-', "_"))
}

fn generate_embedded_locales() {
    let manifest_dir = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("manifest dir"));
    let locales_dir = manifest_dir.join("src/locales");
    let welcome_dir = locales_dir.join("welcome");
    let registry_path = locales_dir.join("languages.toml");

    println!("cargo:rerun-if-changed=src/locales");
    println!("cargo:rerun-if-changed=src/locales/welcome");
    println!("cargo:rerun-if-changed=src/locales/languages.toml");

    let (registry_order, registry) = parse_languages_toml(&registry_path);

    let mut seen_lower = BTreeSet::new();
    let mut discovered: BTreeMap<String, PathBuf> = BTreeMap::new();
    for entry in fs::read_dir(&locales_dir).expect("read src/locales") {
        let Ok(entry) = entry else { continue };
        let path = entry.path();
        if !path.is_file() || path.extension().and_then(|e| e.to_str()) != Some("ftl") {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        if stem == "en-US" {
            println!("cargo:rerun-if-changed={}", path.display());
            continue;
        }
        if !is_valid_bcp47(stem) {
            println!(
                "cargo:warning=ignoring non-BCP-47 locale filename: {}",
                path.display()
            );
            continue;
        }
        if !seen_lower.insert(stem.to_ascii_lowercase()) {
            println!("cargo:warning=ignoring duplicate locale tag: {stem}");
            continue;
        }
        println!("cargo:rerun-if-changed={}", path.display());
        discovered.insert(stem.to_owned(), path);
    }

    let mut ordered_translations: Vec<(String, PathBuf)> = Vec::new();
    for tag in &registry_order {
        if let Some(path) = discovered.remove(tag) {
            ordered_translations.push((tag.clone(), path));
        }
    }
    ordered_translations.extend(discovered);

    let mut out = String::new();
    writeln!(
        out,
        "pub(crate) const TRANSLATIONS: [(&str, &str, Option<&str>); {}] = [",
        ordered_translations.len()
    )
    .expect("write locale source");
    for (tag, shell_path) in &ordered_translations {
        let shell_str = shell_path.to_str().expect("UTF-8 locale path");
        let welcome_path = welcome_dir.join(format!("{tag}.ftl"));
        let welcome_expr = if welcome_path.is_file() {
            println!("cargo:rerun-if-changed={}", welcome_path.display());
            let welcome_str = welcome_path.to_str().expect("UTF-8 welcome locale path");
            format!("Some(include_str!({welcome_str:?}))")
        } else {
            "None".to_owned()
        };
        writeln!(
            out,
            "    ({tag:?}, include_str!({shell_str:?}), {welcome_expr}),"
        )
        .expect("write locale source");
    }
    out.push_str("];\n\n");

    let total = ordered_translations.len() + 2; // Automatic + en-US + translations
    writeln!(out, "pub(crate) const LANGUAGE_COUNT: usize = {total};")
        .expect("write locale source");

    writeln!(
        out,
        "pub(crate) const LANGUAGE_KEYS: [&str; {total}] = [\n    \"auto\",\n    \"en-US\","
    )
    .expect("write locale source");
    for (tag, _) in &ordered_translations {
        writeln!(out, "    {tag:?},").expect("write locale source");
    }
    out.push_str("];\n\n");

    let en_label = registry
        .get("en-US")
        .and_then(|(l, _)| l.clone())
        .unwrap_or_else(|| "English (United States)".to_owned());
    let en_posix = registry
        .get("en-US")
        .and_then(|(_, p)| p.clone())
        .unwrap_or_else(|| "en_US.UTF-8".to_owned());

    writeln!(
        out,
        "pub(crate) const LANGUAGE_LABELS: [&str; {total}] = [\n    \"\",\n    {en_label:?},"
    )
    .expect("write locale source");
    for (tag, shell_path) in &ordered_translations {
        let label = registry
            .get(tag)
            .and_then(|(l, _)| l.clone())
            .or_else(|| native_name_from_ftl(shell_path))
            .unwrap_or_else(|| tag.clone());
        writeln!(out, "    {label:?},").expect("write locale source");
    }
    out.push_str("];\n\n");

    writeln!(
        out,
        "pub(crate) const LANGUAGE_POSIX: [&str; {total}] = [\n    \"\",\n    {en_posix:?},"
    )
    .expect("write locale source");
    for (tag, _) in &ordered_translations {
        let posix = registry
            .get(tag)
            .and_then(|(_, p)| p.clone())
            .unwrap_or_else(|| default_posix_locale(tag));
        writeln!(out, "    {posix:?},").expect("write locale source");
    }
    out.push_str("];\n");

    let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR"));
    fs::write(out_dir.join("embedded_locales.rs"), out).expect("write embedded_locales.rs");
}

fn main() {
    generate_embedded_locales();
    println!("cargo:rerun-if-changed=../tools/enzimos-plugin-worker.c");
    println!("cargo:rerun-if-changed=../tools/enzimos-password-hash.c");
    println!("cargo:rerun-if-env-changed=CC");
    let linux = env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("linux");
    let native = env::var("HOST").ok() == env::var("TARGET").ok();
    if linux && native {
        let directory = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo output directory"));
        let output = directory.join("enzimos-password-hash");
        let temporary = directory.join("enzimos-password-hash.tmp");
        let status = Command::new(env::var_os("CC").unwrap_or_else(|| "cc".into()))
            .args([
                "-std=c11",
                "-O2",
                "-Wall",
                "-Wextra",
                "-Werror",
                "-D_FORTIFY_SOURCE=3",
                "-fstack-protector-strong",
                "-Wl,-z,relro,-z,now",
                "../tools/enzimos-password-hash.c",
                "-lcrypt",
                "-o",
            ])
            .arg(&temporary)
            .status()
            .expect("Cannot run password helper compiler");
        assert!(status.success(), "Password helper compilation failed");
        std::fs::rename(&temporary, &output).expect("Cannot publish password helper");
        println!("cargo:rustc-env=ENZUI_PASSWORD_HASHER={}", output.display());
    } else {
        println!("cargo:rustc-env=ENZUI_PASSWORD_HASHER=");
    }
    let flags = Command::new("pkg-config")
        .args(["--cflags", "--libs", "libseccomp"])
        .output()
        .ok()
        .filter(|o| o.status.success());
    if !linux || !native || flags.is_none() {
        println!("cargo:rustc-env=ENZUI_PLUGIN_WORKER=");
        println!(
            "cargo:warning=Plugin execution unavailable: native Linux and libseccomp are required"
        );
        return;
    }
    let directory = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo output directory"));
    let output = directory.join("enzimos-plugin-worker");
    let temporary = directory.join("enzimos-plugin-worker.tmp");
    let flags = String::from_utf8(flags.expect("pkg-config succeeded above").stdout)
        .expect("pkg-config flags must be UTF-8");
    let compiler = env::var_os("CC").unwrap_or_else(|| "cc".into());
    let status = Command::new(compiler)
        .args([
            "-std=c11",
            "-O2",
            "-Wall",
            "-Wextra",
            "-Werror",
            "-D_FORTIFY_SOURCE=3",
            "-fstack-protector-strong",
            "-Wl,-z,relro,-z,now",
            "../tools/enzimos-plugin-worker.c",
            "-o",
        ])
        .arg(&temporary)
        .args(flags.split_whitespace())
        .status()
        .expect("Cannot run plugin worker compiler");
    assert!(status.success(), "Plugin worker compilation failed");
    std::fs::rename(&temporary, &output).expect("Cannot publish plugin worker");
    println!("cargo:rustc-env=ENZUI_PLUGIN_WORKER={}", output.display());
}
