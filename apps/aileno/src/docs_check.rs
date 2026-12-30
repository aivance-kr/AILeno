//! 문서 사이트(docs/book)와 실제 코드의 일치를 검증하는 테스트.
//! - `.env.example`의 모든 키가 설정 레퍼런스에 문서화됐는지
//! - SUMMARY.md의 링크가 실제 파일을 가리키는지, 고아 문서가 없는지
//! - README가 문서 사이트를 링크하는지
//! - 생성기 stub 이 쓰는 crate 가 앱 의존성에 있는지

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

/// 앱 crate 폴더 (`.env.example` 위치)
///
/// 컴파일 시점 경로(`env!`)는 다른 체크아웃에서 만든 캐시 산출물에 박혀 있을 수 있어(CI 러너 공용 target 캐시),
/// cargo 가 테스트 실행 때 주는 런타임 값을 먼저 쓴다.
fn app_dir() -> PathBuf {
    std::env::var_os("CARGO_MANIFEST_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")))
}

/// 워크스페이스 루트 (`docs/`, `README.md` 위치)
fn root() -> PathBuf {
    app_dir().join("../..")
}

fn book_src() -> PathBuf {
    root().join("docs/book/src")
}

fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap_or_else(|e| panic!("{} 읽기 실패: {e}", path.display()))
}

/// `.env.example`에서 `KEY=` 형태(주석 처리된 것 포함)의 키를 모은다.
fn env_example_keys() -> BTreeSet<String> {
    read(&app_dir().join(".env.example"))
        .lines()
        .filter_map(|line| {
            let line = line.trim().trim_start_matches('#').trim();
            let (key, _) = line.split_once('=')?;
            let valid = !key.is_empty()
                && key
                    .chars()
                    .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_');
            valid.then(|| key.to_string())
        })
        .collect()
}

#[test]
fn config_reference_documents_every_env_example_key() {
    let doc = read(&book_src().join("reference/config.md"));
    let missing: Vec<String> = env_example_keys()
        .into_iter()
        .filter(|key| !doc.contains(&format!("`{key}`")))
        .collect();
    assert!(
        missing.is_empty(),
        "reference/config.md에 문서화되지 않은 .env.example 키: {missing:?}"
    );
}

/// SUMMARY.md 안의 `(경로.md)` 링크를 모은다.
fn summary_links() -> Vec<String> {
    read(&book_src().join("SUMMARY.md"))
        .split("](")
        .skip(1)
        .filter_map(|rest| rest.split(')').next())
        .filter(|link| link.ends_with(".md"))
        .map(str::to_string)
        .collect()
}

#[test]
fn summary_links_point_to_existing_files() {
    let links = summary_links();
    assert!(!links.is_empty(), "SUMMARY.md에 링크가 없음");
    for link in links {
        assert!(
            book_src().join(&link).is_file(),
            "깨진 SUMMARY 링크: {link}"
        );
    }
}

fn collect_md(dir: &Path, out: &mut Vec<String>) {
    for entry in fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_md(&path, out);
        } else if path.extension().is_some_and(|e| e == "md") {
            let rel = path.strip_prefix(book_src()).unwrap();
            out.push(rel.to_string_lossy().replace('\\', "/"));
        }
    }
}

#[test]
fn every_book_page_is_listed_in_summary() {
    let linked: BTreeSet<String> = summary_links().into_iter().collect();
    let mut pages = Vec::new();
    collect_md(&book_src(), &mut pages);
    let orphans: Vec<&String> = pages
        .iter()
        .filter(|p| p.as_str() != "SUMMARY.md" && !linked.contains(*p))
        .collect();
    assert!(orphans.is_empty(), "SUMMARY.md에 없는 문서: {orphans:?}");
}

#[test]
fn readme_links_to_docs_site() {
    let readme = read(&root().join("README.md"));
    assert!(
        readme.contains("docs/book"),
        "README.md가 docs/book을 링크하지 않음"
    );
}

/// `[dependencies]` 의 crate 이름(`-` → `_`)과 버전
fn dependency_versions(manifest: &str) -> BTreeMap<String, String> {
    manifest
        .lines()
        .skip_while(|l| l.trim() != "[dependencies]")
        .skip(1)
        .take_while(|l| !l.starts_with('['))
        .filter_map(|l| {
            let (name, spec) = l.split_once('=')?;
            let spec = spec.split_once("version").map_or(spec, |(_, v)| v);
            let version = spec.split('"').nth(1)?;
            Some((name.trim().replace('-', "_"), version.to_string()))
        })
        .collect()
}

/// stub 이 `use` 로 직접 가져오는 외부 crate 이름
fn crates_used_by_stubs() -> BTreeSet<String> {
    fn visit(dir: &Path, out: &mut BTreeSet<String>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                visit(&path, out);
            } else if path.to_string_lossy().ends_with(".rs.stub") {
                for line in read(&path).lines() {
                    if let Some((name, _)) =
                        line.strip_prefix("use ").and_then(|l| l.split_once("::"))
                    {
                        out.insert(name.to_string());
                    }
                }
            }
        }
    }
    let mut used = BTreeSet::new();
    visit(&root().join("crates/aileno/stubs"), &mut used);
    for builtin in ["crate", "std", "super", "self"] {
        used.remove(builtin);
    }
    assert!(used.contains("sqlx"), "stub 을 읽지 못함: {used:?}");
    used
}

/// 프레임워크가 재노출하는 crate 는 생성 코드도 `crate::framework::` 경로로 써야
/// 앱이 버전을 맞춰 의존성에 적을 필요가 없다
#[test]
fn stubs_use_reexported_crates_through_framework() {
    let lib = read(&root().join("crates/aileno/src/lib.rs"));
    let used = crates_used_by_stubs();
    for name in ["argon2", "async_trait", "axum"] {
        assert!(
            lib.lines().any(|l| l == format!("pub use {name};")),
            "lib.rs 가 {name} 을 재노출하지 않음"
        );
        assert!(!used.contains(name), "stub 이 {name} 을 직접 가져옴");
    }
}

/// 재노출하지 않는 crate 는 앱과 README 빈 프로젝트 절차에 프레임워크와 같은 버전으로 있어야 한다
#[test]
fn app_and_readme_have_every_crate_used_by_stubs() {
    let core = dependency_versions(&read(&root().join("crates/aileno/Cargo.toml")));
    let readme = read(&root().join("crates/aileno/README.md"));
    let steps = readme
        .split_once("### 빈 프로젝트에서 직접 설치하기")
        .and_then(|(_, s)| s.split_once("```toml"))
        .and_then(|(_, s)| s.split_once("```"))
        .map(|(toml, _)| toml)
        .expect("README 에 빈 프로젝트 의존성 목록이 없음");
    for (label, manifest) in [
        (
            "apps/aileno/Cargo.toml",
            read(&app_dir().join("Cargo.toml")),
        ),
        ("README 빈 프로젝트 절차", steps.to_string()),
    ] {
        let deps = dependency_versions(&manifest);
        for name in crates_used_by_stubs() {
            assert!(deps.contains_key(&name), "{label} 에 {name} 없음");
            assert_eq!(
                deps.get(&name),
                core.get(&name),
                "{label} 의 {name} 버전이 프레임워크와 다름"
            );
        }
        for name in ["argon2", "async_trait", "axum"] {
            assert!(
                !deps.contains_key(name),
                "{label} 에 재노출된 {name} 이 남아 있음"
            );
        }
    }
}
