//! 쿼리에 바인딩하는 타입 있는 값.

use crate::db::Db;
use chrono::{DateTime, Utc};
use sqlx::QueryBuilder;

/// `Model`·쿼리 빌더가 바인딩하는 값. 컬럼 타입에 맞는 타입으로 바인딩해야 DB 가 받아 준다.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum DbValue {
    Null,
    Bool(bool),
    Int(i64),
    UInt(u64),
    Float(f64),
    Text(String),
    DateTime(DateTime<Utc>),
}

impl DbValue {
    /// 값을 바인딩 자리표시자로 붙인다. NULL 은 SQL `NULL` 을 그대로 쓴다.
    pub fn push(self, b: &mut QueryBuilder<Db>) {
        match self {
            Self::Null => b.push("NULL"),
            Self::Bool(v) => b.push_bind(v),
            Self::Int(v) => b.push_bind(v),
            #[cfg(feature = "mysql")]
            Self::UInt(v) => b.push_bind(v),
            // PostgreSQL·SQLite 에는 부호 없는 64비트 정수가 없다
            #[cfg(not(feature = "mysql"))]
            Self::UInt(v) => b.push_bind(i64::try_from(v).unwrap_or(i64::MAX)),
            Self::Float(v) => b.push_bind(v),
            Self::Text(v) => b.push_bind(v),
            #[cfg(not(feature = "sqlite"))]
            Self::DateTime(v) => b.push_bind(v),
            // SQLite 는 시각을 문자열로 비교한다. `CURRENT_TIMESTAMP` 와 같은 형식(공백 구분, 오프셋 없음)으로 맞춘다
            #[cfg(feature = "sqlite")]
            Self::DateTime(v) => b.push_bind(v.naive_utc()),
        };
    }
}

/// 값 타입과 그 참조에 대한 `From` 구현.
macro_rules! from_copy {
    ($variant:ident($target:ty): $($source:ty),+) => {$(
        impl From<$source> for DbValue {
            fn from(v: $source) -> Self {
                Self::$variant(<$target>::from(v))
            }
        }
        impl From<&$source> for DbValue {
            fn from(v: &$source) -> Self {
                Self::from(*v)
            }
        }
    )+};
}

from_copy!(Bool(bool): bool);
from_copy!(Int(i64): i8, i16, i32, i64, u8, u16, u32);
from_copy!(UInt(u64): u64);
from_copy!(Float(f64): f32, f64);
from_copy!(DateTime(DateTime<Utc>): DateTime<Utc>);

impl From<&str> for DbValue {
    fn from(v: &str) -> Self {
        Self::Text(v.to_string())
    }
}

impl From<&&str> for DbValue {
    fn from(v: &&str) -> Self {
        Self::from(*v)
    }
}

impl From<String> for DbValue {
    fn from(v: String) -> Self {
        Self::Text(v)
    }
}

impl From<&String> for DbValue {
    fn from(v: &String) -> Self {
        Self::Text(v.clone())
    }
}

impl<T: Into<DbValue>> From<Option<T>> for DbValue {
    fn from(v: Option<T>) -> Self {
        v.map_or(Self::Null, Into::into)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_that_looks_like_a_number_stays_text() {
        assert_eq!(DbValue::from("007"), DbValue::Text("007".into()));
        assert_eq!(DbValue::from(&String::from("1")), DbValue::Text("1".into()));
    }

    #[test]
    fn integers_bools_and_references_keep_their_type() {
        assert_eq!(DbValue::from(7i32), DbValue::Int(7));
        assert_eq!(DbValue::from(&7i64), DbValue::Int(7));
        assert_eq!(DbValue::from(7u32), DbValue::Int(7));
        assert_eq!(DbValue::from(u64::MAX), DbValue::UInt(u64::MAX));
        assert_eq!(DbValue::from(true), DbValue::Bool(true));
    }

    #[test]
    fn none_becomes_null_not_text() {
        assert_eq!(DbValue::from(None::<&str>), DbValue::Null);
        assert_eq!(DbValue::from(Some(3i64)), DbValue::Int(3));
    }
}
