//! 운영자 배너·팝업 관리 (이슈 #154). 인증은 `/admin` 그룹의 AdminFilter 가 맡는다.

use crate::app::models::banner::Banner;
use crate::app::services::{banner, site, upload};
use crate::framework::core::{AppError, AppResult, Ctx};
use axum::http::StatusCode;

const BASE: &str = "/admin/banners";
const NOT_FOUND: (StatusCode, &str) = (StatusCode::NOT_FOUND, "배너를 찾을 수 없습니다.");

async fn flash(ctx: &Ctx, kind: &str, msg: &str) -> AppResult {
    ctx.session.set_flashdata(kind, msg).await?;
    ctx.redirect(BASE)
}

async fn load(ctx: &Ctx) -> Result<Banner, AppError> {
    let id: i64 = ctx
        .param("id")
        .and_then(|v| v.parse().ok())
        .ok_or(NOT_FOUND)?;
    Ok(banner::find(&ctx.db, id).await?.ok_or(NOT_FOUND)?)
}

fn positions() -> Vec<minijinja::Value> {
    banner::BANNER_POSITIONS
        .iter()
        .map(|(k, l)| minijinja::context! { key => *k, label => *l })
        .collect()
}

/// 저장에 실패해도 입력을 잃지 않도록 입력값을 그대로 담아 폼을 다시 그린다.
fn retry(ctx: &Ctx, id: Option<i64>, error: &str) -> AppResult {
    let get = |k: &str| ctx.post(k).map_or("", |s| s.as_str());
    let mut res = ctx.view(
        "admin/banners/edit.html",
        minijinja::context! {
            id,
            error,
            base => BASE,
            positions => positions(),
            b => minijinja::context! {
                kind => get("kind"),
                title => get("title"),
                content => get("content"),
                link_url => get("link_url"),
                position => get("position"),
                enabled => !get("enabled").is_empty(),
                starts_at => get("starts_at"),
                ends_at => get("ends_at"),
                sort_order => get("sort_order"),
            },
        },
    )?;
    *res.status_mut() = StatusCode::UNPROCESSABLE_ENTITY;
    Ok(res)
}

/// 폼 검증. 통과하면 입력값, 아니면 사용자에게 보일 메시지.
fn parse(ctx: &Ctx) -> Result<banner::Input, String> {
    let get = |k: &str| ctx.post(k).map_or("", |s| s.as_str());
    let kind = banner::validate_kind(get("kind"))?;
    let position = banner::validate_position(&kind, get("position"))?;
    let title = banner::validate_title(get("title"))?;
    let content = banner::validate_content(get("content"))?;
    let link_url = banner::validate_link(get("link_url"))?;
    let starts_at = banner::parse_kst(get("starts_at")).map_err(|m| format!("시작 일시: {m}"))?;
    let ends_at = banner::parse_kst(get("ends_at")).map_err(|m| format!("종료 일시: {m}"))?;
    banner::validate_period(starts_at, ends_at)?;
    let sort_order = get("sort_order").trim().parse::<i32>().unwrap_or(0);
    Ok(banner::Input {
        kind,
        title,
        content,
        link_url,
        position,
        enabled: !get("enabled").is_empty(),
        starts_at,
        ends_at,
        sort_order,
    })
}

/// 새 이미지가 있으면 검증한다.
fn new_image(ctx: &Ctx) -> Result<Option<&crate::framework::upload::UploadedFile>, String> {
    match ctx.file("image").filter(|f| !f.filename.is_empty()) {
        Some(f) => banner::validate_image(f).map(|()| Some(f)),
        None => Ok(None),
    }
}

/// 목록 한 줄: 기간은 한국 시간 문자열로 보여준다.
#[derive(serde::Serialize)]
struct Row {
    #[serde(flatten)]
    b: Banner,
    starts_kst: Option<String>,
    ends_kst: Option<String>,
}

