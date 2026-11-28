//! 글자 읽기(OCR)가 낸 글에서 「거의 같은」 글을 찾는다.
//!
//! 실측(2026-11-29, 한글 웹 화면): 장→정, 헌→현, 액→역, 메→예, 맡→맏, 축→죽 처럼 한 음절에서 자모 하나만 다르게 읽는 일이 잦았다.
//! 똑같은 글자만 찾으면 화면에 있는 글을 「없다」고 하게 된다.
//! 자모 둘이 다른 오독(메→예: 초성·중성)은 여기서 봐 주지 않는다 — 그만큼 넓히면 다른 낱말이 걸린다.

//#region 한글 음절 견주기 — 초성·중성·종성 가운데 하나만 다르면 「가까운」 음절로 본다
fn jamo(c: char) -> Option<(u32, u32, u32)> {
    let n = c as u32;
    if (0xAC00..=0xD7A3).contains(&n) {
        let k = n - 0xAC00;
        Some((k / 588, (k % 588) / 28, k % 28))
    } else {
        None
    }
}

/// 같은 글자인가(0), 자모 하나만 다른 한글 음절인가(1), 다른 글자인가(None)
fn step(a: char, b: char) -> Option<u32> {
    if a == b || a.to_lowercase().eq(b.to_lowercase()) {
        return Some(0);
    }
    match (jamo(a), jamo(b)) {
        (Some(x), Some(y)) => {
            let differ = (x.0 != y.0) as u32 + (x.1 != y.1) as u32 + (x.2 != y.2) as u32;
            (differ == 1).then_some(1)
        }
        _ => None,
    }
}
//#endregion

//#region 찾기
/// `hay` 안에서 `needle` 과 거의 같은 구간을 찾는다: (시작 글자 자리, 글자 수, 다른 음절 수).
/// 다른 음절은 세 음절에 하나꼴까지만 봐 준다(적어도 하나, 그리고 전부가 다르면 안 된다). 한 글자짜리는 똑같아야 한다.
/// 한글이 아닌 글자(영문·숫자·기호)는 대소문자만 무시하고 똑같아야 한다.
pub fn find_from(hay: &[char], needle: &[char], from: usize) -> Option<(usize, usize, u32)> {
    let n = needle.len();
    if n == 0 || hay.len() < n {
        return None;
    }
    let allowed = if n == 1 { 0 } else { ((n as u32) / 3).max(1) };
    let mut i = from;
    while i + n <= hay.len() {
        let mut diffs = 0u32;
        let mut ok = true;
        for k in 0..n {
            match step(hay[i + k], needle[k]) {
                Some(d) => {
                    diffs += d;
                    if diffs > allowed {
                        ok = false;
                        break;
                    }
                }
                None => {
                    ok = false;
                    break;
                }
            }
        }
        if ok && (diffs as usize) < n {
            return Some((i, n, diffs));
        }
        i += 1;
    }
    None
}

/// 띄어쓰기를 빼고 견준다(글자 읽기는 띄어쓰기를 다르게 내기도 한다). 거의 같은 구간이 있으면 다른 음절 수를 낸다
pub fn contains(hay: &str, needle: &str) -> Option<u32> {
    let h: Vec<char> = hay.chars().filter(|c| !c.is_whitespace()).collect();
    let n: Vec<char> = needle.chars().filter(|c| !c.is_whitespace()).collect();
    find_from(&h, &n, 0).map(|(_, _, d)| d)
}
//#endregion

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn measured_misreads_match() {
        for (read, want) in [("현금 > 선교현금", "선교헌금"), ("정현수", "장현수"), ("금역 *", "금액"), ("맏은 이", "맡은 이"), ("10죽도", "축도"), ("정로", "장로")] {
            assert!(contains(read, want).is_some(), "{read} should match {want}");
        }
    }
    #[test]
    fn different_words_do_not_match() {
        for (read, want) in [("주일예배 1부", "수요예배"), ("김민준", "박민준"), ("Park Junho", "Park Jiwoo"), ("십일조", "감사헌금"), ("장", "정"), ("가나", "다라"), ("예모 유지", "메모 유지")] {
            assert!(contains(read, want).is_none(), "{read} must not match {want}");
        }
    }
    #[test]
    fn exact_is_zero() {
        assert_eq!(contains("헌금 > 십일조", "십일조"), Some(0));
        assert_eq!(contains("Sign In", "sign in"), Some(0));
    }
}
