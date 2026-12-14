//! 파일 인코딩 판별과 변환.
//!
//! 문서는 늘 UTF-8로 들고 있고, 읽을 때와 저장할 때만 바꾼다.
//! UTF-8, UTF-16, ISO 8859-1은 여기서 직접 바꾸고, 표가 큰 한국어·일본어
//! 인코딩은 플랫폼 변환기([`Codec`], macOS는 CoreFoundation)에 맡긴다.
//! 변환표를 바이너리에 넣지 않으려는 것이다.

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

const UTF8_BOM: &[u8] = &[0xEF, 0xBB, 0xBF];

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
            Encoding::Cp949 => "한국어 (EUC-KR/CP949)",
            Encoding::ShiftJis => "일본어 (Shift_JIS)",
            Encoding::EucJp => "일본어 (EUC-JP)",
            Encoding::Latin1 => "서유럽 (ISO 8859-1)",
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
    ///
    /// BOM → 올바른 UTF-8 → BOM 없는 UTF-16 → 한국어 → 일본어 → ISO 8859-1 순.
    /// 한국어와 일본어는 바이트 모양만 본다 (둘 다 맞으면 한국어).
    pub fn detect(bytes: &[u8]) -> Encoding {
        if bytes.starts_with(UTF8_BOM) {
            return Encoding::Utf8Bom;
        }
        if bytes.starts_with(&[0xFF, 0xFE]) {
            return Encoding::Utf16Le;
        }
        if bytes.starts_with(&[0xFE, 0xFF]) {
            return Encoding::Utf16Be;
        }
        if std::str::from_utf8(bytes).is_ok() {
            return Encoding::Utf8;
        }
        if let Some(utf16) = guess_utf16(bytes) {
            return utf16;
        }
        if looks_like_cp949(bytes) {
            return Encoding::Cp949;
        }
        if looks_like_shift_jis(bytes) {
            return Encoding::ShiftJis;
        }
        Encoding::Latin1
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
        Encoding::Cp949 | Encoding::ShiftJis | Encoding::EucJp => codec.decode(encoding, &bytes),
    };
    decoded.ok_or(bytes)
}

/// 글을 바이트로. 그 인코딩에 없는 글자가 있으면 None.
/// (UTF-8은 저장할 때 버퍼 조각을 그대로 쓰므로 여기를 거치지 않아도 된다.)
pub fn encode(text: &str, encoding: Encoding, codec: &dyn Codec) -> Option<Vec<u8>> {
    match encoding {
        Encoding::Utf8 => Some(text.as_bytes().to_vec()),
        Encoding::Utf8Bom => Some([UTF8_BOM, text.as_bytes()].concat()),
        Encoding::Utf16Le => Some(encode_utf16(text, [0xFF, 0xFE], u16::to_le_bytes)),
        Encoding::Utf16Be => Some(encode_utf16(text, [0xFE, 0xFF], u16::to_be_bytes)),
        Encoding::Latin1 => text
            .chars()
            .map(|c| u8::try_from(u32::from(c)).ok())
            .collect(),
        Encoding::Cp949 | Encoding::ShiftJis | Encoding::EucJp => codec.encode(encoding, text),
    }
}

fn decode_utf16(bytes: &[u8], read: fn([u8; 2]) -> u16) -> Option<String> {
    // BOM이 있으면 건너뛴다.
    let bom = bytes.len() >= 2 && read([bytes[0], bytes[1]]) == 0xFEFF;
    let body = if bom { &bytes[2..] } else { bytes };
    if body.len() % 2 != 0 {
        return None;
    }
    let units = body.chunks_exact(2).map(|c| read([c[0], c[1]]));
    char::decode_utf16(units)
        .collect::<Result<String, _>>()
        .ok()
}

fn encode_utf16(text: &str, bom: [u8; 2], write: fn(u16) -> [u8; 2]) -> Vec<u8> {
    let mut out = Vec::with_capacity(2 + text.len() * 2);
    out.extend_from_slice(&bom);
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

/// CP949 바이트 모양: ASCII, 또는 (81–FE)(41–5A, 61–7A, 81–FE).
fn looks_like_cp949(bytes: &[u8]) -> bool {
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b < 0x80 {
            i += 1;
            continue;
        }
        if !(0x81..=0xFE).contains(&b) {
            return false;
        }
        match bytes.get(i + 1) {
            Some(0x41..=0x5A | 0x61..=0x7A | 0x81..=0xFE) => i += 2,
            _ => return false,
        }
    }
    true
}

/// Shift_JIS(CP932) 바이트 모양: ASCII, 반각 가나(A1–DF),
/// 또는 (81–9F, E0–FC)(40–7E, 80–FC).
fn looks_like_shift_jis(bytes: &[u8]) -> bool {
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            0x00..=0x7F | 0xA1..=0xDF => i += 1,
            0x81..=0x9F | 0xE0..=0xFC => match bytes.get(i + 1) {
                Some(0x40..=0x7E | 0x80..=0xFC) => i += 2,
                _ => return false,
            },
            _ => return false,
        }
    }
    true
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// 시험용 변환기: CP949 중 "가", "한" 두 글자와 ASCII만 안다.
    pub struct FakeCodec;

    const TABLE: [(&str, &[u8]); 2] = [("가", &[0xB0, 0xA1]), ("한", &[0xC7, 0xD1])];

    impl Codec for FakeCodec {
        fn decode(&self, encoding: Encoding, bytes: &[u8]) -> Option<String> {
            assert_eq!(encoding, Encoding::Cp949);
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
            assert_eq!(encoding, Encoding::Cp949);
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
