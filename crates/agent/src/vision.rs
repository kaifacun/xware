//! 본 것을 다루는 자리 — OS 가 없다. 장(Frame)을 받아 줄이고, 견주고, 번호를 그리고, JPEG 로 낸다.
use base64::Engine as _;
use xware_proto::{OpError, Rect};

/// 화면의 한 조각. 좌표는 화면 물리 픽셀, 픽셀은 위에서 아래로 BGRA
pub struct Frame {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub bgra: Vec<u8>,
}

/// 손짓 뒤에 화면을 지켜본 결과
pub struct Settled {
    /// 조용한 시간이 찼다. false 면 한도까지 계속 움직였다(영상·애니메이션·깜박이는 커서)
    pub settled: bool,
    pub changed: Vec<Rect>,
    /// 지켜보는 내내 **줄곧** 바뀐 곳(돌아가는 아이콘·영상·반짝이는 단추). `changed` 에서 빼고 따로 낸다
    pub ambient: Vec<Rect>,
    pub frames: u32,
    pub waited_ms: u64,
    /// false 면 지켜보지 못했다(캡처가 안 됐다) — "안 바뀌었다" 와 다르다
    pub measured: bool,
    /// 손짓을 보낸 때부터 빠짐없이 보았는가. GPU 길은 OS 가 그 사이 바뀐 곳을 쌓아 주어 참이고,
    /// GDI 길은 지켜보기 시작한 뒤만 알아 거짓이다 — 그때의 "바뀐 것 없음" 은 "모름" 이다
    pub covers_gesture: bool,
}

//#region 줄곧 움직이는 곳을 가려낸다
/// 화면 어딘가가 쉬지 않고 움직이면(크롬의 반짝이는 단추가 그랬다 — 실측 2026-11-27) "멎었는가" 가 영영 거짓이 되어
/// 손짓마다 한도까지 기다리게 된다. 그래서 칸마다 언제부터 얼마나 바뀌었는지를 **호출을 넘어** 기억하고,
/// 한동안 줄곧 바뀐 칸은 배경 움직임으로 쳐서 멎음 판정에서 뺀다. 빼되 **숨기지 않는다** — `ambient` 로 낸다.
pub struct Motion {
    cells: std::collections::HashMap<(i32, i32), Cell>,
}
struct Cell {
    /// 바뀐 때들(가장 최근 것까지, 많아도 HITS 개)
    hits: std::collections::VecDeque<std::time::Instant>,
    last: std::time::Instant,
}
const HITS: usize = 32;
const CELL: i32 = 64;
/// 배경 움직임 = 손짓 **직전까지** 줄곧 바뀌고 있던 칸: 손짓 전 AMBIENT_WINDOW 안에 AMBIENT_COUNT 번 넘게,
/// AMBIENT_SPAN 넘게 걸쳐 바뀌었고, 마지막으로 바뀐 것이 손짓 전 AMBIENT_RECENT 안이다.
/// ★ 처음에는 「언젠가 여러 번 바뀐 적이 있는 칸」으로 판정했다가 베였다(실측): 앞선 스크롤이 움직인 영역이
///   8초 동안 배경으로 남아, 2.5초 뒤의 다음 스크롤이 실제로 5.9% 굴렀는데도 `screenChanged: false` 로 나갔다.
///   앞선 손짓이 남긴 한바탕의 변화는 손짓 직전에 이미 멎어 있으므로 배경이 아니다
const AMBIENT_WINDOW_MS: u128 = 1500;
const AMBIENT_SPAN_MS: u128 = 450;
const AMBIENT_RECENT_MS: u128 = 450;
const AMBIENT_COUNT: usize = 3;
/// 이만큼 조용했던 칸은 잊는다(움직임이 멎었으면 다시 보통 칸이다)
// 쉬는 동안에는 250ms 마다만 장을 받으므로(눈 스레드) 내력이 성기다 — 짧게 잊으면 반짝임의 칸들이
// 손짓마다 "처음 보는 칸" 이 되어 다시 0.5초씩 기다린다(실측: 5초 간격 손짓에서 471~576ms)
const FORGET_MS: u128 = 8000;

impl Default for Motion {
    fn default() -> Self {
        Motion { cells: std::collections::HashMap::new() }
    }
}

