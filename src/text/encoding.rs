//! 파일 인코딩 판별과 변환.
//!
//! 문서는 늘 UTF-8로 들고 있고, 읽을 때와 저장할 때만 바꾼다.
//! UTF-8, UTF-16, ISO 8859-1은 여기서 직접 바꾸고, 표가 큰 한국어·일본어
//! 인코딩은 플랫폼 변환기([`Codec`], macOS는 CoreFoundation)에 맡긴다.
//! 변환표를 바이너리에 넣지 않으려는 것이다.
//!
//! 플랫폼 변환기에는 약 1MB씩 나눠 넘긴다. 통째로 넘기면 변환기 안에서 파일
//! 크기만 한 버퍼를 여러 개 만들고, macOS에서는 그 메모리가 돌아오지 않았다.

use std::io;

/// 지원하는 인코딩. 순서는 메뉴 순서다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Encoding {
    Utf8,
    /// 파일 앞에 BOM(EF BB BF)이 있는 UTF-8.
    Utf8Bom,
    /// BOM이 있는 UTF-16. 저장할 때도 BOM을 붙인다.
    Utf16Le,
    Utf16Be,
    /// 한국어 (EUC-KR을 포함하는 Windows 코드 페이지 949).
    Cp949,
    /// 일본어 (Windows 코드 페이지 932).
    ShiftJis,
    EucJp,
    /// 바이트 하나가 글자 하나. 어떤 바이트열도 그대로 읽고 그대로 저장한다.
    Latin1,
}

/// 플랫폼이 맡는 변환 (CP949, Shift_JIS, EUC-JP).
pub trait Codec {
    /// 잘못된 바이트가 있으면 None.
    fn decode(&self, encoding: Encoding, bytes: &[u8]) -> Option<String>;
    /// 그 인코딩에 없는 글자가 있으면 None.
    fn encode(&self, encoding: Encoding, text: &str) -> Option<Vec<u8>>;
}

/// 저장하려는 인코딩에 없는 글자가 있을 때의 오류 (io::Error 안에 든다).
#[derive(Debug)]
pub struct Unrepresentable(pub Encoding);

impl std::fmt::Display for Unrepresentable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let name = self.0.name();
        f.write_str(&crate::trf!(
            "{name}에 없는 글자가 있습니다.",
            "Some characters can’t be written in {name}."
        ))
    }
}

impl std::error::Error for Unrepresentable {}

/// 인코딩에 없는 글자 때문에 난 오류인지.
pub fn is_unrepresentable(err: &io::Error) -> bool {
    err.get_ref().is_some_and(|e| e.is::<Unrepresentable>())
}

pub(crate) const UTF8_BOM: &[u8] = &[0xEF, 0xBB, 0xBF];

/// 플랫폼 변환기에 한 번에 넘기는 크기.
const CHUNK: usize = 1 << 20;

/// CP949(코드 페이지 949)에 있지만 macOS 변환기가 모르는 글자.
const CP949_EXTRA: [(char, [u8; 2]); 2] = [('€', [0xA2, 0xE6]), ('®', [0xA2, 0xE7])];

