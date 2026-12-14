---
paths:
  - "apps/*/views/**"
---

# View Template Rules

> Every `<form method="POST">` must contain `{{ csrf_field() | safe }}`. Keep user-facing text in Korean.

### ③ Built-in MiniJinja template globals (`views/*.html`)
Besides variables passed by the controller, templates can use these helpers.
- `{{ csrf_field() | safe }}` : outputs `<input type="hidden" name="_csrf_token" value="...">`
- `{{ old('field_name', '기본값') }}` : restores the previous input after a validation-failure redirect
- `{{ errors.field_name }}` : validation error message for that field
- `{{ flash.success }}` / `{{ flash.error }}` : one-time flash messages
- `{{ pager.links() | safe }}` : renders previous/next and page-number HTML navigation
- App-registered globals (`aileno::view_globals::set(name, value)`): injected into every `ctx.view` right after `app_name`, so the app can replace `app_name` or add values such as `site`. Framework values (`errors`, `flash`, `csrf_*`, `old`) are never overridden, and data the controller passes wins over a global. Guard globals that may be unset with `{% if name is defined %}` — reading an attribute of an undefined variable is a render error.

---

### ④ Themes (`theme_asset`, AINoto)

- Reference theme CSS/images with `{{ theme_asset("css/style.css") }}`, not a fixed `/public/...` path. With no overlay the base is empty, so it yields `/css/style.css`. For uploaded themes it appends `?v=<rev>` (first 16 chars of the theme hash) so a re-uploaded theme busts browser caches.
- **Admin templates are never themed**: `admin/*` and `layouts/admin.html` always come from the built-in views. A theme that omits a template falls back to the built-in one (partial themes are fine).
- Theme ZIP spec (`services::theme::validate_zip`): top-level `views/` (only `.html`) and `public/` (`css png jpg jpeg gif webp woff woff2 ttf`). Required: `views/layouts/base.html` and `public/css/style.css`. Extensions must be lowercase; hidden names (`.html`), `..`, backslashes, symlinks and case-insensitive duplicates are rejected. Every template must compile in MiniJinja.
- A theme that replaces `views/auth/register.html`, `views/board/show.html` or `views/board/write.html` must put `{% include "_antispam.html" %}` inside the form (honeypot and captcha, #122), or the upload is rejected. `views/_antispam.html` itself cannot be replaced.
- Limits: ZIP 5 MB, 200 entries, 2 MB per file, 10 MB unpacked.
- Site settings (AINoto #153): `layouts/base.html` of a theme can use `app_name` (the operator's site name, else `APP_NAME`) and the `site` global: `site.logo_url`, `site.footer_text`, `site.sns` (`label`, `url`) and `site.menus` (`label`, `url`, `external`). Always guard with `{% if site is defined and site.menus %}` — `site` is missing before the first sync and in isolated renders. A theme that ignores these variables still works but shows no menu, logo or footer text; the built-in themes (`views/themes/*`) show how to render them (external links need `target="_blank" rel="noopener noreferrer"`).
- Banners and popups (AINoto #154): the active ones (enabled, inside their KST period) are in `site.banners` (`top`, `home_top`, `home_bottom`, `popups`; each item has `id`, `title`, `html` (already sanitized, use `| safe`), `image_path`, `link_url`, `external`). A theme `layouts/base.html` shows them with `{% set banner_items = site.banners.top %}{% include "_banner_list.html" %}` above `{% block content %}` and `{% include "_popup.html" %}` before `{% block scripts %}`; a theme that omits them simply shows none. "오늘 하루 보지 않기" is a browser cookie set by `public/js/popup.js` (no server cookie API).

### Example 3: view template (`views/posts/create.html`)
```html
{% extends "layouts/base.html" %}

{% block content %}
<h2>새 글 작성</h2>

{% if flash.error %}
  <div class="alert alert-danger">{{ flash.error }}</div>
{% endif %}

<form action="/posts/store" method="POST" enctype="multipart/form-data">
  {{ csrf_field() | safe }}

  <div>
    <label>제목</label>
    <input type="text" name="title" value="{{ old('title') }}">
    {% if errors.title %}<small class="error">{{ errors.title }}</small>{% endif %}
  </div>

  <div>
    <label>내용</label>
    <textarea name="content">{{ old('content') }}</textarea>
    {% if errors.content %}<small class="error">{{ errors.content }}</small>{% endif %}
  </div>

  <div>
    <label>썸네일 이미지</label>
    <input type="file" name="thumbnail" accept="image/*">
  </div>

  <button type="submit">등록하기</button>
</form>
{% endblock %}
```
