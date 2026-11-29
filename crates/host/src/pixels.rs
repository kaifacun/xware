//! 이 Mac 에서 화면 그림을 다룬다: 풀기(JPEG·PNG) → 눈으로 보이는 조작 대상 찾기 → 번호 찍기 → JPEG 로 묶기.
//!
//! 게스트 안에 접근성 정보가 없어도(Linux, 직접 그린 앱, 게임, 보안 바탕화면) 그림만으로 「누를 수 있어 보이는 것」의 자리를 낸다.
//! 학습된 모델이 아니라 **윤곽을 따라가는 규칙**이다 — 무엇인지는 모양으로 어림한 것이고, 틀릴 수 있다. 자리는 잰 것이다.
use crate::{Fail, Res};

/// 풀어 놓은 그림. RGB 3바이트씩
pub struct Picture {
    pub w: usize,
    pub h: usize,
    pub rgb: Vec<u8>,
}

/// 그림 픽셀의 네모
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Box4 {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Box4 {
    pub fn area(&self) -> i64 {
        self.w as i64 * self.h as i64
    }
    pub fn center(&self) -> (i32, i32) {
        (self.x + self.w / 2, self.y + self.h / 2)
    }
    pub fn overlap(&self, o: &Box4) -> i64 {
        let x = (self.x + self.w).min(o.x + o.w) - self.x.max(o.x);
        let y = (self.y + self.h).min(o.y + o.h) - self.y.max(o.y);
        if x <= 0 || y <= 0 { 0 } else { x as i64 * y as i64 }
    }
    pub fn contains(&self, o: &Box4) -> bool {
        o.x >= self.x && o.y >= self.y && o.x + o.w <= self.x + self.w && o.y + o.h <= self.y + self.h
    }
}

//#region 풀기와 묶기
pub fn decode(bytes: &[u8]) -> Res<Picture> {
    let fail = |m: String| Fail::new("picture_failed", m);
    if bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
        let mut reader = png::Decoder::new(std::io::Cursor::new(bytes)).read_info().map_err(|e| fail(e.to_string()))?;
        let mut buf = vec![0; reader.output_buffer_size()];
        let info = reader.next_frame(&mut buf).map_err(|e| fail(e.to_string()))?;
        let (w, h) = (info.width as usize, info.height as usize);
        let step = match info.color_type {
            png::ColorType::Rgb => 3,
            png::ColorType::Rgba => 4,
            other => return Err(fail(format!("unsupported PNG colour type {other:?}"))),
        };
        if info.bit_depth != png::BitDepth::Eight {
            return Err(fail("unsupported PNG bit depth".into()));
        }
        let mut rgb = Vec::with_capacity(w * h * 3);
        for px in buf[..w * h * step].chunks_exact(step) {
            rgb.extend_from_slice(&px[..3]);
        }
        return Ok(Picture { w, h, rgb });
    }
    let mut d = jpeg_decoder::Decoder::new(std::io::Cursor::new(bytes));
    let pixels = d.decode().map_err(|e| fail(e.to_string()))?;
    let info = d.info().ok_or_else(|| fail("the JPEG has no header".into()))?;
    let (w, h) = (info.width as usize, info.height as usize);
    let rgb = match info.pixel_format {
        jpeg_decoder::PixelFormat::RGB24 => pixels,
        jpeg_decoder::PixelFormat::L8 => pixels.iter().flat_map(|g| [*g, *g, *g]).collect(),
        other => return Err(fail(format!("unsupported JPEG pixel format {other:?}"))),
    };
    Ok(Picture { w, h, rgb })
}

