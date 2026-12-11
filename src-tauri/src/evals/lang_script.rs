//! Script checks the language evals share. Stop-word counts split text on
//! whitespace and cannot read Chinese, so a Chinese answer is told apart by
//! its share of Han characters instead.

/// The share of letters a text must have in Han characters to count as
/// Chinese. Low enough for a Chinese sentence that quotes an English product
/// name or subject; high enough that one quoted Chinese word does not turn an
/// English line Chinese.
pub const CHINESE_MIN_HAN_RATIO: f32 = 0.2;

/// Whether `c` is a CJK unified ideograph (the Han block, its extensions and
/// the compatibility ideographs).
fn is_han(c: char) -> bool {
    matches!(
        u32::from(c),
        0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0x20000..=0x323AF
    )
}

/// The share of `text`'s letters that are Han characters; 0 for a text with no
/// letters. Pure.
pub fn han_ratio(text: &str) -> f32 {
    let (mut letters, mut han) = (0usize, 0usize);
    for c in text.chars().filter(|c| c.is_alphabetic()) {
        letters += 1;
        if is_han(c) {
            han += 1;
        }
    }
    if letters == 0 {
        0.0
    } else {
        han as f32 / letters as f32
    }
}

/// The number of letters in `text`. Pure.
pub fn letter_count(text: &str) -> usize {
    text.chars().filter(|c| c.is_alphabetic()).count()
}

/// Whether `text` reads as Chinese by script. Pure.
pub fn is_chinese(text: &str) -> bool {
    han_ratio(text) >= CHINESE_MIN_HAN_RATIO
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_chinese_sentence_with_an_english_product_name_is_chinese() {
        assert!(is_chinese("请在 EmailOps 中打开这封邮件。"));
    }

    #[test]
    fn an_english_line_quoting_one_chinese_word_is_not() {
        assert!(!is_chinese("Best regards, and thanks for the 发票 reminder"));
    }

    #[test]
    fn text_without_letters_has_no_ratio() {
        assert_eq!(han_ratio("12:30 — 42%"), 0.0);
        assert!(!is_chinese(""));
    }

    #[test]
    fn digits_and_punctuation_do_not_dilute_the_ratio() {
        assert_eq!(han_ratio("周四 15:00，会议室 3。"), 1.0);
        assert_eq!(letter_count("周四 15:00"), 2);
    }
}