impl Motion {
    fn cells_of(r: &Rect) -> impl Iterator<Item = (i32, i32)> {
        let (x0, y0, x1, y1) = (r.x.div_euclid(CELL), r.y.div_euclid(CELL), (r.x + r.w - 1).div_euclid(CELL), (r.y + r.h - 1).div_euclid(CELL));
        (y0..=y1).flat_map(move |y| (x0..=x1).map(move |x| (x, y)))
    }

    /// 새 장의 바뀐 네모들을 먹인다
    pub fn feed(&mut self, rects: &[Rect], now: std::time::Instant) {
        self.cells.retain(|_, c| now.duration_since(c.last).as_millis() < FORGET_MS);
        for r in rects.iter().filter(|r| r.w > 0 && r.h > 0) {
            for key in Self::cells_of(r) {
                let c = self.cells.entry(key).or_insert(Cell { hits: std::collections::VecDeque::new(), last: now });
                c.last = now;
                if c.hits.back() != Some(&now) {
                    if c.hits.len() == HITS {
                        c.hits.pop_front();
                    }
                    c.hits.push_back(now);
                }
            }
        }
    }

    /// ★ `since`(손짓을 보낸 때) **전부터** 줄곧 움직이던 칸만 배경 움직임이다. 손짓이 일으킨 긴 변화(설치 막대)는
    ///   지켜보는 도중에 배경으로 바뀌지 않는다 — 그러면 아직 움직이는데 "멎었다" 고 답하게 된다
    fn is_ambient(c: &Cell, since: std::time::Instant) -> bool {
        let before: Vec<&std::time::Instant> = c.hits.iter().filter(|t| **t < since && since.duration_since(**t).as_millis() <= AMBIENT_WINDOW_MS).collect();
        match (before.first(), before.last()) {
            (Some(first), Some(last)) => before.len() >= AMBIENT_COUNT && last.duration_since(**first).as_millis() >= AMBIENT_SPAN_MS && since.duration_since(**last).as_millis() <= AMBIENT_RECENT_MS,
            _ => false,
        }
    }

    /// `since` 뒤로 바뀐 칸들을 (참으로 바뀐 곳, 줄곧 움직이는 곳, 참으로 바뀐 마지막 때) 로 가른다
    pub fn split(&self, since: std::time::Instant) -> (Vec<Rect>, Vec<Rect>, Option<std::time::Instant>) {
        let (mut real, mut ambient, mut last_real) = (Vec::new(), Vec::new(), None);
        for (key, c) in &self.cells {
            if c.last < since {
                continue;
            }
            let r = Rect { x: key.0 * CELL, y: key.1 * CELL, w: CELL, h: CELL };
            if Self::is_ambient(c, since) {
                ambient.push(r);
            } else {
                real.push(r);
                last_real = Some(last_real.map_or(c.last, |t: std::time::Instant| t.max(c.last)));
            }
        }
        (merge(real, 0, 64), merge(ambient, 0, 16), last_real)
    }
}
//#endregion

//#region 네모
pub fn bounds(rects: &[Rect]) -> Option<Rect> {
    let first = rects.first()?;
    let (mut x0, mut y0, mut x1, mut y1) = (first.x, first.y, first.x + first.w, first.y + first.h);
    for r in rects {
        x0 = x0.min(r.x);
        y0 = y0.min(r.y);
        x1 = x1.max(r.x + r.w);
        y1 = y1.max(r.y + r.h);
    }
    Some(Rect { x: x0, y: y0, w: x1 - x0, h: y1 - y0 })
}

pub fn clip(r: Rect, to: Rect) -> Option<Rect> {
    let x0 = r.x.max(to.x);
    let y0 = r.y.max(to.y);
    let x1 = (r.x + r.w).min(to.x + to.w);
    let y1 = (r.y + r.h).min(to.y + to.h);
    (x1 > x0 && y1 > y0).then_some(Rect { x: x0, y: y0, w: x1 - x0, h: y1 - y0 })
}

fn touches(a: &Rect, b: &Rect, gap: i32) -> bool {
    a.x - gap < b.x + b.w && b.x - gap < a.x + a.w && a.y - gap < b.y + b.h && b.y - gap < a.y + a.h
}

