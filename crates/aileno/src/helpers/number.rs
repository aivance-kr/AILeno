//! 숫자 표시 헬퍼.

/// 바이트 수를 사람이 읽는 단위로 바꾼다(CI4 `number_to_size` 대응). 음수는 0 으로 본다.
/// 뷰에서는 `{{ file.size | size_label }}` 필터로 쓴다.
pub fn size_label(bytes: i64) -> String {
    let bytes = bytes.max(0);
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64 / 1024.0;
    let mut unit = "KB";
    for next in ["MB", "GB"] {
        // 소수 첫째 자리로 반올림해 "1024.0 KB" 가 되는 값은 다음 단위로 올린다
        if value < 1023.95 {
            break;
        }
        value /= 1024.0;
        unit = next;
    }
    format!("{value:.1} {unit}")
}

#[cfg(test)]
mod tests {
    use super::size_label;

    #[test]
    fn size_label_picks_the_unit() {
        assert_eq!(size_label(0), "0 B");
        assert_eq!(size_label(1023), "1023 B");
        assert_eq!(size_label(1024), "1.0 KB");
        assert_eq!(size_label(1536), "1.5 KB");
        assert_eq!(size_label(3 * 1024 * 1024), "3.0 MB");
        assert_eq!(size_label(5 * 1024 * 1024 * 1024), "5.0 GB");
        assert_eq!(size_label(2048 * 1024 * 1024 * 1024), "2048.0 GB");
    }

    #[test]
    fn size_label_never_shows_1024_of_a_smaller_unit() {
        assert_eq!(size_label(1024 * 1024 - 1), "1.0 MB");
        assert_eq!(size_label(1024 * 1024 * 1024 - 1), "1.0 GB");
    }

    #[test]
    fn size_label_treats_negative_as_zero() {
        assert_eq!(size_label(-1), "0 B");
        assert_eq!(size_label(i64::MIN), "0 B");
    }
}