pub async fn index(ctx: Ctx) -> AppResult {
    let items: Vec<Row> = banner::list(&ctx.db)
        .await?
        .into_iter()
        .map(|b| Row {
            starts_kst: b
                .starts_at
                .map(|t| banner::format_kst(Some(t)).replace('T', " ")),
            ends_kst: b
                .ends_at
                .map(|t| banner::format_kst(Some(t)).replace('T', " ")),
            b,
        })
        .collect();
    ctx.view(
        "admin/banners/index.html",
        minijinja::context! { items, base => BASE, max => banner::MAX_BANNERS },
    )
}

pub async fn create_form(ctx: Ctx) -> AppResult {
    ctx.view(
        "admin/banners/edit.html",
        minijinja::context! { base => BASE, positions => positions() },
    )
}

pub async fn store(ctx: Ctx) -> AppResult {
    let input = match parse(&ctx) {
        Ok(v) => v,
        Err(m) => return retry(&ctx, None, &m),
    };
    let file = match new_image(&ctx) {
        Ok(f) => f,
        Err(m) => return retry(&ctx, None, &m),
    };
    let image = match file {
        Some(f) => Some(f.store("uploads/banners").await?),
        None => None,
    };
    match banner::insert(&ctx.db, &input, image.as_deref()).await {
        Ok(_) => {}
        Err(banner::BannerError::TooMany) => {
            if let Some(p) = &image {
                upload::remove_disk(p).await;
            }
            return retry(&ctx, None, "배너·팝업은 최대 50개까지 만들 수 있습니다.");
        }
        Err(banner::BannerError::Db(e)) => return Err(e.into()),
    }
    site::refresh(&ctx.db).await?;
    flash(&ctx, "success", "저장했습니다.").await
}

pub async fn edit_form(ctx: Ctx) -> AppResult {
    let b = load(&ctx).await?;
    ctx.view(
        "admin/banners/edit.html",
        minijinja::context! {
            id => b.id,
            base => BASE,
            positions => positions(),
            b => minijinja::context! {
                kind => b.kind,
                title => b.title,
                content => b.content,
                link_url => b.link_url,
                image_path => b.image_path,
                position => b.position,
                enabled => b.enabled,
                starts_at => banner::format_kst(b.starts_at),
                ends_at => banner::format_kst(b.ends_at),
                sort_order => b.sort_order,
            },
        },
    )
}

pub async fn update(ctx: Ctx) -> AppResult {
    let b = load(&ctx).await?;
    let input = match parse(&ctx) {
        Ok(v) => v,
        Err(m) => return retry(&ctx, Some(b.id), &m),
    };
    let file = match new_image(&ctx) {
        Ok(f) => f,
        Err(m) => return retry(&ctx, Some(b.id), &m),
    };
    let remove = !ctx
        .post("remove_image")
        .map_or("", |s| s.as_str())
        .is_empty();
    let new_path = match file {
        Some(f) => Some(f.store("uploads/banners").await?),
        None => None,
    };
    let change: Option<Option<&str>> = match (&new_path, remove) {
        (Some(p), _) => Some(Some(p.as_str())),
        (None, true) => Some(None),
        (None, false) => None,
    };
    banner::update(&ctx.db, b.id, &input, change).await?;
    if change.is_some() {
        if let Some(old) = b.image_path.as_deref().filter(|p| !p.is_empty()) {
            upload::remove_disk(old).await;
        }
    }
    site::refresh(&ctx.db).await?;
    flash(&ctx, "success", "저장했습니다.").await
}

pub async fn toggle(ctx: Ctx) -> AppResult {
    let b = load(&ctx).await?;
    banner::set_enabled(&ctx.db, b.id, !b.enabled).await?;
    site::refresh(&ctx.db).await?;
    flash(
        &ctx,
        "success",
        if b.enabled {
            "숨겼습니다."
        } else {
            "노출합니다."
        },
    )
    .await
}

pub async fn delete(ctx: Ctx) -> AppResult {
    let b = load(&ctx).await?;
    banner::delete(&ctx.db, b.id).await?;
    if let Some(old) = b.image_path.as_deref().filter(|p| !p.is_empty()) {
        upload::remove_disk(old).await;
    }
    site::refresh(&ctx.db).await?;
    flash(&ctx, "success", "삭제했습니다.").await
}