/// 닿거나 가까운 네모를 합쳐 몇 덩이로 줄인다 — 수백 개의 조각을 그대로 주면 읽는 쪽이 값을 치른다
pub fn merge(mut rects: Vec<Rect>, gap: i32, keep: usize) -> Vec<Rect> {
    rects.retain(|r| r.w > 0 && r.h > 0);
    loop {
        let mut merged = false;
        'outer: for i in 0..rects.len() {
            for j in i + 1..rects.len() {
                if touches(&rects[i], &rects[j], gap) {
                    let b = bounds(&[rects[i], rects[j]]).unwrap();
                    rects[i] = b;
                    rects.swap_remove(j);
                    merged = true;
                    break 'outer;
                }
            }
        }
        if !merged {
            break;
        }
    }
    // 그래도 많으면 큰 것부터 남기고, 나머지는 한 덩이로 묶는다
    rects.sort_by_key(|r| -(r.w as i64 * r.h as i64));
    if rects.len() > keep {
        let rest = bounds(&rects[keep - 1..]).unwrap();
        rects.truncate(keep - 1);
        rects.push(rest);
    }
    rects
}
//#endregion

//#region 두 장을 칸마다 견준다 (GDI 길에서 바뀐 곳을 찾는다)
const TILE: usize = 32;

pub fn diff_tiles(a: &Frame, b: &Frame) -> Vec<Rect> {
    if a.w != b.w || a.h != b.h {
        return vec![Rect { x: b.x, y: b.y, w: b.w, h: b.h }];
    }
    let (w, h) = (a.w as usize, a.h as usize);
    let mut out = Vec::new();
    let mut ty = 0;
    while ty < h {
        let th = TILE.min(h - ty);
        let mut tx = 0;
        while tx < w {
            let tw = TILE.min(w - tx);
            let mut same = true;
            for y in ty..ty + th {
                let s = (y * w + tx) * 4;
                if a.bgra[s..s + tw * 4] != b.bgra[s..s + tw * 4] {
                    same = false;
                    break;
                }
            }
            if !same {
                out.push(Rect { x: a.x + tx as i32, y: a.y + ty as i32, w: tw as i32, h: th as i32 });
            }
            tx += TILE;
        }
        ty += TILE;
    }
    merge(out, 0, 64)
}
//#endregion

//#region 줄이기와 JPEG
/// 넓이 평균으로 줄여 RGB 로 낸다 (가까운 점 뽑기는 작은 글자를 부순다)
pub fn to_rgb(src: &Frame, dw: i32, dh: i32) -> Vec<u8> {
    let (sw, sh) = (src.w as usize, src.h as usize);
    let (dw, dh) = (dw as usize, dh as usize);
    let mut out = vec![0u8; dw * dh * 3];
    if sw == dw && sh == dh {
        for (o, p) in out.chunks_exact_mut(3).zip(src.bgra.chunks_exact(4)) {
            o[0] = p[2];
            o[1] = p[1];
            o[2] = p[0];
        }
        return out;
    }
    for dy in 0..dh {
        let y0 = dy * sh / dh;
        let y1 = (((dy + 1) * sh).div_ceil(dh)).clamp(y0 + 1, sh);
        for dx in 0..dw {
            let x0 = dx * sw / dw;
            let x1 = (((dx + 1) * sw).div_ceil(dw)).clamp(x0 + 1, sw);
            let (mut r, mut g, mut b) = (0u32, 0u32, 0u32);
            for sy in y0..y1 {
                let row = sy * sw * 4;
                for sx in x0..x1 {
                    let p = row + sx * 4;
                    b += src.bgra[p] as u32;
                    g += src.bgra[p + 1] as u32;
                    r += src.bgra[p + 2] as u32;
                }
            }
            let n = ((y1 - y0) * (x1 - x0)) as u32;
            let o = (dy * dw + dx) * 3;
            out[o] = (r / n) as u8;
            out[o + 1] = (g / n) as u8;
            out[o + 2] = (b / n) as u8;
        }
    }
    out
}

pub struct Jpeg {
    pub w: i32,
    pub h: i32,
    pub base64: String,
    pub bytes: usize,
}

