# Changelog

버전 정책: 0.x 동안 breaking 변경은 minor 를 올리고, 호환되는 수정은 patch 를 올린다. 1.0 이후 SemVer 를 따른다.

공개 API 정책: 0.x 동안 모든 `pub mod` 를 유지하되, 사용처가 적은 모듈(`assets`, `cors`, `force_https`, `jwt`, `security_headers`, `session_file`, `session_redis`, `session_store`, `validation`)은 minor 버전에서 breaking 변경(축소·이름 변경)이 있을 수 있다.

## [Unreleased]

## [0.1.1] - 2026-12-19
- crates.io README 보완: 문서 링크, 만든 이유, 코드 예제, 시작 방법, AINoto 실전 예제, 빈 프로젝트 설치 절차, feature 플래그

## [0.1.0] - 2026-12-19
- 최초 버전
- crates.io 게시 준비 (메타데이터, `include` 범위, CHANGELOG)
