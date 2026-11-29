//! 글자 읽기(OCR)가 낸 글줄을 다듬는다: 글 옆의 아이콘을 글자로 읽어 이름 앞뒤에 붙인 것을 떼어 낸다.
//!
//! 실측(2026-11-29, Chrome 의 북마크 막대와 웹 콘솔의 메뉴): 폴더 아이콘이 「C Angular」「L Design」「D Utils」로,
//! 점·별 아이콘이 「• 십일조」「* Claude」로, 탭의 닫기 단추가 「… Free x」로 읽혔다. 한 줄에 아이콘이 여럿이면
//! 북마크 여러 개가 「[ Angular C Design D API」 한 줄로 붙었다.
//!
//! 글자만 보고는 「C」가 아이콘인지 낱말인지 알 수 없다. 그래서 **그림**을 함께 본다: 아이콘과 이름 사이의 틈은
//! 같은 줄의 낱말 사이 틈보다 넓다. 글이 짧고(한두 글자·기호) 틈이 넓을 때만 뗀다.
use crate::ocr::Line;
use crate::pixels::Picture;

//#region 그림에서 재는 것 — 글줄 상자 안의 「잉크가 없는 세로줄」
/// 상자 안의 잉크(바탕과 밝기가 다른 점) 지도: (너비, 높이, 점마다 잉크인가)
fn ink_map(p: &Picture, x0: i32, y0: i32, x1: i32, y1: i32) -> (usize, usize, Vec<bool>) {
    let (x0, y0) = (x0.max(0) as usize, y0.max(0) as usize);
    let (x1, y1) = ((x1.max(0) as usize).min(p.w), (y1.max(0) as usize).min(p.h));
    if x1 <= x0 || y1 <= y0 {
        return (0, 0, Vec::new());
    }
    let gray = |x: usize, y: usize| -> i32 {
        let i = (y * p.w + x) * 3;
        (p.rgb[i] as i32 * 30 + p.rgb[i + 1] as i32 * 59 + p.rgb[i + 2] as i32 * 11) / 100
    };
    // 바탕 밝기: 상자 안에서 가장 흔한 밝기(8단계씩 묶어 센다)
    let mut bins = [0u32; 32];
    for y in y0..y1 {
        for x in x0..x1 {
            bins[(gray(x, y) / 8) as usize] += 1;
        }
    }
    let bg = bins.iter().enumerate().max_by_key(|(_, n)| **n).map(|(i, _)| i as i32 * 8 + 4).unwrap_or(255);
    let (w, h) = (x1 - x0, y1 - y0);
    let mut map = Vec::with_capacity(w * h);
    for y in y0..y1 {
        for x in x0..x1 {
            map.push((gray(x, y) - bg).abs() >= 40);
        }
    }
    (w, h, map)
}

/// 세로줄 `from..to` 안에서 잉크가 있는 가로줄들의 높이(맨 위 잉크 줄부터 맨 아래 잉크 줄까지) — 그 낱말의 글자 키
fn ink_height(map: &(usize, usize, Vec<bool>), from: i32, to: i32) -> f64 {
    let (w, h, m) = map;
    let (from, to) = (from.max(0) as usize, (to.max(0) as usize).min(*w));
    let has = |y: usize| (from..to).any(|x| m[y * w + x]);
    let top = (0..*h).find(|&y| has(y));
    let bottom = (0..*h).rev().find(|&y| has(y));
    match (top, bottom) {
        (Some(a), Some(b)) => (b - a + 1) as f64,
        _ => 0.0,
    }
}

/// `from..to`(상자 안의 세로줄 번호) 범위에서 가장 넓은 빈 구간: (시작, 끝) — 끝은 포함하지 않는다
fn widest_blank(ink: &[bool], from: i32, to: i32) -> Option<(usize, usize)> {
    let (from, to) = (from.max(0) as usize, (to.max(0) as usize).min(ink.len()));
    let mut best: Option<(usize, usize)> = None;
    let mut start: Option<usize> = None;
    for x in from..=to {
        let blank = x < to && !ink[x];
        match (blank, start) {
            (true, None) => start = Some(x),
            (false, Some(s)) => {
                if best.map(|(a, b)| x - s > b - a).unwrap_or(true) {
                    best = Some((s, x));
                }
                start = None;
            }
            _ => {}
        }
    }
    best
}
//#endregion