pub fn jpeg(frame: &Frame, max_width: i32, quality: u8) -> Result<Jpeg, OpError> {
    let (w, h) = if frame.w > max_width { (max_width, ((frame.h as i64 * max_width as i64) / frame.w as i64).max(1) as i32) } else { (frame.w, frame.h) };
    let rgb = to_rgb(frame, w, h);
    let mut out = Vec::new();
    jpeg_encoder::Encoder::new(&mut out, quality.clamp(20, 95)).encode(&rgb, w as u16, h as u16, jpeg_encoder::ColorType::Rgb).map_err(|e| OpError::new("encode_failed", e.to_string()))?;
    Ok(Jpeg { w, h, bytes: out.len(), base64: base64::engine::general_purpose::STANDARD.encode(&out) })
}
//#endregion

//#region 번호 그리기 — 그림 위의 과녁에 번호표를 단다 (글꼴 없이, 3x5 점 숫자)
const DIGITS: [[u8; 5]; 10] = [
    [0b111, 0b101, 0b101, 0b101, 0b111],
    [0b010, 0b110, 0b010, 0b010, 0b111],
    [0b111, 0b001, 0b111, 0b100, 0b111],
    [0b111, 0b001, 0b111, 0b001, 0b111],
    [0b101, 0b101, 0b111, 0b001, 0b001],
    [0b111, 0b100, 0b111, 0b001, 0b111],
    [0b111, 0b100, 0b111, 0b101, 0b111],
    [0b111, 0b001, 0b010, 0b010, 0b010],
    [0b111, 0b101, 0b111, 0b101, 0b111],
    [0b111, 0b101, 0b111, 0b001, 0b111],
];

fn put(frame: &mut Frame, x: i32, y: i32, bgr: [u8; 3]) {
    if x < 0 || y < 0 || x >= frame.w || y >= frame.h {
        return;
    }
    let p = ((y * frame.w + x) * 4) as usize;
    frame.bgra[p..p + 3].copy_from_slice(&bgr);
}