/// 그림의 한 구역만 잘라 낸다. 구역이 그림 밖으로 나가면 겹치는 부분만 남긴다
pub fn crop(p: &Picture, b: Box4) -> Option<Picture> {
    let (x0, y0) = (b.x.max(0) as usize, b.y.max(0) as usize);
    let (x1, y1) = (((b.x + b.w).max(0) as usize).min(p.w), ((b.y + b.h).max(0) as usize).min(p.h));
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    let mut rgb = Vec::with_capacity((x1 - x0) * (y1 - y0) * 3);
    for y in y0..y1 {
        rgb.extend_from_slice(&p.rgb[(y * p.w + x0) * 3..(y * p.w + x1) * 3]);
    }
    Some(Picture { w: x1 - x0, h: y1 - y0, rgb })
}

/// 그림을 k 배로 키운다(이웃 네 점을 섞는다). 작은 그림의 글자를 읽기 전에 쓴다
pub fn enlarge(p: &Picture, k: usize) -> Picture {
    if k <= 1 || p.w == 0 || p.h == 0 {
        return Picture { w: p.w, h: p.h, rgb: p.rgb.clone() };
    }
    let (w, h) = (p.w * k, p.h * k);
    let mut rgb = vec![0u8; w * h * 3];
    for y in 0..h {
        // 키운 그림의 점 가운데가 원래 그림의 어디인가
        let fy = ((y as f32 + 0.5) / k as f32 - 0.5).clamp(0.0, (p.h - 1) as f32);
        let (y0, ty) = (fy as usize, fy.fract());
        let y1 = (y0 + 1).min(p.h - 1);
        for x in 0..w {
            let fx = ((x as f32 + 0.5) / k as f32 - 0.5).clamp(0.0, (p.w - 1) as f32);
            let (x0, tx) = (fx as usize, fx.fract());
            let x1 = (x0 + 1).min(p.w - 1);
            for c in 0..3 {
                let at = |xx: usize, yy: usize| p.rgb[(yy * p.w + xx) * 3 + c] as f32;
                let top = at(x0, y0) * (1.0 - tx) + at(x1, y0) * tx;
                let bottom = at(x0, y1) * (1.0 - tx) + at(x1, y1) * tx;
                rgb[(y * w + x) * 3 + c] = (top * (1.0 - ty) + bottom * ty).round() as u8;
            }
        }
    }
    Picture { w, h, rgb }
}

