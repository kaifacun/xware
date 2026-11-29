//! 그림의 글자를 이 Mac 에서 읽는다(macOS 의 Vision). 게스트 안에 글자 읽기가 없는 게스트(Linux)를 위한 것이다 —
//! 게스트에 아무것도 깔지 않아도 되고, 한글과 영문을 함께 읽는다.
//!
//! 좌표는 **넘겨받은 그림의 픽셀**(원점은 왼쪽 위)로 돌려준다. 화면 좌표로 옮기는 것은 부르는 쪽이 한다.
use crate::{Fail, Res};

pub struct Line {
    pub text: String,
    /// 그림 픽셀: x, y, w, h
    pub rect: (f64, f64, f64, f64),
    /// 0~1. Vision 이 준 값 그대로
    pub confidence: f32,
    /// `Options::find` 로 찾은 글이 이 줄에 있으면, 그 글자 구간들의 상자(그림 픽셀: x, y, w, h)와 실제로 맞은 글
    pub hits: Vec<((f64, f64, f64, f64), String)>,
    /// `Options::words` 를 켰을 때: 공백으로 나눈 낱말마다의 상자(그림 픽셀: x, y, w, h)와 그 낱말. 딱 맞는 상자는 아니다
    pub words: Vec<((f64, f64, f64, f64), String)>,
}

/// 읽는 방식. 기본은 언어 교정을 켠다(낱말을 사전에 맞춰 고친다 — 문장에는 이롭고 이름에는 해로울 수 있다)
#[derive(Clone, Default)]
pub struct Options {
    /// 언어 교정을 끈다: 본 글자를 그대로 낸다(사람 이름·코드·상품 번호처럼 사전에 없는 글)
    pub no_correction: bool,
    /// 나올 법한 낱말들(이름 명단 등). 교정이 켜져 있을 때만 쓰인다
    pub custom_words: Vec<String>,
    /// 줄 안에서 이 글을 찾아(대소문자 무시) 그 글자 구간의 상자를 함께 낸다
    pub find: Option<String>,
    /// 찾을 때 자모 하나만 다른 한글 음절을 같은 것으로 본다(글자 읽기의 오독을 봐 준다)
    pub loose: bool,
    /// 낱말마다의 상자도 낸다(글줄 앞뒤에 붙은 아이콘 글자를 가려내는 데 쓴다)
    pub words: bool,
}

#[cfg(target_os = "macos")]
pub fn read(image: &[u8], width: f64, height: f64, languages: &[&str]) -> Res<Vec<Line>> {
    read_with(image, width, height, languages, &Options::default())
}

