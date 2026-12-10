//! `wasm_filter` 테스트용 플러그인. 동작은 요청 헤더 `x-act` 로 고른다.

// 생성된 ABI 함수가 record 필드를 인자로 펼쳐 clippy 상한을 넘는다.
#![allow(clippy::too_many_arguments)]

wit_bindgen::generate!({ path: "wit", world: "http-filter" });

use ainex::plugin::host;
use ainex::plugin::types::Response;

struct Filter;

impl Guest for Filter {
    fn before(req: Request) -> FilterResult {
        let values = |name: &str| -> Vec<&str> {
            req.headers
                .iter()
                .filter(|(n, _)| n == name)
                .map(|(_, v)| v.as_str())
                .collect()
        };
        let user = host::lookup("user");
        // 위젯 호출 규약: 가상 요청 /_widget/<slot> → HTML 조각
        if let Some(slot) = req.path.strip_prefix("/_widget/") {
            return respond(
                200,
                &[("content-type", "text/html")],
                format!("<p>slot={slot}</p><script>alert(1)</script>"),
            );
        }
        match values("x-act").first().copied() {
            // 받은 요청을 그대로 돌려준다
            Some("echo") => respond(
                200,
                &[],
                format!(
                    "{}|{}|{}|{}|{}|{}",
                    req.method,
                    req.host,
                    req.path,
                    req.query.as_deref().unwrap_or("-"),
                    req.client_ip,
                    values("x-user-id").join(",")
                ),
            ),
            Some("deny") => respond(
                401,
                &[("set-cookie", "a=1"), ("set-cookie", "b=2")],
                "denied".into(),
            ),
            Some("bad-status") => respond(99, &[], String::new()),
            Some("bad-response-header") => respond(200, &[("bad name", "v")], String::new()),
            Some("bad-next-header") => FilterResult::Next(vec![("x-a".into(), "v\nv".into())]),
            // 앞 플러그인이 설정한 값 뒤에 자기 값을 붙인다
            Some("chain") => FilterResult::Next(vec![(
                "x-chain".into(),
                values("x-chain").concat() + user.as_deref().unwrap_or(""),
            )]),
            Some("trap") => panic!("의도한 실패"),
            _ => FilterResult::Next(
                user.map(|id| ("x-user-id".to_string(), id))
                    .into_iter()
                    .collect(),
            ),
        }
    }
}

export!(Filter);

fn respond(status: u16, headers: &[(&str, &str)], body: String) -> FilterResult {
    FilterResult::Respond(Response {
        status,
        headers: headers
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect(),
        body: body.into_bytes(),
    })
}