//#region 모양 안의 글만 모은 그림 — 색 바탕 칩(알약 모양 배지·단추) 안의 글은 화면째로는 잘 읽히지 않는다
/// 네모마다 그 안을 잘라 「바탕과 다른 정도」만 남기고(바탕이 무슨 색이든 흰 바탕의 검은 글이 된다), 테두리에 닿은 덩어리(칩의 윤곽)를 지우고,
/// 키워서 한 장에 바둑판으로 늘어놓는다. 돌려주는 것: 그 그림과, 네모마다 그림 안에서 차지한 칸(x, y, w, h).
/// 실측(2026-11-29, 금색 칩의 흰 글자 273개): 화면째로 읽으면 2개, 이렇게 모아 읽으면 185칸 가운데 100개 넘게 읽혔다
pub fn gather_for_reading(p: &Picture, boxes: &[Box4]) -> Option<(Picture, Vec<Box4>)> {
    let mut cells: Vec<(usize, usize, Vec<u8>)> = Vec::new();
    for b in boxes {
        // 테두리 한 줄은 뺀다
        let Some(c) = crop(p, Box4 { x: b.x + 1, y: b.y + 1, w: b.w - 2, h: b.h - 2 }) else {
            cells.push((0, 0, Vec::new()));
            continue;
        };
        let gray: Vec<i32> = c.rgb.chunks_exact(3).map(|v| (v[0] as i32 * 30 + v[1] as i32 * 59 + v[2] as i32 * 11) / 100).collect();
        let mut bins = [0u32; 32];
        for g in &gray {
            bins[(*g / 8) as usize] += 1;
        }
        let bg = bins.iter().enumerate().max_by_key(|(_, n)| **n).map(|(i, _)| i as i32 * 8 + 4).unwrap_or(255);
        let far = gray.iter().map(|g| (g - bg).abs()).max().unwrap_or(0).max(1);
        // 0 = 바탕, 255 = 바탕과 가장 다른 점
        let mut ink: Vec<u8> = gray.iter().map(|g| ((g - bg).abs() * 255 / far) as u8).collect();
        //#region 가장자리에 닿은 잉크 덩어리를 지운다(칩의 둥근 윤곽·바깥 바탕)
        let (w, h) = (c.w, c.h);
        let mut stack: Vec<usize> = Vec::new();
        for x in 0..w {
            stack.push(x);
            stack.push((h - 1) * w + x);
        }
        for y in 0..h {
            stack.push(y * w);
            stack.push(y * w + w - 1);
        }
        while let Some(i) = stack.pop() {
            if ink[i] < 100 {
                continue;
            }
            ink[i] = 0;
            let (x, y) = (i % w, i / w);
            if x > 0 {
                stack.push(i - 1);
            }
            if x + 1 < w {
                stack.push(i + 1);
            }
            if y > 0 {
                stack.push(i - w);
            }
            if y + 1 < h {
                stack.push(i + w);
            }
        }
        //#endregion
        // 작은 글자는 더 키운다
        let k = if h < 26 { 3 } else { 2 };
        let big = enlarge(&Picture { w, h, rgb: ink.iter().flat_map(|v| [255 - *v, 255 - *v, 255 - *v]).collect() }, k);
        cells.push((big.w, big.h, big.rgb));
    }
    let (cw, ch) = (cells.iter().map(|c| c.0).max()? + 40, cells.iter().map(|c| c.1).max()? + 18);
    if cw <= 40 {
        return None;
    }
    // 가로세로가 비슷한 그림이 되게 칸 수를 고른다(길쭉한 그림은 잘 읽히지 않았다)
    let n = cells.len();
    let cols = (((n * ch) as f64 / cw as f64).sqrt().round() as usize).clamp(1, n);
    let rows = n.div_ceil(cols);
    let (w, h) = (cols * cw + 20, rows * ch + 20);
    let mut rgb = vec![255u8; w * h * 3];
    let mut places = Vec::with_capacity(n);
    for (i, (bw, bh, data)) in cells.iter().enumerate() {
        let (x0, y0) = (20 + (i % cols) * cw, 10 + (i / cols) * ch);
        for y in 0..*bh {
            let (from, to) = (y * bw * 3, ((y0 + y) * w + x0) * 3);
            rgb[to..to + bw * 3].copy_from_slice(&data[from..from + bw * 3]);
        }
        places.push(Box4 { x: x0 as i32 - 20, y: y0 as i32 - 9, w: cw as i32, h: ch as i32 });
    }
    Some((Picture { w, h, rgb }, places))
}
//#endregion

pub fn encode_jpeg(p: &Picture, quality: u8) -> Res<Vec<u8>> {
    let mut out = Vec::new();
    jpeg_encoder::Encoder::new(&mut out, quality).encode(&p.rgb, p.w as u16, p.h as u16, jpeg_encoder::ColorType::Rgb).map_err(|e| Fail::new("picture_failed", e.to_string()))?;
    Ok(out)
}
//#endregion