impl Encoding {
    pub const ALL: [Encoding; 8] = [
        Encoding::Utf8,
        Encoding::Utf8Bom,
        Encoding::Utf16Le,
        Encoding::Utf16Be,
        Encoding::Cp949,
        Encoding::ShiftJis,
        Encoding::EucJp,
        Encoding::Latin1,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Encoding::Utf8 => "UTF-8",
            Encoding::Utf8Bom => "UTF-8 (BOM)",
            Encoding::Utf16Le => "UTF-16 LE",
            Encoding::Utf16Be => "UTF-16 BE",
            Encoding::Cp949 => crate::tr!("한국어 (EUC-KR/CP949)", "Korean (EUC-KR/CP949)"),
            Encoding::ShiftJis => crate::tr!("일본어 (Shift_JIS)", "Japanese (Shift_JIS)"),
            Encoding::EucJp => crate::tr!("일본어 (EUC-JP)", "Japanese (EUC-JP)"),
            Encoding::Latin1 => crate::tr!("서유럽 (ISO 8859-1)", "Western (ISO 8859-1)"),
        }
    }

    /// 메뉴 번호.
    pub fn index(self) -> usize {
        Self::ALL
            .iter()
            .position(|&e| e == self)
            .expect("ALL에 모두 있다")
    }

    /// 바이트를 보고 인코딩을 고른다.
    pub fn detect(bytes: &[u8]) -> Encoding {
        if let Some(e) = Self::detect_marked(bytes) {
            e
        } else if std::str::from_utf8(bytes).is_ok() {
            Encoding::Utf8
        } else {
            Self::detect_legacy(bytes)
        }
    }

    /// 앞부분만 보고 알 수 있는 인코딩: BOM, 또는 0 바이트가 많은 BOM 없는 UTF-16.
    /// (UTF-8 검사보다 먼저 한다. 영어만 든 UTF-16도 올바른 UTF-8이기 때문이다.)
    pub fn detect_marked(bytes: &[u8]) -> Option<Encoding> {
        if bytes.starts_with(UTF8_BOM) {
            Some(Encoding::Utf8Bom)
        } else if bytes.starts_with(&[0xFF, 0xFE]) {
            Some(Encoding::Utf16Le)
        } else if bytes.starts_with(&[0xFE, 0xFF]) {
            Some(Encoding::Utf16Be)
        } else {
            guess_utf16(bytes)
        }
    }

    /// UTF-8이 아닌 바이트의 인코딩. 바이트 모양과 자주 쓰는 글자 영역으로 고른다.
    pub fn detect_legacy(bytes: &[u8]) -> Encoding {
        let korean = cp949_stats(bytes);
        let japanese = looks_like_shift_jis(bytes);
        match korean {
            Some(k) if k.looks_euc_jp() => Encoding::EucJp,
            Some(k) if japanese && !k.looks_korean() => Encoding::ShiftJis,
            Some(_) => Encoding::Cp949,
            None if japanese => Encoding::ShiftJis,
            None => Encoding::Latin1,
        }
    }
}

/// 바이트를 글로. 잘못된 바이트가 있으면 받은 바이트를 그대로 돌려준다.
/// UTF-8은 복사하지 않으려고 Vec을 받는다.
pub fn decode(bytes: Vec<u8>, encoding: Encoding, codec: &dyn Codec) -> Result<String, Vec<u8>> {
    let decoded = match encoding {
        Encoding::Utf8 => return String::from_utf8(bytes).map_err(|e| e.into_bytes()),
        Encoding::Utf8Bom => {
            let skip = if bytes.starts_with(UTF8_BOM) {
                UTF8_BOM.len()
            } else {
                0
            };
            return match std::str::from_utf8(&bytes[skip..]) {
                Ok(_) => {
                    let mut bytes = bytes;
                    bytes.drain(..skip);
                    Ok(String::from_utf8(bytes).expect("방금 확인한 UTF-8"))
                }
                Err(_) => Err(bytes),
            };
        }
        Encoding::Utf16Le => decode_utf16(&bytes, u16::from_le_bytes),
        Encoding::Utf16Be => decode_utf16(&bytes, u16::from_be_bytes),
        Encoding::Latin1 => Some(bytes.iter().map(|&b| char::from(b)).collect()),
        Encoding::Cp949 | Encoding::ShiftJis | Encoding::EucJp => {
            decode_legacy(&bytes, encoding, codec)
        }
    };
    decoded.ok_or(bytes)
}

