//! 글자 읽기(OCR)가 낸 글에서 「거의 같은」 글을 찾는다.
//!
//! 실측(2026-11-29, 한글 웹 화면): 장→정, 헌→현, 액→역, 메→예, 맡→맏, 축→죽 처럼 한 음절에서 자모 하나만 다르게 읽는 일이 잦았다.
//! 똑같은 글자만 찾으면 화면에 있는 글을 「없다」고 하게 된다.
//! 한 음절에서 자모 둘이 다른 오독(메→예: 초성·중성)은 여기서 봐 주지 않는다 — 그만큼 넓히면 다른 낱말이 걸린다.
//!
//! 실측(같은 날, 낱말 273개를 글꼴 크기·색 네 가지로 띄워 읽음): 틀리게 읽은 낱말 42개 가운데 한 음절·자모 하나가 34,
//! 두 음절이 자모 하나씩이 3(선교헌금→설교현금), 한 음절·자모 둘이 5였다. 자모 둘짜리는 짝에 되풀이되는 꼴이 없었다(ㅅ→ㅂ+받침, ㄱ→ㅎ+받침 …).
//! 그래서 넓힌 것은 「네 음절 이상의 낱말에서는 틀린 음절 둘까지」뿐이다.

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
/// 다른 음절은 두세 음절 낱말에서 하나, 네 음절부터 둘, 그 뒤로는 세 음절에 하나꼴까지 봐 준다(전부가 다르면 안 된다). 한 글자짜리는 똑같아야 한다.
/// 한글이 아닌 글자(영문·숫자·기호)는 대소문자만 무시하고 똑같아야 한다.
pub fn find_from(hay: &[char], needle: &[char], from: usize) -> Option<(usize, usize, u32)> {
    let n = needle.len();
    if n == 0 || hay.len() < n {
        return None;
    }
    // 봐 주는 수는 찾는 글의 **한글 음절 수**로 정한다(빈칸·숫자·영문은 세지 않는다 — 「새 성도」는 세 음절이지 네 글자가 아니다)
    let syllables = needle.iter().filter(|c| jamo(**c).is_some()).count() as u32;
    let allowed = match syllables {
        0 | 1 => 0,
        2 | 3 => 1,
        s => (s / 3).max(2),
    };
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
        if ok && (diffs == 0 || diffs < syllables) {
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
    fn two_misreads_in_one_word_match() {
        // 네 음절 이상: 틀린 음절 둘까지(실측: 선교헌금 → 설교현금)
        for (read, want) in [("설교현금", "선교헌금"), ("검사현금 500", "감사헌금"), ("새벽기도희 (MMM)", "새벽기도회")] {
            assert!(contains(read, want).is_some(), "{read} should match {want}");
        }
        // 세 음절은 여전히 하나까지 — 빈칸·숫자가 섞여 글자 수가 늘어도 그렇다
        assert!(contains("정헌수", "장현수").is_none());
        let chars = |s: &str| s.chars().collect::<Vec<char>>();
        assert!(find_from(&chars("세 싱도 등록"), &chars("새 성도"), 0).is_none());
        assert!(find_from(&chars("정르 12"), &chars("장로 12"), 0).is_none());
        assert!(find_from(&chars("정로 12"), &chars("장로 12"), 0).is_some());
        // 한글 한 음절은 느슨하게 보지 않는다
        assert!(find_from(&chars("정 1"), &chars("장 1"), 0).is_none());
    }
    /// 실제로 쓴 명단들(2026-11-29 의 교회 관리 콘솔 작업) 안에서 서로 다른 두 항목이 「거의 같다」로 걸리면 안 된다 —
    /// 느슨하게 넓힌 조건이 엉뚱한 것을 고른 적이 있다(「새 성도로 등록」)
    #[test]
    fn real_lists_do_not_collide() {
        let lists: [&[&str]; 6] = [
            NAMES,
            DEPTS,
            CATS,
            OFFERINGS,
            EVENTS,
            TIMES,
        ];
        let mut collisions: Vec<(String, String)> = Vec::new();
        for list in lists {
            for a in list {
                for b in list {
                    let squeeze = |s: &str| s.chars().filter(|c| !c.is_whitespace()).collect::<String>().to_lowercase();
                    if a == b || squeeze(a).contains(&squeeze(b)) {
                        continue;
                    }
                    if contains(a, b).is_some() {
                        collisions.push((a.to_string(), b.to_string()));
                    }
                }
            }
        }
        println!("{collisions:?}");
        // 자모 하나만 다른 실제 이름 짝은 처음 규칙에서도 걸린다(느슨한 찾기의 본디 한계 — 도구 설명에 적었다). 그 밖의 것이 걸리면 안 된다
        let known = [("한지혜", "한지호"), ("한지호", "한지혜")];
        for (a, b) in &collisions {
            assert!(known.contains(&(a.as_str(), b.as_str())), "{b:?} must not be found in {a:?}");
        }
        // 가족 추가 창에서 잘못 골랐던 것
        for name in NAMES {
            assert!(contains("새 성도로 등록", name).is_none() && contains("+ 새 성도 등록", name).is_none());
        }
    }
    const NAMES: &[&str] = &["강미경", "강민서", "강태현", "권나연", "권예린", "김민준", "김하은", "김하준", "문가은", "문재원", "박서준", "박준호", "박지우", "서준우", "서지훈", "서혜린", "송지안", "송하늘", "신동욱", "신영희", "안소희", "오세훈", "오유진", "윤소영", "윤이준", "윤재석", "이도윤", "이동현", "이서아", "이서연", "임건우", "임상우", "임정숙", "장수아", "장예준", "장현수", "전태윤", "정수빈", "정시우", "정우진", "정유나", "조영훈", "최성민", "최은정", "최현우", "한승우", "한지혜", "한지호", "홍은비", "황민재"];
    const DEPTS: &[&str] = &["관리부", "교육부", "새가족부", "선교부", "예배부", "음악부", "재정부", "청년부"];
    const CATS: &[&str] = &["공과금", "교회학교", "구제", "기타 지출", "복리후생", "사례비", "사무 용품", "시설 관리", "예배 용품", "임대료", "차량 운영", "행사비"];
    const OFFERINGS: &[&str] = &["감사헌금", "건축헌금", "선교헌금", "십일조", "주일헌금", "구제헌금", "절기헌금"];
    const EVENTS: &[&str] = &["12월 당회", "2026년 정기 공동의회", "구역장·목자 모임", "금요 마중물 예배", "말레이시아 한인 교회 청년 연합 집회", "새가족 환영회", "새벽기도회 (MMM)", "선교관 건립 위원회", "성탄 감사예배", "성탄 전야 예배·발표회", "송구영신예배", "수요예배", "시온 찬양대 연습", "신년 특별 새벽기도회", "연말 제직회", "오랑아슬리 선교 (Jentong)", "유초등부 교사 회의", "주일예배 2부", "주차장 사용 불가 (중국학교 행사)", "청년부 예배"];
    const TIMES: &[&str] = &["오전 1:00", "오전 1:30", "오전 2:00", "오전 2:30", "오전 3:00", "오전 3:30", "오전 4:00", "오전 4:30", "오전 5:00", "오전 5:30", "오전 6:00", "오전 6:30", "오전 7:00", "오전 7:30", "오전 8:00", "오전 8:30", "오전 9:00", "오전 9:30", "오전 10:00", "오전 10:30", "오전 11:00", "오전 11:30", "오전 12:00", "오전 12:30", "오후 1:00", "오후 1:30", "오후 2:00", "오후 2:30", "오후 3:00", "오후 3:30", "오후 4:00", "오후 4:30", "오후 5:00", "오후 5:30", "오후 6:00", "오후 6:30", "오후 7:00", "오후 7:30", "오후 8:00", "오후 8:30", "오후 9:00", "오후 9:30", "오후 10:00", "오후 10:30", "오후 11:00", "오후 11:30", "오후 12:00", "오후 12:30"];
    #[test]
    fn exact_is_zero() {
        assert_eq!(contains("헌금 > 십일조", "십일조"), Some(0));
        assert_eq!(contains("Sign In", "sign in"), Some(0));
    }
}