//#region 덩어리 안의 테두리 네모 — 압축 잡티나 붙어 있는 라벨 글 때문에 덩어리가 실제 테두리보다 커진 것을 바로잡는다
/// 덩어리의 점들에서 「거의 꽉 찬 가로줄 둘 + 거의 꽉 찬 세로줄 둘」을 찾아 그 네모를 낸다. 없으면 None.
/// (실측: JPEG 로 온 화면에서 빈 입력 칸의 덩어리가 위아래로 몇 픽셀씩 번져, 테두리를 따라 윤곽이 없다고 재어져 다 빠졌다)
fn framed(members: &[usize], w: usize, whole: Box4) -> Option<Box4> {
    if whole.w < 40 || whole.h < 14 || whole.h > 140 {
        return None;
    }
    let (bw, bh) = (whole.w as usize, whole.h as usize);
    let mut rows = vec![0u32; bh];
    for &i in members {
        rows[i / w - whole.y as usize] += 1;
    }
    let need = (bw as f32 * 0.6) as u32;
    let bottom = rows.iter().rposition(|&c| c >= need)?;
    // 아래 테두리에서 위로 올라가며 처음 만나는 꽉 찬 줄이 위 테두리다(그 위의 꽉 찬 줄은 붙어 있는 라벨 글줄일 수 있다)
    let mut top = None;
    let mut y = bottom.checked_sub(4)?;
    loop {
        if rows[y] >= need {
            top = Some(y);
            break;
        }
        if y == 0 {
            break;
        }
        y -= 1;
    }
    let top = top?;
    if bottom < top + 12 {
        return None;
    }
    let mut cols = vec![0u32; bw];
    for &i in members {
        let y = i / w - whole.y as usize;
        if y >= top && y <= bottom {
            cols[i % w - whole.x as usize] += 1;
        }
    }
    let need = ((bottom - top + 1) as f32 * 0.6) as u32;
    let left = cols.iter().position(|&c| c >= need)?;
    let right = cols.iter().rposition(|&c| c >= need)?;
    if right < left + 30 {
        return None;
    }
    let found = Box4 { x: whole.x + left as i32, y: whole.y + top as i32, w: (right - left + 1) as i32, h: (bottom - top + 1) as i32 };
    (found != whole).then_some(found)
}
//#endregion

//#region 눈으로 보이는 대상 찾기 — 윤곽(밝기가 바뀌는 자리)을 이어 덩어리로 묶고, 덩어리의 네모를 모양으로 가른다
#[derive(Clone, Debug)]
pub struct Found {
    pub rect: Box4,
    /// 모양으로 어림한 종류: input · button · checkbox · icon · box
    pub kind: &'static str,
    /// 0~1. 윤곽이 네모를 얼마나 또렷이 두르는가 등으로 낸 어림값
    pub score: f32,
}