/// 글을 바이트로 바꿔 조금씩 `out`에 넘긴다. 그 인코딩에 없는 글자가 있으면
/// [`Unrepresentable`]을 담은 InvalidData 오류 (그 전까지 넘긴 바이트는 버려야 한다).
pub fn encode_into(
    text: &str,
    encoding: Encoding,
    codec: &dyn Codec,
    out: &mut dyn FnMut(&[u8]) -> io::Result<()>,
) -> io::Result<()> {
    let unrepresentable = || io::Error::new(io::ErrorKind::InvalidData, Unrepresentable(encoding));
    match encoding {
        Encoding::Utf8Bom => out(UTF8_BOM)?,
        Encoding::Utf16Le => out(&[0xFF, 0xFE])?,
        Encoding::Utf16Be => out(&[0xFE, 0xFF])?,
        _ => {}
    }
    for piece in text_chunks(text) {
        match encoding {
            Encoding::Utf8 | Encoding::Utf8Bom => out(piece.as_bytes())?,
            Encoding::Utf16Le => out(&utf16_bytes(piece, u16::to_le_bytes))?,
            Encoding::Utf16Be => out(&utf16_bytes(piece, u16::to_be_bytes))?,
            Encoding::Latin1 => {
                let bytes: Option<Vec<u8>> = piece
                    .chars()
                    .map(|c| u8::try_from(u32::from(c)).ok())
                    .collect();
                out(&bytes.ok_or_else(unrepresentable)?)?;
            }
            Encoding::Cp949 => {
                // macOS 변환기가 모르는 글자는 직접 넣는다.
                let mut rest = piece;
                while let Some(at) = rest.find(['€', '®']) {
                    let c = rest[at..].chars().next().expect("찾은 글자");
                    let bytes = codec
                        .encode(encoding, &rest[..at])
                        .ok_or_else(unrepresentable)?;
                    out(&bytes)?;
                    let (_, extra) = CP949_EXTRA
                        .iter()
                        .find(|(e, _)| *e == c)
                        .expect("표에 있다");
                    out(extra)?;
                    rest = &rest[at + c.len_utf8()..];
                }
                out(&codec.encode(encoding, rest).ok_or_else(unrepresentable)?)?;
            }
            Encoding::ShiftJis | Encoding::EucJp => {
                out(&codec.encode(encoding, piece).ok_or_else(unrepresentable)?)?;
            }
        }
    }
    Ok(())
}

/// 글을 바이트로. 그 인코딩에 없는 글자가 있으면 None.
pub fn encode(text: &str, encoding: Encoding, codec: &dyn Codec) -> Option<Vec<u8>> {
    let mut bytes = Vec::with_capacity(text.len());
    encode_into(text, encoding, codec, &mut |b| {
        bytes.extend_from_slice(b);
        Ok(())
    })
    .ok()?;
    Some(bytes)
}

/// 글을 약 CHUNK 바이트씩, 글자 경계에서 자른다.
fn text_chunks(text: &str) -> impl Iterator<Item = &str> {
    let mut rest = text;
    std::iter::from_fn(move || {
        if rest.is_empty() {
            return None;
        }
        let mut end = rest.len().min(CHUNK);
        while !rest.is_char_boundary(end) {
            end += 1;
        }
        let (piece, tail) = rest.split_at(end);
        rest = tail;
        Some(piece)
    })
}

/// 한국어·일본어 바이트를 약 CHUNK씩 나눠 변환기에 넘긴다.
/// 0x40보다 작은 바이트(줄바꿈, 공백, 숫자 등)는 이 인코딩들에서 2바이트 글자의
/// 일부가 될 수 없으므로 그 바로 뒤에서 자르면 글자가 갈리지 않는다.
fn decode_legacy(bytes: &[u8], encoding: Encoding, codec: &dyn Codec) -> Option<String> {
    let mut text = String::with_capacity(bytes.len() + bytes.len() / 2);
    let mut start = 0;
    while start < bytes.len() {
        let mut end = (start + CHUNK).min(bytes.len());
        if end < bytes.len() {
            end = bytes[end..]
                .iter()
                .position(|&b| b < 0x40)
                .map_or(bytes.len(), |i| end + i + 1);
        }
        let piece = &bytes[start..end];
        if encoding == Encoding::Cp949 {
            decode_cp949(piece, codec, &mut text)?;
        } else {
            text.push_str(&codec.decode(encoding, piece)?);
        }
        start = end;
    }
    Some(text)
}

