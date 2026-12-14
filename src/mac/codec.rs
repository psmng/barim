//! 한국어·일본어 인코딩 변환을 macOS CoreFoundation에 맡긴다.
//! 변환표가 시스템에 있으므로 바이너리에 표를 넣지 않아도 된다.

use barim::text::encoding::{Codec, Encoding};
use objc2_core_foundation::{CFIndex, CFString, CFStringEncoding};

pub struct CfCodec;

/// CFStringEncodings 값 (CFStringEncodingExt.h).
fn cf_encoding(encoding: Encoding) -> Option<CFStringEncoding> {
    match encoding {
        Encoding::Cp949 => Some(0x0422),    // kCFStringEncodingDOSKorean
        Encoding::ShiftJis => Some(0x0420), // kCFStringEncodingDOSJapanese (CP932)
        Encoding::EucJp => Some(0x0920),    // kCFStringEncodingEUC_JP
        _ => None,
    }
}

impl Codec for CfCodec {
    fn decode(&self, encoding: Encoding, bytes: &[u8]) -> Option<String> {
        let cf = cf_encoding(encoding)?;
        let len = CFIndex::try_from(bytes.len()).ok()?;
        // SAFETY: bytes는 len 바이트짜리 유효한 슬라이스다. 잘못된 바이트면 None이 온다.
        let string = unsafe { CFString::with_bytes(None, bytes.as_ptr(), len, cf, false) }?;
        Some(string.to_string())
    }

    fn encode(&self, encoding: Encoding, text: &str) -> Option<Vec<u8>> {
        let cf = cf_encoding(encoding)?;
        let string = CFString::from_str(text);
        // 대체 바이트 0: 그 인코딩에 없는 글자가 있으면 None.
        let data = CFString::new_external_representation(None, Some(&string), cf, 0)?;
        let len = usize::try_from(data.length()).ok()?;
        if len == 0 {
            return Some(Vec::new());
        }
        // SAFETY: CFData가 살아 있는 동안 byte_ptr부터 len 바이트가 유효하다.
        Some(unsafe { std::slice::from_raw_parts(data.byte_ptr(), len) }.to_vec())
    }
}