/// `texts`: 이미 글자로 읽힌 줄의 네모들 — 글자 덩어리를 대상으로 세지 않으려는 것
pub fn detect(p: &Picture, texts: &[Box4]) -> Vec<Found> {
    let (w, h) = (p.w, p.h);
    if w < 16 || h < 16 {
        return Vec::new();
    }
    // 밝기
    let gray: Vec<i16> = p.rgb.chunks_exact(3).map(|c| ((c[0] as u32 * 30 + c[1] as u32 * 59 + c[2] as u32 * 11) / 100) as i16).collect();
    // 윤곽: 이웃과의 밝기 차. 옅은 테두리(요즘 UI 의 회색 한 단계)도 잡도록 문턱을 낮게 둔다
    const EDGE: i16 = 9;
    let mut edge = vec![false; w * h];
    for y in 1..h - 1 {
        for x in 1..w - 1 {
            let i = y * w + x;
            let d = (gray[i + 1] - gray[i - 1]).abs().max((gray[i + w] - gray[i - w]).abs());
            edge[i] = d >= EDGE;
        }
    }
    // 윤곽 덩어리(8방향으로 이어진 것)를 묶는다
    let mut seen = vec![false; w * h];
    let mut boxes: Vec<(Box4, usize)> = Vec::new();
    let mut stack: Vec<usize> = Vec::new();
    let mut members: Vec<usize> = Vec::new();
    for start in 0..w * h {
        if !edge[start] || seen[start] {
            continue;
        }
        seen[start] = true;
        stack.push(start);
        let (mut x0, mut y0, mut x1, mut y1, mut n) = (w, h, 0usize, 0usize, 0usize);
        members.clear();
        while let Some(i) = stack.pop() {
            let (x, y) = (i % w, i / w);
            members.push(i);
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x);
            y1 = y1.max(y);
            n += 1;
            for dy in -1i32..=1 {
                for dx in -1i32..=1 {
                    let (nx, ny) = (x as i32 + dx, y as i32 + dy);
                    if nx < 0 || ny < 0 || nx >= w as i32 || ny >= h as i32 {
                        continue;
                    }
                    let j = ny as usize * w + nx as usize;
                    if edge[j] && !seen[j] {
                        seen[j] = true;
                        stack.push(j);
                    }
                }
            }
        }
        let whole = Box4 { x: x0 as i32, y: y0 as i32, w: (x1 - x0 + 1) as i32, h: (y1 - y0 + 1) as i32 };
        boxes.push((framed(&members, w, whole).unwrap_or(whole), n));
    }
    // 네모의 테두리를 따라 윤곽이 얼마나 있는가(0~1) — 테두리 있는 버튼·입력칸을 그림·글자 덩어리와 가른다
    let ring = |b: &Box4| -> f32 {
        let (mut on, mut all) = (0u32, 0u32);
        let near = |x: i32, y: i32| -> bool {
            for dy in -1..=1 {
                for dx in -1..=1 {
                    let (nx, ny) = (x + dx, y + dy);
                    if nx >= 0 && ny >= 0 && (nx as usize) < w && (ny as usize) < h && edge[ny as usize * w + nx as usize] {
                        return true;
                    }
                }
            }
            false
        };
        for x in b.x..b.x + b.w {
            all += 2;
            on += near(x, b.y) as u32 + near(x, b.y + b.h - 1) as u32;
        }
        for y in b.y..b.y + b.h {
            all += 2;
            on += near(b.x, y) as u32 + near(b.x + b.w - 1, y) as u32;
        }
        on as f32 / all.max(1) as f32
    };
    // 네모 안쪽에 윤곽이 얼마나 차 있는가(0~1) — 빈 입력칸은 낮고, 아이콘·그림은 높다
    let fill = |b: &Box4| -> f32 {
        let inner = Box4 { x: b.x + 3, y: b.y + 3, w: b.w - 6, h: b.h - 6 };
        if inner.w <= 0 || inner.h <= 0 {
            return 1.0;
        }
        let mut on = 0u32;
        for y in inner.y..inner.y + inner.h {
            for x in inner.x..inner.x + inner.w {
                on += edge[y as usize * w + x as usize] as u32;
            }
        }
        on as f32 / inner.area().max(1) as f32
    };
    // 그림처럼 안이 복잡한 큰 덩어리(사진·삽화): 그 안의 조각들은 아이콘이 아니다
    //   (글이 든 넓은 영역은 그림이 아니다 — 실측: 문턱이 낮아 웹 페이지 전체가 「그림」으로 잡혀 안의 대상이 다 빠졌다)
    let busy: Vec<Box4> = boxes.iter().map(|(b, _)| *b).filter(|b| (80..=520).contains(&b.w) && (80..=520).contains(&b.h) && fill(b) >= 0.12 && texts.iter().filter(|t| b.overlap(t) as f32 >= t.area() as f32 * 0.6).count() < 2).collect();
    let all: Vec<Box4> = boxes.iter().map(|(b, _)| *b).filter(|b| b.w >= 3 && b.h >= 3).collect();
    // 같은 줄에서 가장 가까운 이웃 덩어리까지의 가로 틈 — 글자는 이웃과 붙어 있고, 글 옆의 동그라미·네모(라디오·체크박스)는 떨어져 있다
    let lonely = |b: &Box4| -> bool {
        let need = (b.h as f32 * 0.35).max(4.0) as i32;
        !all.iter().any(|o| {
            if o == b || o.contains(b) || b.contains(o) {
                return false;
            }
            let rows = (b.y + b.h).min(o.y + o.h) - b.y.max(o.y);
            if rows < b.h / 2 {
                return false;
            }
            let gap = if o.x >= b.x + b.w { o.x - (b.x + b.w) } else if b.x >= o.x + o.w { b.x - (o.x + o.w) } else { 0 };
            gap < need
        })
    };
    // 안의 글이 왼쪽 끝에 붙어 있고 오른쪽이 넉넉히 비었는가 — 입력 칸의 안내 문구·입력값은 왼쪽에 붙고, 버튼의 글은 가운데에 온다
    let left_text = |b: &Box4| -> bool {
        let inside: Vec<&Box4> = texts.iter().filter(|t| b.overlap(t) as f32 >= t.area() as f32 * 0.6).collect();
        let (Some(x0), Some(x1)) = (inside.iter().map(|t| t.x).min(), inside.iter().map(|t| t.x + t.w).max()) else { return false };
        let (left, right) = (x0 - b.x, b.x + b.w - x1);
        left <= 20 && right >= 40 && right >= left * 3
    };
    let mut out: Vec<Found> = Vec::new();
    for (b, n) in boxes {
        // 너무 작거나(먼지·글자 조각) 화면의 큰 틀(창·패널)은 대상이 아니다
        if b.w < 10 || b.h < 10 || n < 24 {
            continue;
        }
        if b.w as usize > w * 7 / 10 || b.h as usize > h / 2 || (b.w > 700 && b.h > 200) {
            continue;
        }
        let ratio = b.w as f32 / b.h as f32;
        // 글자로 읽힌 줄과 거의 겹치는 덩어리는 글자다. 다만 글 옆에 **떨어져 선** 반듯한 동그라미·네모는 글자 읽기가 O 나 ㅁ 로 읽었을 뿐이다
        //   (실측: 라디오 버튼이 「O 작음」 줄에 묻혀 빠졌다) — 그런 것은 남긴다
        let texty = texts.iter().any(|t| b.overlap(t) as f32 >= b.area() as f32 * 0.6 && b.h <= t.h + 8);
        let symbol = texty && (12..=30).contains(&b.w) && (0.8..=1.25).contains(&ratio) && lonely(&b);
        if texty && !symbol {
            continue;
        }
        if busy.iter().any(|g| g.contains(&b) && g.area() > b.area() * 3) {
            continue;
        }
        let (r, f) = (ring(&b), fill(&b));
        // 글 옆에 홀로 선 반듯한 덩어리라도 안이 획으로 차 있으면 한 글자짜리 낱말이다(실측: 「글」「큼」「퇴」가 체크박스로 잡혔다)
        if symbol && f >= 0.25 {
            continue;
        }
        // 글을 품었는가: 글줄이 거의 통째로 안에 들었거나, 글줄이 이 네모의 절반 넘게를 덮는다(여러 버튼에 걸친 긴 글줄)
        let holds_text = !symbol && texts.iter().any(|t| b.overlap(t) as f32 >= t.area() as f32 * 0.6 || b.overlap(t) as f32 >= b.area() as f32 * 0.45);
        let (kind, score): (&'static str, f32) = if r >= 0.75 && (12..=28).contains(&b.w) && (0.8..=1.25).contains(&ratio) && !holds_text && f < 0.10 {
            // 안이 빈 반듯한 작은 네모만 체크박스로 부른다. 안에 그림이 있으면 아이콘이다(실측: 도구 모음 아이콘들이 체크박스로 불렸다)
            ("checkbox", r)
        } else if r >= 0.7 && ratio >= 2.5 && (18..=72).contains(&b.h) && f < 0.12 && !holds_text {
            ("input", r)
        } else if r >= 0.7 && ratio >= 2.5 && (18..=72).contains(&b.h) && f < 0.2 {
            // 글이 들어 있는 가로로 긴 테두리 네모: 입력칸일 수도 버튼일 수도 있다 — 안의 글이 짧으면 버튼으로 본다
            (if holds_text && !left_text(&b) && b.w < 260 { "button" } else { "input" }, r * 0.9)
        } else if r >= 0.7 && holds_text && b.h <= 80 {
            (if ratio >= 4.0 && (left_text(&b) || b.w >= 400) { "input" } else { "button" }, r * 0.85)
        } else if !holds_text && b.w <= 72 && b.h <= 72 && (0.5..=2.0).contains(&ratio) {
            ("icon", (0.5 + f).min(1.0))
        } else if r >= 0.8 && b.h <= 120 {
            ("box", r * 0.6)
        } else {
            continue;
        };
        out.push(Found { rect: b, kind, score });
    }
    // 겹치는 것들 가운데 같은 것을 두 번 세지 않는다: 거의 같은 네모는 점수가 높은 것만 남긴다
    out.sort_by(|a, b| b.rect.area().cmp(&a.rect.area()).then(b.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal)));
    let mut kept: Vec<Found> = Vec::new();
    for f in out {
        let dup = kept.iter().any(|k| {
            let o = k.rect.overlap(&f.rect) as f32;
            // 거의 같은 네모이거나, 아이콘 안에 든 아이콘(바탕 네모와 그 안의 그림)이면 하나만 남긴다
            (o >= f.rect.area() as f32 * 0.7 && o >= k.rect.area() as f32 * 0.7) || (k.kind == "icon" && f.kind == "icon" && (k.rect.contains(&f.rect) || f.rect.contains(&k.rect)))
        });
        if !dup {
            kept.push(f);
        }
    }
    // 위에서 아래로, 왼쪽에서 오른쪽으로
    kept.sort_by_key(|f| (f.rect.y / 16, f.rect.x));
    kept
}
//#endregion

