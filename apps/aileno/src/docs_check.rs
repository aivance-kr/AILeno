//! 문서 사이트(docs/book)와 실제 코드의 일치를 검증하는 테스트.
//! - `.env.example`의 모든 키가 설정 레퍼런스에 문서화됐는지
//! - SUMMARY.md의 링크가 실제 파일을 가리키는지, 고아 문서가 없는지
//! - README가 문서 사이트를 링크하는지

use std::collections::BTreeSet;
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
