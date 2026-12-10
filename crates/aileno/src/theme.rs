//! 런타임 템플릿 테마 오버레이. 오버레이가 설정되면 템플릿 조회가 오버레이 우선이고,
//! 없으면(기본) 기존 동작과 동일하다. 관리자 템플릿은 오버레이에서 제외한다.

use std::{path::PathBuf, sync::RwLock};

#[derive(Clone, Debug, PartialEq)]
pub struct ThemeOverlay {
    /// 디스크 뷰 디렉터리(우선)
    pub views_dir: Option<PathBuf>,
    /// 내장 뷰 조회 시 이름 앞에 붙는 접두사
    pub embedded_prefix: Option<String>,
    /// `theme_asset()` 이 앞에 붙이는 URL 베이스
    pub asset_base: String,
}

static STATE: RwLock<(u64, Option<ThemeOverlay>)> = RwLock::new((0, None));

/// 오버레이를 교체한다. 값이 바뀔 때만 세대(generation)가 증가한다.
pub fn set_overlay(o: Option<ThemeOverlay>) {
    let mut s = STATE.write().unwrap_or_else(|e| e.into_inner());
    if s.1 != o {
        s.0 += 1;
        s.1 = o;
    }
}

pub fn generation() -> u64 {
    STATE.read().unwrap_or_else(|e| e.into_inner()).0
}

/// 오버레이가 없으면 `""`.
pub fn asset_base() -> String {
    STATE
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .1
        .as_ref()
        .map(|o| o.asset_base.clone())
        .unwrap_or_default()
}

fn excluded(name: &str) -> bool {
    name.starts_with("admin/") || name == "layouts/admin.html"
}

/// 오버레이에서 템플릿 소스를 찾는다. 제외 이름·`..`·없는 파일이면 `None`.
pub fn overlay_source(name: &str) -> Option<String> {
    let name = name.replace('\\', "/");
    if name.starts_with('/') || name.split('/').any(|s| s == "..") {
        return None;
    }
    // "./admin/x.html", "layouts//admin.html" 같은 우회를 막으려고 정규화한 뒤 제외 판정한다
    let name = name
        .split('/')
        .filter(|s| !s.is_empty() && *s != ".")
        .collect::<Vec<_>>()
        .join("/");
    if name.is_empty() || excluded(&name) {
        return None;
    }
    let ov = STATE.read().unwrap_or_else(|e| e.into_inner()).1.clone()?;
    if let Some(dir) = &ov.views_dir {
        if let Ok(s) = std::fs::read_to_string(dir.join(&name)) {
            return Some(s);
        }
    }
    let prefix = ov.embedded_prefix.as_deref()?;
    let file = crate::resources::view(&format!("{prefix}{name}"))?;
    std::str::from_utf8(file.as_ref()).ok().map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 테스트가 패닉해도 전역 오버레이를 비운다.
    struct ResetOverlay;
    impl Drop for ResetOverlay {
        fn drop(&mut self) {
            set_overlay(None);
        }
    }

    #[test]
    fn overlay_lifecycle() {
        let _reset = ResetOverlay;
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("layouts")).unwrap();
        std::fs::write(dir.path().join("layouts/base.html"), "THEME").unwrap();
        std::fs::write(dir.path().join("layouts/admin.html"), "X").unwrap();
        let ov = ThemeOverlay {
            views_dir: Some(dir.path().to_path_buf()),
            embedded_prefix: None,
            asset_base: "/t/x".into(),
        };
        set_overlay(Some(ov.clone()));
        assert_eq!(asset_base(), "/t/x");
        assert_eq!(
            overlay_source("layouts/base.html").as_deref(),
            Some("THEME")
        );
        assert_eq!(overlay_source("layouts/admin.html"), None);
        assert_eq!(overlay_source("admin/x.html"), None);
        assert_eq!(overlay_source("../x"), None);
        assert_eq!(overlay_source("./admin/x.html"), None);
        assert_eq!(overlay_source("layouts/./admin.html"), None);
        assert_eq!(overlay_source("layouts//admin.html"), None);
        assert_eq!(overlay_source("admin//x.html"), None);
        assert_eq!(overlay_source("/layouts/base.html"), None);
        assert_eq!(overlay_source(""), None);
        assert_eq!(
            overlay_source("./layouts//base.html").as_deref(),
            Some("THEME")
        );
        assert_eq!(overlay_source("nope.html"), None);

        let g = generation();
        set_overlay(Some(ov));
        assert_eq!(generation(), g);

        set_overlay(None);
        assert!(generation() > g);
        assert_eq!(overlay_source("layouts/base.html"), None);
        assert_eq!(asset_base(), "");
    }
}