//#region 번호 찍기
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
/// 번호마다 색을 돌려 쓴다 — 촘촘히 붙은 대상을 가려 볼 수 있게
const COLORS: [[u8; 3]; 6] = [[230, 0, 180], [0, 120, 255], [0, 160, 60], [230, 90, 0], [130, 60, 220], [200, 0, 40]];

fn put(p: &mut Picture, x: i32, y: i32, c: [u8; 3]) {
    if x < 0 || y < 0 || x as usize >= p.w || y as usize >= p.h {
        return;
    }
    let i = (y as usize * p.w + x as usize) * 3;
    p.rgb[i..i + 3].copy_from_slice(&c);
}

/// 네모에 테두리를 두르고 번호표를 단다. 번호표는 네모의 왼쪽 위 **바깥**에 달아 안의 것을 가리지 않는다
pub fn mark(p: &mut Picture, b: Box4, n: usize, scale: i32) {
    let color = COLORS[n % COLORS.len()];
    for t in 0..(scale / 2).max(1) {
        for x in b.x..b.x + b.w {
            put(p, x, b.y + t, color);
            put(p, x, b.y + b.h - 1 - t, color);
        }
        for y in b.y..b.y + b.h {
            put(p, b.x + t, y, color);
            put(p, b.x + b.w - 1 - t, y, color);
        }
    }
    let text = n.to_string();
    let (tw, th) = (text.len() as i32 * 4 * scale + scale, 7 * scale);
    let lx = b.x.clamp(0, (p.w as i32 - tw).max(0));
    let ly = if b.y - th >= 0 { b.y - th } else { b.y };
    for y in ly..ly + th {
        for x in lx..lx + tw {
            put(p, x, y, color);
        }
    }
    for (i, ch) in text.bytes().enumerate() {
        let glyph = DIGITS[(ch - b'0') as usize];
        for (gy, bits) in glyph.iter().enumerate() {
            for gx in 0..3 {
                if bits & (0b100 >> gx) != 0 {
                    for sy in 0..scale {
                        for sx in 0..scale {
                            put(p, lx + scale + (i as i32 * 4 + gx) * scale + sx, ly + scale + gy as i32 * scale + sy, [255, 255, 255]);
                        }
                    }
                }
            }
        }
    }
}
//#endregion