/// 화면 좌표의 네모에 테두리와 번호표를 그린다. `scale` 은 숫자 한 점의 크기(화면 픽셀)
pub fn mark(frame: &mut Frame, r: Rect, n: usize, scale: i32) {
    const EDGE: [u8; 3] = [255, 0, 255];
    let (x0, y0) = (r.x - frame.x, r.y - frame.y);
    for t in 0..(scale / 2).max(1) {
        for x in x0..x0 + r.w {
            put(frame, x, y0 + t, EDGE);
            put(frame, x, y0 + r.h - 1 - t, EDGE);
        }
        for y in y0..y0 + r.h {
            put(frame, x0 + t, y, EDGE);
            put(frame, x0 + r.w - 1 - t, y, EDGE);
        }
    }
    let text = n.to_string();
    let (tw, th) = (text.len() as i32 * 4 * scale + scale, 7 * scale);
    // 번호표는 네모의 왼쪽 위 **바깥**에 단다(안의 글자를 가리지 않게). 화면 밖이면 안으로 들인다
    let lx = x0.clamp(0, (frame.w - tw).max(0));
    let ly = if y0 - th >= 0 { y0 - th } else { y0 };
    for y in ly..ly + th {
        for x in lx..lx + tw {
            put(frame, x, y, EDGE);
        }
    }
    for (i, ch) in text.bytes().enumerate() {
        let glyph = DIGITS[(ch - b'0') as usize];
        for (gy, bits) in glyph.iter().enumerate() {
            for gx in 0..3 {
                if bits & (0b100 >> gx) != 0 {
                    for sy in 0..scale {
                        for sx in 0..scale {
                            put(frame, lx + scale + (i as i32 * 4 + gx) * scale + sx, ly + scale + gy as i32 * scale + sy, [255, 255, 255]);
                        }
                    }
                }
            }
        }
    }
}
//#endregion

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(w: i32, h: i32, fill: u8) -> Frame {
        Frame { x: 0, y: 0, w, h, bgra: vec![fill; (w * h * 4) as usize] }
    }

    #[test]
    fn same_frames_have_no_diff() {
        assert!(diff_tiles(&frame(100, 70, 9), &frame(100, 70, 9)).is_empty());
    }

    #[test]
    fn one_changed_pixel_is_found_and_bounded() {
        let a = frame(200, 100, 0);
        let mut b = frame(200, 100, 0);
        // (150, 70) 한 점
        b.bgra[((70 * 200 + 150) * 4) as usize] = 255;
        let d = diff_tiles(&a, &b);
        assert_eq!(d.len(), 1);
        let r = d[0];
        assert!(r.x <= 150 && 150 < r.x + r.w && r.y <= 70 && 70 < r.y + r.h, "{r:?}");
        // 한 칸(32)보다 크게 번지지 않는다
        assert!(r.w <= 32 && r.h <= 32);
    }

    #[test]
    fn merge_joins_neighbours_and_caps_the_count() {
        let near = vec![Rect { x: 0, y: 0, w: 10, h: 10 }, Rect { x: 12, y: 0, w: 10, h: 10 }, Rect { x: 500, y: 500, w: 5, h: 5 }];
        let m = merge(near, 4, 8);
        assert_eq!(m.len(), 2);
        assert_eq!((m[0].x, m[0].w), (0, 22));
        let many: Vec<Rect> = (0..20).map(|i| Rect { x: i * 100, y: 0, w: 10, h: 10 }).collect();
        assert_eq!(merge(many, 0, 4).len(), 4);
    }

    #[test]
    fn a_region_that_keeps_changing_becomes_ambient_and_a_one_off_change_does_not() {
        use std::time::{Duration, Instant};
        let mut m = Motion::default();
        let t0 = Instant::now();
        let shimmer = Rect { x: 640, y: 0, w: 60, h: 60 };
        let click_result = Rect { x: 100, y: 500, w: 200, h: 40 };
        let progress_bar = Rect { x: 1000, y: 900, w: 60, h: 20 };
        // 반짝임은 손짓 전부터 돌고 있었다
        for i in 0..10 {
            m.feed(&[shimmer], t0 + Duration::from_millis(i * 60));
        }
        let gesture = t0 + Duration::from_millis(700);
        m.feed(&[click_result], gesture + Duration::from_millis(20));
        // 손짓이 일으킨 막대는 오래 움직여도 배경이 아니다
        for i in 0..12 {
            m.feed(&[shimmer, progress_bar], gesture + Duration::from_millis(40 + i * 60));
        }
        let (real, ambient, last_real) = m.split(gesture);
        assert_eq!(ambient.len(), 1, "only the shimmer is ambient: {ambient:?}");
        assert!(ambient[0].x <= 640 && ambient[0].x + ambient[0].w >= 700);
        assert!(real.iter().any(|r| r.y >= 448 && r.y < 600), "the click result is real: {real:?}");
        assert!(real.iter().any(|r| r.y >= 896), "the progress bar the gesture started stays real: {real:?}");
        // 아직 움직이는 것이 있으므로 "참으로 바뀐 마지막 때" 는 막대의 마지막 때다
        assert_eq!(last_real, Some(gesture + Duration::from_millis(40 + 11 * 60)));
    }

    #[test]
    fn what_an_earlier_gesture_moved_is_not_ambient_for_the_next_one() {
        use std::time::{Duration, Instant};
        let mut m = Motion::default();
        let t0 = Instant::now();
        let document = Rect { x: 0, y: 128, w: 640, h: 640 };
        // 첫 스크롤: 부드럽게 0.6초 동안 움직이고 멎는다
        for i in 0..10 {
            m.feed(&[document], t0 + Duration::from_millis(i * 60));
        }
        // 2.5초 뒤의 둘째 스크롤이 같은 곳을 움직인다
        let second = t0 + Duration::from_millis(3100);
        for i in 0..6 {
            m.feed(&[document], second + Duration::from_millis(30 + i * 60));
        }
        let (real, ambient, _) = m.split(second);
        assert!(ambient.is_empty(), "the document stopped moving long before the second gesture: {ambient:?}");
        assert!(!real.is_empty(), "the second scroll is a real change");
    }

    #[test]
    fn mark_stays_inside_the_frame() {
        let mut f = frame(40, 30, 0);
        mark(&mut f, Rect { x: -5, y: -5, w: 100, h: 100 }, 123, 2);
        mark(&mut f, Rect { x: 35, y: 25, w: 3, h: 3 }, 7, 2);
        assert_eq!(f.bgra.len(), 40 * 30 * 4);
    }
}