#[cfg(target_os = "macos")]
pub fn read_with(image: &[u8], width: f64, height: f64, languages: &[&str], options: &Options) -> Res<Vec<Line>> {
    use objc2::rc::Retained;
    use objc2::AnyThread;
    use objc2_foundation::{NSArray, NSData, NSDictionary, NSString};
    use objc2_vision::{VNImageRequestHandler, VNRecognizeTextRequest, VNRequest, VNRequestTextRecognitionLevel};

    let fail = |m: String| Fail::new("ocr_failed", m);
    //#region 작은 그림은 키워서 읽는다 — 상자는 그림 크기에 대한 비율로 오므로 좌표 계산은 그대로다
    let bigger = enlarged_for_reading(image, width, height);
    let image = bigger.as_deref().unwrap_or(image);
    //#endregion
    unsafe {
        let data = NSData::with_bytes(image);
        let handler = VNImageRequestHandler::initWithData_options(VNImageRequestHandler::alloc(), &data, &NSDictionary::new());
        let request = VNRecognizeTextRequest::new();
        request.setRecognitionLevel(VNRequestTextRecognitionLevel::Accurate);
        request.setUsesLanguageCorrection(!options.no_correction);
        if !options.custom_words.is_empty() && !options.no_correction {
            let words: Vec<Retained<NSString>> = options.custom_words.iter().map(|w| NSString::from_str(w)).collect();
            request.setCustomWords(&NSArray::from_retained_slice(&words));
        }
        let langs: Vec<Retained<NSString>> = languages.iter().map(|l| NSString::from_str(l)).collect();
        request.setRecognitionLanguages(&NSArray::from_retained_slice(&langs));
        let as_request: Retained<VNRequest> = Retained::into_super(Retained::into_super(request.clone()));
        handler.performRequests_error(&NSArray::from_retained_slice(&[as_request])).map_err(|e| fail(format!("Vision could not read the image: {}", e.localizedDescription())))?;
        let mut out = Vec::new();
        if let Some(results) = request.results() {
            for obs in results.iter() {
                let candidates = obs.topCandidates(1);
                let Some(best) = candidates.iter().next() else { continue };
                // Vision 의 상자는 0~1 로 정규화되어 있고 원점이 **왼쪽 아래**다
                let b = obs.boundingBox();
                let (x, w) = (b.origin.x * width, b.size.width * width);
                let (h, y) = (b.size.height * height, (1.0 - b.origin.y - b.size.height) * height);
                let text = best.string().to_string();
                //#region 찾는 글의 글자 구간 상자 — Vision 이 구간(UTF-16 단위)의 상자를 준다. 딱 맞는 상자는 아니다(Apple 의 설명: 화면 표시용)
                let mut hits = Vec::new();
                if let Some(want) = options.find.as_deref().map(|w| w.to_lowercase()).filter(|w| !w.is_empty()) {
                    let lower = text.to_lowercase();
                    // 소문자로 바꿔도 길이가 같은 글에서만 찾는다(대부분의 글이 그렇다) — 자리 계산이 어긋나지 않게
                    if lower.chars().count() == text.chars().count() {
                        let chars: Vec<char> = text.chars().collect();
                        let lchars: Vec<char> = lower.chars().collect();
                        let wchars: Vec<char> = want.chars().collect();
                        let mut i = 0;
                        while i + wchars.len() <= lchars.len() {
                            if options.loose {
                                // 거의 같은 구간이 시작하는 자리로 건너뛴다(없으면 끝)
                                match crate::fuzzy::find_from(&lchars, &wchars, i) {
                                    Some((at, _, _)) => i = at,
                                    None => break,
                                }
                            }
                            if options.loose || lchars[i..i + wchars.len()] == wchars[..] {
                                let start16: usize = chars[..i].iter().map(|c| c.len_utf16()).sum();
                                let len16: usize = chars[i..i + wchars.len()].iter().map(|c| c.len_utf16()).sum();
                                if let Ok(r) = best.boundingBoxForRange_error(objc2_foundation::NSRange::new(start16, len16)) {
                                    let rb = r.boundingBox();
                                    hits.push(((rb.origin.x * width, (1.0 - rb.origin.y - rb.size.height) * height, rb.size.width * width, rb.size.height * height), chars[i..i + wchars.len()].iter().collect()));
                                }
                                i += wchars.len();
                            } else {
                                i += 1;
                            }
                        }
                    }
                }
                //#endregion
                //#region 낱말마다의 상자
                let mut words = Vec::new();
                if options.words {
                    let chars: Vec<char> = text.chars().collect();
                    let mut i = 0;
                    while i < chars.len() {
                        if chars[i].is_whitespace() {
                            i += 1;
                            continue;
                        }
                        let mut j = i;
                        while j < chars.len() && !chars[j].is_whitespace() {
                            j += 1;
                        }
                        let start16: usize = chars[..i].iter().map(|c| c.len_utf16()).sum();
                        let len16: usize = chars[i..j].iter().map(|c| c.len_utf16()).sum();
                        if let Ok(r) = best.boundingBoxForRange_error(objc2_foundation::NSRange::new(start16, len16)) {
                            let rb = r.boundingBox();
                            words.push(((rb.origin.x * width, (1.0 - rb.origin.y - rb.size.height) * height, rb.size.width * width, rb.size.height * height), chars[i..j].iter().collect()));
                        }
                        i = j;
                    }
                }
                //#endregion
                out.push(Line { text, rect: (x, y, w, h), confidence: best.confidence(), hits, words });
            }
        }
        // 위에서 아래로, 왼쪽에서 오른쪽으로
        out.sort_by(|a, b| (a.rect.1 / 12.0).floor().partial_cmp(&(b.rect.1 / 12.0).floor()).unwrap_or(std::cmp::Ordering::Equal).then(a.rect.0.partial_cmp(&b.rect.0).unwrap_or(std::cmp::Ordering::Equal)));
        Ok(out)
    }
}

/// 짧은 변이 이보다 작은 그림은 키워서 읽는다
const SMALL_SIDE: f64 = 160.0;

/// 작은 그림을 키운 JPEG. 키울 필요가 없거나 그림을 풀 수 없으면 None(원래 그림을 그대로 읽는다).
/// 실측(2026-11-29, 우분투 화면에서 잘라 낸 60x22·60x24 그림의 한글 라벨): 그대로는 0줄, 2배·3배로 키우면 읽혔다.
/// 둘레에 여백만 두는 것(20px)은 읽히기도 안 읽히기도 했다 — 여백이 아니라 크기가 문제였다
fn enlarged_for_reading(image: &[u8], width: f64, height: f64) -> Option<Vec<u8>> {
    let small: f64 = std::env::var("XWARE_TEST_OCR_SMALL_SIDE").ok().and_then(|v| v.parse().ok()).unwrap_or(SMALL_SIDE);
    let short = width.min(height);
    if short < 2.0 || short >= small {
        return None;
    }
    let k = ((small / short).ceil() as usize).clamp(2, 4);
    // 너무 길쭉한 그림을 키워 터무니없이 커지는 것을 막는다
    if width.max(height) * k as f64 > 8000.0 {
        return None;
    }
    let picture = crate::pixels::decode(image).ok()?;
    crate::pixels::encode_jpeg(&crate::pixels::enlarge(&picture, k), 95).ok()
}

/// base64 로 온 그림을 읽는다(에이전트와 호스트 캡처가 그렇게 준다)
pub fn read_base64(image_base64: &str, width: f64, height: f64, languages: &[&str], options: &Options) -> Res<Vec<Line>> {
    use base64::Engine;
    let bytes = base64::engine::general_purpose::STANDARD.decode(image_base64.trim()).map_err(|e| Fail::new("ocr_failed", format!("the picture could not be decoded: {e}")))?;
    read_with(&bytes, width, height, languages, options)
}

#[cfg(not(target_os = "macos"))]
pub fn read_with(_image: &[u8], _width: f64, _height: f64, _languages: &[&str], _options: &Options) -> Res<Vec<Line>> {
    Err(Fail::new("unsupported", "Reading text on the host needs macOS."))
}

#[cfg(not(target_os = "macos"))]
pub fn read(_image: &[u8], _width: f64, _height: f64, _languages: &[&str]) -> Res<Vec<Line>> {
    Err(Fail::new("unsupported", "Reading text on the host needs macOS."))
}