//#region 글에서 보는 것 — 아이콘을 잘못 읽은 것처럼 생긴 낱말인가
/// 늘 꾸밈인 기호들(점·별·화살표·닫기 표시). 이것만으로 된 낱말은 틈을 재지 않고 뗀다
const BULLETS: &str = "•·∙※▪■□●○◦☆★×✕✖✓✔▶►▸▾▼◀〉〈»«§®©™↗→←↑↓";

fn only_bullets(word: &str) -> bool {
    !word.is_empty() && word.chars().all(|c| BULLETS.contains(c))
}

/// 아이콘을 글자로 읽은 것일 수 있는 낱말: 기호만이거나, 글자·숫자 한 자, 또는 두 자인데 기호·숫자가 섞인 것(「I3」「-|」)
pub fn icon_like(word: &str) -> bool {
    let n = word.chars().count();
    let alnum = word.chars().filter(|c| c.is_alphanumeric()).count();
    match n {
        0 => false,
        1 => true,
        2 | 3 => alnum < n || (n == 2 && word.chars().any(|c| c.is_ascii_digit()) && word.chars().any(|c| c.is_alphabetic())),
        _ => alnum == 0,
    }
}
//#endregion

/// 다듬은 글줄 하나: 글, 상자(그림 픽셀: x, y, w, h), 뗀 아이콘 수
pub struct Tidy {
    pub text: String,
    pub rect: (f64, f64, f64, f64),
    pub confidence: f32,
    pub removed: usize,
    /// 남은 낱말들의 상자(그림 픽셀)와 글
    pub words: Vec<((f64, f64, f64, f64), String)>,
}