/// CP949 조각을 바꾼다. macOS 변환기가 모르는 글자(€, ®)는 직접 넣는다.
fn decode_cp949(piece: &[u8], codec: &dyn Codec, text: &mut String) -> Option<()> {
    let mut from = 0;
    let mut i = 0;
    while i < piece.len() {
        if piece[i] < 0x80 {
            i += 1;
            continue;
        }
        let pair = [piece[i], piece.get(i + 1).copied().unwrap_or(0)];
        if let Some((c, _)) = CP949_EXTRA.iter().find(|(_, b)| *b == pair) {
            text.push_str(&codec.decode(Encoding::Cp949, &piece[from..i])?);
            text.push(*c);
            from = i + 2;
        }
        i += 2;
    }
    text.push_str(&codec.decode(Encoding::Cp949, &piece[from..])?);
    Some(())
}

fn decode_utf16(bytes: &[u8], read: fn([u8; 2]) -> u16) -> Option<String> {
    // BOM이 있으면 건너뛴다.
    let bom = bytes.len() >= 2 && read([bytes[0], bytes[1]]) == 0xFEFF;
    let body = if bom { &bytes[2..] } else { bytes };
    let (units, rest) = body.as_chunks::<2>();
    if !rest.is_empty() {
        return None;
    }
    char::decode_utf16(units.iter().map(|&u| read(u)))
        .collect::<Result<String, _>>()
        .ok()
}

fn utf16_bytes(text: &str, write: fn(u16) -> [u8; 2]) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len() * 2);
    for unit in text.encode_utf16() {
        out.extend_from_slice(&write(unit));
    }
    out
}

/// BOM 없는 UTF-16: 앞부분에서 짝수/홀수 자리의 0 바이트가 한쪽에 몰려 있으면.
fn guess_utf16(bytes: &[u8]) -> Option<Encoding> {
    let sample = &bytes[..bytes.len().min(4096) & !1];
    let pairs = sample.len() / 2;
    if pairs < 2 {
        return None;
    }
    let even_zeros = sample.iter().step_by(2).filter(|&&b| b == 0).count();
    let odd_zeros = sample
        .iter()
        .skip(1)
        .step_by(2)
        .filter(|&&b| b == 0)
        .count();
    // ASCII 위주 글이면 한쪽 절반 이상이 0이고 다른 쪽은 거의 0이 아니다.
    if odd_zeros * 2 >= pairs && even_zeros * 10 < pairs {
        Some(Encoding::Utf16Le)
    } else if even_zeros * 2 >= pairs && odd_zeros * 10 < pairs {
        Some(Encoding::Utf16Be)
    } else {
        None
    }
}

/// CP949로 읽었을 때 2바이트 글자들이 어느 영역에 있는지.
#[derive(Debug, Default)]
struct Cp949Stats {
    /// 2바이트 글자 수.
    pairs: usize,
    /// 두 바이트가 모두 A1–FE (EUC-KR 본래 영역. 한국어 글은 거의 다 여기).
    euc: usize,
    /// 첫 바이트가 A4, A5 (EUC-JP의 히라가나·가타카나, EUC-KR에서는 자모·기호).
    kana: usize,
    /// 그중 EUC-KR 자모(A4A1–A4D3)와 겹치지 않는 것: A4D4 이후 히라가나(ま…ん), A5 가타카나.
    sure_kana: usize,
    /// 첫 바이트가 B0–C8 (EUC-KR의 한글 음절, EUC-JP에서는 한자 일부).
    hangul: usize,
}

impl Cp949Stats {
    fn looks_korean(&self) -> bool {
        self.euc * 2 >= self.pairs
    }

    fn looks_euc_jp(&self) -> bool {
        // 일본어 글은 가나가 많고(대개 절반 이상) ん, る 같은 A4D4 이후 가나가 거의
        // 늘 나온다. 한국어 자모(ㅋㅋ, ㅎㅎ)는 A4D3까지라 그것만으로는 일본어로 보지 않는다.
        self.pairs > 0
            && self.euc * 10 >= self.pairs * 9
            && self.sure_kana > 0
            && self.kana * 5 >= self.pairs
            && self.kana > self.hangul
    }
}

