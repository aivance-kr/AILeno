# 캐시

값은 JSON으로 직렬화됩니다. `CACHE_DRIVER=memory|redis`(기본 memory, redis는 `REDIS_URL`).

Redis 드라이버는 `redis` feature 로 빌드해야 합니다. 없이 빌드하고 `CACHE_DRIVER=redis` 로 두면 메모리로 대체하지 않고 서버가 시작되지 않습니다.

```toml
aileno = { version = "0.5", features = ["redis"] }
```

메모리 드라이버는 10,000개 상한을 넘으면 오래된 항목을 퇴출합니다.

```rust
// 조회 + 저장 (TTL 초, 0 = 무기한)
let v: Vec<Post> = ctx.cache.remember("posts:list", 300, || async {
    Ok::<_, AppError>(Post::all(&ctx.db).await?)
}).await?;

ctx.cache.get::<T>("key").await?;
ctx.cache.set("key", &value, 300).await?;
ctx.cache.forget("key").await?;
ctx.cache.incr("counter", 1, 60).await?; // 원자적 카운터, TTL은 키 최초 생성 시에만 적용
```

쓰기(INSERT/UPDATE/DELETE) 때 관련 키를 `forget`으로 무효화하세요. 키 접두사는 `CACHE_PREFIX`(기본 `aileno:`)입니다.

운영에서 rate limit·로그인 잠금·JWT 폐기 목록은 캐시를 쓰므로 `CACHE_DRIVER=redis`를 권장합니다.