/// 글줄에서 아이콘 글자를 떼고, 아이콘으로 갈린 줄은 나눈다. `line.words` 가 비어 있으면(낱말 상자를 못 받았으면) 그대로 낸다
pub fn tidy(p: &Picture, line: &Line) -> Vec<Tidy> {
    let whole = || vec![Tidy { text: line.text.clone(), rect: line.rect, confidence: line.confidence, removed: 0, words: line.words.clone() }];
    let words = &line.words;
    if words.len() < 2 {
        // 낱말이 하나뿐이면 뗄 것과 남길 것을 가를 수 없다
        return whole();
    }
    let (lx, ly, lw, lh) = line.rect;
    let x0 = lx.floor() as i32;
    let map = ink_map(p, x0, ly.floor() as i32, (lx + lw).ceil() as i32, (ly + lh).ceil() as i32);
    if map.0 == 0 {
        return whole();
    }
    let ink: Vec<bool> = (0..map.0).map(|x| (0..map.1).any(|y| map.2[y * map.0 + x])).collect();
    // 이웃한 두 낱말 사이의 틈(그림에서 잰 것). Vision 의 낱말 상자는 어림이라 경계 둘레를 넉넉히 본다
    let gap_between = |i: usize| -> Option<(usize, usize)> {
        // 두 낱말의 가운데 사이에서 가장 넓은 빈 구간(옆 낱말 너머의 틈을 잡지 않게)
        let a_mid = words[i].0 .0 + words[i].0 .2 / 2.0;
        let b_mid = words[i + 1].0 .0 + words[i + 1].0 .2 / 2.0;
        widest_blank(&ink, a_mid as i32 - x0, b_mid as i32 - x0)
    };
    let gaps: Vec<Option<(usize, usize)>> = (0..words.len() - 1).map(gap_between).collect();
    let width = |g: &Option<(usize, usize)>| g.map(|(a, b)| (b - a) as f64).unwrap_or(0.0);
    let like: Vec<bool> = words.iter().map(|(_, w)| icon_like(w)).collect();
    let n = words.len();
    // 견줄 기준: 아이콘처럼 생기지 않은 두 낱말 사이의 틈(그 줄의 보통 띄어쓰기)의 가운데 값
    let mut plain: Vec<f64> = (0..gaps.len()).filter(|&i| !like[i] && !like[i + 1]).map(|i| width(&gaps[i])).filter(|g| *g > 0.0).collect();
    plain.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let usual = plain.get(plain.len() / 2).copied();
    //#region 낱말마다: 아이콘인가
    // 실측(화면 세 곳, 13~24px 글꼴): 띄어쓰기 3~8px, 아이콘과 이름 사이 6~19px 로 겹친다. Vision 의 줄 높이는 같은 글꼴에서도 12~24 로 흔들려 기준이 못 된다.
    // 그래서 ① 같은 줄에 보통 띄어쓰기가 있으면 그것의 1.35배 이상일 때, ② 없으면 이름의 글자 키(그림에서 잰 것)의 절반 이상일 때만 아이콘으로 본다.
    //   ②에서 한글 한 음절은 떼지 않는다 — 한글은 글자 키가 커서 띄어쓰기와 가를 수 없고, 「첫」「줄」「새」 같은 진짜 낱말이 많다(실측: 「메모 첫 줄」의 첫·줄을 지웠다)
    let mut icon = vec![false; n];
    for i in 0..n {
        if !like[i] {
            continue;
        }
        let word = &words[i].1;
        if only_bullets(word) {
            icon[i] = true;
            continue;
        }
        // 아이콘은 제 이름 앞에 선다: 이름 쪽 틈을 본다. 줄 끝의 것(닫기 단추·화살표)만 앞 틈을 본다
        let (gap, toward) = if i + 1 < n { (width(&gaps[i]), i + 1) } else { (width(&gaps[i - 1]), i - 1) };
        if gap < 5.0 {
            continue;
        }
        icon[i] = match usual {
            Some(u) => gap >= u * 1.35,
            None => {
                // 이름: 그쪽으로 가장 가까운, 아이콘처럼 생기지 않은 낱말
                let name = if toward > i { (toward..n).find(|&j| !like[j]) } else { (0..=toward).rev().find(|&j| !like[j]) };
                let hangul = word.chars().any(|c| ('가'..='힣').contains(&c));
                match name {
                    Some(j) if !hangul => {
                        let (wx, ww) = (words[j].0 .0, words[j].0 .2);
                        let tall = ink_height(&map, (wx - x0 as f64) as i32, (wx + ww - x0 as f64) as i32);
                        tall > 0.0 && gap >= tall * 0.52
                    }
                    _ => false,
                }
            }
        };
    }
    // 전부 아이콘이라고 나오면 믿지 않는다(짧은 낱말만으로 된 줄: 「9. 13.」「A B」)
    if icon.iter().all(|x| *x) || !icon.iter().any(|x| *x) {
        return whole();
    }
    //#endregion
    //#region 아이콘을 빼고 남은 낱말들을 묶는다. 가운데 아이콘의 앞 틈이 넓으면 거기서 줄을 나눈다
    let mut out: Vec<Tidy> = Vec::new();
    let mut run: Vec<usize> = Vec::new();
    let mut removed = 0usize;
    let flush = |run: &mut Vec<usize>, removed: &mut usize, out: &mut Vec<Tidy>| {
        if run.is_empty() {
            return;
        }
        let (first, last) = (run[0], run[run.len() - 1]);
        // 상자의 왼쪽·오른쪽 끝: 뗀 아이콘과의 틈이 있으면 그 틈의 끝, 없으면 줄의 끝
        let left = if first > 0 { gaps[first - 1].map(|(_, b)| x0 as f64 + b as f64).unwrap_or(words[first].0 .0) } else { lx };
        let right = if last + 1 < n { gaps[last].map(|(a, _)| x0 as f64 + a as f64).unwrap_or(words[last].0 .0 + words[last].0 .2) } else { lx + lw };
        let text = run.iter().map(|&i| words[i].1.as_str()).collect::<Vec<_>>().join(" ");
        out.push(Tidy { text, rect: (left, ly, (right - left).max(1.0), lh), confidence: line.confidence, removed: *removed, words: run.iter().map(|&i| words[i].clone()).collect() });
        run.clear();
        *removed = 0;
    };
    for i in 0..n {
        if icon[i] {
            removed += 1;
            // 가운데 아이콘: 앞 항목과 떨어져 있으면 여기서 끊는다
            if i > 0 && i + 1 < n && !icon[i - 1] && width(&gaps[i - 1]) >= 8.0 && width(&gaps[i - 1]) >= width(&gaps[i]) * 1.2 {
                let carried = removed;
                removed = 0;
                flush(&mut run, &mut removed, &mut out);
                removed = carried;
            }
        } else {
            run.push(i);
        }
    }
    flush(&mut run, &mut removed, &mut out);
    if let (Some(last), true) = (out.last_mut(), removed > 0) {
        last.removed += removed;
    }
    //#endregion
    if out.is_empty() {
        return whole();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icon_like_words() {
        for w in ["C", "•", "※", "1", "I3", "-|", "x", "너", "☆다", "-|×"] {
            assert!(icon_like(w), "{w}");
        }
        for w in ["AI", "Al", "KL", "RM", "교적", "API", "13.", "9."] {
            // 두 글자 낱말·약어는 아이콘으로 보지 않는다. 숫자+점은 날짜·번호다
            assert_eq!(icon_like(w), w == "13." || w == "9.", "{w}");
        }
    }

    /// 흰 바탕에 검은 덩어리들을 그린 그림: (x, 너비) 목록
    fn picture(blocks: &[(usize, usize)], w: usize) -> Picture {
        let h = 16;
        let mut rgb = vec![255u8; w * h * 3];
        for (x, bw) in blocks {
            // 글자처럼 잉크가 상자의 일부만 차지하게 얇게 그린다(바탕은 가장 흔한 밝기로 잡는다)
            for y in 6..9 {
                for xx in *x..x + bw {
                    rgb[(y * w + xx) * 3..(y * w + xx) * 3 + 3].copy_from_slice(&[0, 0, 0]);
                }
            }
        }
        Picture { w, h, rgb }
    }

    fn line(text: &str, boxes: &[(f64, f64)]) -> Line {
        let words: Vec<String> = text.split_whitespace().map(|s| s.to_string()).collect();
        let right = boxes.last().map(|b| b.0 + b.1).unwrap_or(0.0);
        Line { text: text.into(), rect: (boxes[0].0, 0.0, right - boxes[0].0, 16.0), confidence: 1.0, hits: Vec::new(), words: boxes.iter().zip(words).map(|(b, w)| ((b.0, 0.0, b.1, 16.0), w)).collect() }
    }

    #[test]
    fn leading_icon_with_a_wide_gap_is_removed() {
        // 아이콘(16px) + 틈 8px + 낱말 둘(틈 4px)
        let p = picture(&[(4, 16), (28, 40), (72, 40)], 130);
        let out = tidy(&p, &line("C Angular Docs", &[(4.0, 16.0), (27.0, 41.0), (71.0, 42.0)]));
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].text, "Angular Docs");
        assert!(out[0].rect.0 >= 27.0 && out[0].rect.0 <= 29.0, "{:?}", out[0].rect);
    }

    #[test]
    fn a_one_letter_word_with_a_normal_gap_stays() {
        // 「새 성도 등록」: 낱말 사이 틈이 모두 4px
        let p = picture(&[(4, 12), (20, 26), (50, 26)], 100);
        let out = tidy(&p, &line("새 성도 등록", &[(4.0, 12.0), (19.0, 27.0), (49.0, 28.0)]));
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].text, "새 성도 등록");
    }

    #[test]
    fn icons_between_items_split_the_line() {
        // [아이콘 이름] 18px [아이콘 이름] 18px [아이콘 이름]
        let p = picture(&[(2, 14), (22, 50), (90, 14), (110, 44), (172, 14), (192, 24)], 230);
        let out = tidy(&p, &line("[ Angular C Design D API", &[(2.0, 14.0), (22.0, 50.0), (90.0, 14.0), (110.0, 44.0), (172.0, 14.0), (192.0, 24.0)]));
        assert_eq!(out.iter().map(|t| t.text.as_str()).collect::<Vec<_>>(), vec!["Angular", "Design", "API"]);
        assert!(out[1].rect.0 >= 109.0 && out[1].rect.0 + out[1].rect.2 <= 173.0, "{:?}", out[1].rect);
    }

    #[test]
    fn hangul_one_syllable_words_stay_without_a_reference_gap() {
        // 「메모 첫 줄」(실측 틈 5, 8): 견줄 보통 띄어쓰기가 없고 한글 한 음절이다 — 떼지 않는다
        let p = picture(&[(2, 28), (35, 12), (55, 12)], 80);
        let out = tidy(&p, &line("메모 첫 줄", &[(2.0, 28.0), (35.0, 12.0), (55.0, 12.0)]));
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].text, "메모 첫 줄");
    }

    #[test]
    fn bullets_go_without_measuring() {
        let p = picture(&[(2, 4), (10, 40)], 60);
        let out = tidy(&p, &line("• 십일조", &[(2.0, 4.0), (9.0, 42.0)]));
        assert_eq!(out[0].text, "십일조");
    }

    #[test]
    fn short_tokens_only_are_left_alone() {
        let p = picture(&[(2, 10), (30, 14)], 60);
        let out = tidy(&p, &line("9. 13.", &[(2.0, 10.0), (30.0, 14.0)]));
        assert_eq!(out[0].text, "9. 13.");
    }
}