/// CP949 바이트 모양이면 영역 통계. ASCII, 또는 확장 영역 (81–C6)(41–5A, 61–7A, 81–FE),
/// 또는 (C7–FE)(A1–FE).
fn cp949_stats(bytes: &[u8]) -> Option<Cp949Stats> {
    let mut stats = Cp949Stats::default();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b < 0x80 {
            i += 1;
            continue;
        }
        let t = *bytes.get(i + 1)?;
        let valid = match b {
            0x81..=0xC6 => matches!(t, 0x41..=0x5A | 0x61..=0x7A | 0x81..=0xFE),
            0xC7..=0xFE => (0xA1..=0xFE).contains(&t),
            _ => false,
        };
        if !valid {
            return None;
        }
        stats.pairs += 1;
        if b >= 0xA1 && t >= 0xA1 {
            stats.euc += 1;
            match b {
                0xA4 | 0xA5 => {
                    stats.kana += 1;
                    if b == 0xA5 || t >= 0xD4 {
                        stats.sure_kana += 1;
                    }
                }
                0xB0..=0xC8 => stats.hangul += 1,
                _ => {}
            }
        }
        i += 2;
    }
    Some(stats)
}

/// Shift_JIS(CP932) 같은지: 바이트 모양이 ASCII, 반각 가나(A1–DF),
/// (81–9F, E0–FC)(40–7E, 80–FC)이고, 2바이트 글자의 절반 이상이 81–9F로 시작한다.
/// 일본어 글은 가나(82, 83)와 자주 쓰는 한자(88–9F)가 대부분이다. 서유럽 글의
/// 악센트 글자(à–ü = E0–FC)도 모양은 맞지만 81–9F로는 시작하지 않는다.
fn looks_like_shift_jis(bytes: &[u8]) -> bool {
    let (mut pairs, mut common) = (0, 0);
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            0x00..=0x7F | 0xA1..=0xDF => i += 1,
            lead @ (0x81..=0x9F | 0xE0..=0xFC) => match bytes.get(i + 1) {
                Some(0x40..=0x7E | 0x80..=0xFC) => {
                    pairs += 1;
                    if lead <= 0x9F {
                        common += 1;
                    }
                    i += 2;
                }
                _ => return false,
            },
            _ => return false,
        }
    }
    pairs > 0 && common * 2 >= pairs
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// 시험용 변환기: CP949 중 "가", "한", "뷁"(가짜 코드) 세 글자와 ASCII만 안다.
    /// 다른 인코딩은 모른다 (늘 실패).
    pub struct FakeCodec;

    const TABLE: [(&str, &[u8]); 3] = [
        ("가", &[0xB0, 0xA1]),
        ("한", &[0xC7, 0xD1]),
        ("뷁", &[0x81, 0x41]),
    ];

    impl Codec for FakeCodec {
        fn decode(&self, encoding: Encoding, bytes: &[u8]) -> Option<String> {
            if encoding != Encoding::Cp949 {
                return None;
            }
            let mut out = String::new();
            let mut i = 0;
            while i < bytes.len() {
                if bytes[i] < 0x80 {
                    out.push(char::from(bytes[i]));
                    i += 1;
                } else {
                    let (s, _) = TABLE.iter().find(|(_, b)| bytes[i..].starts_with(b))?;
                    out.push_str(s);
                    i += 2;
                }
            }
            Some(out)
        }

        fn encode(&self, encoding: Encoding, text: &str) -> Option<Vec<u8>> {
            if encoding != Encoding::Cp949 {
                return None;
            }
            let mut out = Vec::new();
            for c in text.chars() {
                if c.is_ascii() {
                    out.push(c as u8);
                } else {
                    let s = c.to_string();
                    let (_, b) = TABLE.iter().find(|(t, _)| *t == s)?;
                    out.extend_from_slice(b);
                }
            }
            Some(out)
        }
    }

    #[test]
    fn detects_by_bom_and_validity() {
        assert_eq!(Encoding::detect(b"plain ascii"), Encoding::Utf8);
        assert_eq!(Encoding::detect("한글".as_bytes()), Encoding::Utf8);
        assert_eq!(Encoding::detect(b"\xEF\xBB\xBFx"), Encoding::Utf8Bom);
        assert_eq!(Encoding::detect(b"\xFF\xFEa\0"), Encoding::Utf16Le);
        assert_eq!(Encoding::detect(b"\xFE\xFF\0a"), Encoding::Utf16Be);
        assert_eq!(Encoding::detect(b""), Encoding::Utf8);
    }

    #[test]
    fn detects_utf16_without_bom() {
        let le: Vec<u8> = "hello 세계"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        let be: Vec<u8> = "hello 세계"
            .encode_utf16()
            .flat_map(u16::to_be_bytes)
            .collect();
        assert_eq!(Encoding::detect(&le), Encoding::Utf16Le);
        assert_eq!(Encoding::detect(&be), Encoding::Utf16Be);
    }

    #[test]
    fn detects_korean_then_japanese_then_latin1() {
        // "한글 abc" in CP949
        assert_eq!(Encoding::detect(b"\xC7\xD1\xB1\xDB abc"), Encoding::Cp949);
        // 반각 "ｶﾅ" + "日本" (93FA 967B): 7B가 CP949 둘째 바이트 범위 밖이다.
        assert_eq!(
            Encoding::detect(b"\xB6\xC5 \x93\xFA\x96\x7B"),
            Encoding::ShiftJis
        );
        // 0x80, 0xFF는 어느 쪽에도 맞지 않는다.
        assert_eq!(Encoding::detect(b"\x80\xFF"), Encoding::Latin1);
        // 잘린 2바이트 글자.
        assert_eq!(Encoding::detect(b"abc\x81"), Encoding::Latin1);
    }

    #[test]
    fn tells_korean_and_japanese_apart() {
        // "한글 문서" (CP949)
        assert_eq!(
            Encoding::detect(b"\xC7\xD1\xB1\xDB \xB9\xAE\xBC\xAD"),
            Encoding::Cp949
        );
        // "ㅋㅋㅋ 진짜" (CP949): 자모가 있어도 음절이 더 많으면 한국어.
        assert_eq!(
            Encoding::detect(b"\xA4\xBB\xA4\xBB\xA4\xBB \xC1\xF8\xC2\xA5\xB4\xD9\xB0\xED"),
            Encoding::Cp949
        );
        // "こんにちは" (Shift_JIS): CP949 모양이지만 EUC-KR 영역이 아니다.
        assert_eq!(
            Encoding::detect(b"\x82\xB1\x82\xF1\x82\xC9\x82\xBF\x82\xCD"),
            Encoding::ShiftJis
        );
        // 자모만 있는 한국어 ("ㅋㅋㅋ ㅎㅎ"): 히라가나와 같은 영역이지만 한국어.
        assert_eq!(
            Encoding::detect(b"\xA4\xBB\xA4\xBB\xA4\xBB \xA4\xBE\xA4\xBE"),
            Encoding::Cp949
        );
        // "こんにちは" (EUC-JP): 가나 영역뿐이다.
        assert_eq!(
            Encoding::detect(b"\xA4\xB3\xA4\xF3\xA4\xCB\xA4\xC1\xA4\xCF"),
            Encoding::EucJp
        );
        // 영어만 든 BOM 없는 UTF-16LE는 UTF-8로도 올바르지만 UTF-16으로 본다.
        let le: Vec<u8> = "just ascii"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        assert_eq!(Encoding::detect(&le), Encoding::Utf16Le);
    }

    #[test]
    fn western_text_stays_latin1() {
        for text in ["Noël", "naïve informações", "über Straße", "café olé"] {
            let bytes: Vec<u8> = text.chars().map(|c| c as u32 as u8).collect();
            assert_eq!(Encoding::detect(&bytes), Encoding::Latin1, "{text}");
        }
    }

    #[test]
    fn cp949_extra_chars_bypass_codec() {
        // €, ®는 시험용 변환기도 모르지만 직접 처리된다.
        let bytes = b"\xA2\xE6\xC7\xD1\xA2\xE7 a".to_vec();
        assert_eq!(
            decode(bytes.clone(), Encoding::Cp949, &FakeCodec).unwrap(),
            "€한® a"
        );
        assert_eq!(
            encode("€한® a", Encoding::Cp949, &FakeCodec).unwrap(),
            bytes
        );
    }

    #[test]
    fn large_legacy_text_is_split_without_breaking_chars() {
        // CHUNK보다 길고 공백이 드문 글: 공백·줄바꿈 뒤에서만 자른다.
        let mut bytes = Vec::new();
        let mut text = String::new();
        while bytes.len() < 3 * CHUNK {
            bytes.extend_from_slice(&[0xC7, 0xD1].repeat(1000));
            bytes.push(b'\n');
            text.push_str(&"한".repeat(1000));
            text.push('\n');
        }
        assert_eq!(
            decode(bytes.clone(), Encoding::Cp949, &FakeCodec).unwrap(),
            text
        );
        assert_eq!(encode(&text, Encoding::Cp949, &FakeCodec).unwrap(), bytes);
    }

    #[test]
    fn utf16_round_trip() {
        for enc in [Encoding::Utf16Le, Encoding::Utf16Be] {
            let text = "a한😀\r\n";
            let bytes = encode(text, enc, &FakeCodec).unwrap();
            assert_eq!(Encoding::detect(&bytes), enc);
            assert_eq!(decode(bytes, enc, &FakeCodec).unwrap(), text);
        }
        // 홀수 길이, 짝 없는 대리 코드는 실패.
        assert!(decode(b"\xFF\xFEa".to_vec(), Encoding::Utf16Le, &FakeCodec).is_err());
        assert!(decode(b"\x00\xD8".to_vec(), Encoding::Utf16Le, &FakeCodec).is_err());
        assert_eq!(
            decode(Vec::new(), Encoding::Utf16Le, &FakeCodec).unwrap(),
            ""
        );
    }

    #[test]
    fn failed_decode_gives_bytes_back() {
        let bad = b"a\xFFb".to_vec();
        for enc in [Encoding::Utf8, Encoding::Utf8Bom, Encoding::Cp949] {
            assert_eq!(decode(bad.clone(), enc, &FakeCodec), Err(bad.clone()));
        }
    }

    #[test]
    fn utf8_bom_round_trip() {
        let bytes = encode("x", Encoding::Utf8Bom, &FakeCodec).unwrap();
        assert_eq!(bytes, b"\xEF\xBB\xBFx");
        assert_eq!(decode(bytes, Encoding::Utf8Bom, &FakeCodec).unwrap(), "x");
    }

    #[test]
    fn latin1_keeps_every_byte() {
        let all: Vec<u8> = (0..=255).collect();
        let text = decode(all.clone(), Encoding::Latin1, &FakeCodec).unwrap();
        assert_eq!(encode(&text, Encoding::Latin1, &FakeCodec).unwrap(), all);
        assert_eq!(encode("한", Encoding::Latin1, &FakeCodec), None);
    }

    #[test]
    fn legacy_goes_through_codec() {
        let text = decode(b"\xC7\xD1 a".to_vec(), Encoding::Cp949, &FakeCodec).unwrap();
        assert_eq!(text, "한 a");
        assert_eq!(
            encode("가", Encoding::Cp949, &FakeCodec).unwrap(),
            b"\xB0\xA1"
        );
        assert_eq!(encode("😀", Encoding::Cp949, &FakeCodec), None);
    }

    #[test]
    fn menu_order_matches_index() {
        for (i, e) in Encoding::ALL.iter().enumerate() {
            assert_eq!(e.index(), i);
        }
    }
}
