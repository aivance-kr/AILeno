# 유효성 검증 (Validation)

(`crates/aileno/src/validation.rs`)

## 웹 폼

```rust
ctx.validate_or_back(&[
    ("title", "required|min_length[2]|max_length[100]"),
    ("email=이메일", "required|valid_email"),
]).await?;
```

실패하면 이전 페이지로 리다이렉트하며 에러는 플래시(`errors.field`), 이전 입력은 `old('field')`로 복원됩니다. 이름에 `password`, `passwd`, `pwd`, `secret`, `token`이 들어간 필드는 세션에 평문으로 남지 않도록 저장하지 않으므로 `old()`가 비어 있습니다.
`email=이메일`처럼 `=`로 라벨을 붙이면 메시지에 라벨이 쓰입니다(에러 키는 `email` 그대로).

`validate_or_back`은 `unique` 같은 DB 규칙까지 확인하는 비동기 경로입니다.

API에서는 `ctx.validate(&[..])`(동기, `Result<(), HashMap<..>>`)의 에러를 `ctx.api_validation_errors(map)`으로 422 응답합니다. `unique`가 필요하면 `Validator::validate_async(&ctx.post_data, &rules, &ctx.db)`를 쓰세요.

## 내장 규칙

| 규칙 | 설명 |
|------|------|
| `required` | 필수 |
| `min_length[N]` / `max_length[N]` | 길이 |
| `valid_email` / `valid_url` | 형식 |
| `numeric` | 숫자 |
| `matches[field]` | 다른 필드와 일치 |
| `in_list[a,b]` | 허용 목록 |
| `regex_match[pattern]` | 정규식(부분 일치, 앵커 없음) |
| `unique[table.col(,ignore_id)]` | DB 중복 검사 (PK 컬럼은 `id` 고정, 비동기 경로 필요) |

- 규칙은 `|`로 구분하되 `[]` 안의 `|`는 분리하지 않습니다.
- `required`가 아닌 규칙은 빈 입력이면 통과합니다.
- 알 수 없는 규칙·잘못된 인자·잘못된 정규식은 **실패(fail-closed)** 처리됩니다.
- 동기 `validate`에서 `unique`는 항상 실패합니다. `validate_async` / `validate_async_with`를 쓰세요.

## 다국어 메시지

`APP_LOCALE`(`ko` 기본, `en`)로 메시지 언어를 정합니다. `validate_with(.., Locale)`로 호출 단위 지정도 가능합니다.

## 커스텀 규칙

서버 시작 전에 전역 레지스트리에 등록합니다. 메시지의 `{field}`는 필드 라벨로 치환됩니다.

```rust
Validator::register_rule("even", |value, _arg, _all| {
    match value.parse::<i64>() {
        Ok(n) if n % 2 == 0 => Ok(()),
        _ => Err("{field}은(는) 짝수여야 합니다.".to_string()),
    }
});
// ("count", "required|even")
```
