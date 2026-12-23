//! Character classes of XML 1.0 (Fifth Edition) used by the reader.
//!
//! ```text
//! [2]  Char          ::= #x9 | #xA | #xD | [#x20-#xD7FF] | [#xE000-#xFFFD] | [#x10000-#x10FFFF]
//! [3]  S             ::= (#x20 | #x9 | #xD | #xA)+
//! [4]  NameStartChar ::= ":" | [A-Z] | "_" | [a-z] | [#xC0-#xD6] | [#xD8-#xF6] | [#xF8-#x2FF]
//!                      | [#x370-#x37D] | [#x37F-#x1FFF] | [#x200C-#x200D] | [#x2070-#x218F]
//!                      | [#x2C00-#x2FEF] | [#x3001-#xD7FF] | [#xF900-#xFDCF] | [#xFDF0-#xFFFD]
//!                      | [#x10000-#xEFFFF]
//! [4a] NameChar      ::= NameStartChar | "-" | "." | [0-9] | #xB7 | [#x0300-#x036F] | [#x203F-#x2040]
//! [5]  Name          ::= NameStartChar (NameChar)*
//! ```

/// \[2\] `Char`, for a code point.
#[inline]
pub(crate) fn is_char(c: u32) -> bool {
    matches!(c, 0x9 | 0xA | 0xD | 0x20..=0xD7FF | 0xE000..=0xFFFD | 0x10000..=0x10FFFF)
}

/// XML 1.1 \[2\] `Char ::= [#x1-#xD7FF] | [#xE000-#xFFFD] | [#x10000-#x10FFFF]`
/// — what a character reference may name in an XML 1.1 document.
#[inline]
pub(crate) fn is_char11(c: u32) -> bool {
    matches!(c, 0x1..=0xD7FF | 0xE000..=0xFFFD | 0x10000..=0x10FFFF)
}

/// The length of an XML 1.1 line end other than CR / LF at `b[j]`: NEL
/// (U+0085, `C2 85`) or LINE SEPARATOR (U+2028, `E2 80 A8`) — XML 1.1 §2.11.
#[inline]
pub(crate) fn xml11_line_end_at(b: &[u8], j: usize) -> Option<usize> {
    match b.get(j..) {
        Some([0xC2, 0x85, ..]) => Some(2),
        Some([0xE2, 0x80, 0xA8, ..]) => Some(3),
        _ => None,
    }
}

/// \[3\] `S`, for a byte.
#[inline]
pub(crate) fn is_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\r')
}

/// \[4\] `NameStartChar`, for a code point.
#[inline]
pub(crate) fn is_name_start(c: u32) -> bool {
    matches!(c,
        0x3A | 0x41..=0x5A | 0x5F | 0x61..=0x7A | 0xC0..=0xD6 | 0xD8..=0xF6
        | 0xF8..=0x2FF | 0x370..=0x37D | 0x37F..=0x1FFF | 0x200C..=0x200D
        | 0x2070..=0x218F | 0x2C00..=0x2FEF | 0x3001..=0xD7FF | 0xF900..=0xFDCF
        | 0xFDF0..=0xFFFD | 0x10000..=0xEFFFF)
}

/// \[4a\] `NameChar`, for a code point.
#[inline]
pub(crate) fn is_name_char(c: u32) -> bool {
    is_name_start(c)
        || matches!(c, 0x2D | 0x2E | 0x30..=0x39 | 0xB7 | 0x300..=0x36F | 0x203F..=0x2040)
}

/// Per byte: bit 0 = `NameStartChar`, bit 1 = `NameChar`, bit 2 = `NameChar`
/// other than the colon, for an ASCII byte. A byte from `0x80` has none, so
/// that a lookup tells without a comparison that it is not an ASCII name
/// character (the table has an entry for every byte, and needs no bounds
/// check).
const ASCII_NAME: [u8; 256] = {
    let mut t = [0u8; 256];
    let mut i = 0;
    while i < 128 {
        let c = i as u32;
        let start = c == 0x3A || (c >= 0x41 && c <= 0x5A) || c == 0x5F || (c >= 0x61 && c <= 0x7A);
        let name = start || c == 0x2D || c == 0x2E || (c >= 0x30 && c <= 0x39);
        t[i] = (start as u8) | ((name as u8) << 1) | (((name && c != 0x3A) as u8) << 2);
        i += 1;
    }
    t
};

/// Per byte, whether it may be or start what is not an XML 1.0 \[2\] `Char`:
/// a control character below `0x20` other than tab, line feed and carriage
/// return, and `0xEF` (the first byte of U+FFFE and U+FFFF).
const NON_CHAR_SUSPECT: [u8; 256] = {
    let mut t = [0u8; 256];
    let mut i = 0;
    while i < 0x20 {
        if i != b'\t' as usize && i != b'\n' as usize && i != b'\r' as usize {
            t[i] = 1;
        }
        i += 1;
    }
    t[0xEF] = 1;
    t
};

/// The code point of the UTF-8 sequence at `b[i]` (`b[i] >= 0x80`) and its
/// length, or `None` when the bytes there are not well-formed UTF-8 — the
/// readers report those as encoding errors when they decode the bytes.
#[inline]
pub(crate) fn decode_at(b: &[u8], i: usize) -> Option<(u32, usize)> {
    let c0 = b[i];
    let (len, init) = match c0 {
        0xC2..=0xDF => (2, u32::from(c0 & 0x1F)),
        0xE0..=0xEF => (3, u32::from(c0 & 0x0F)),
        0xF0..=0xF4 => (4, u32::from(c0 & 0x07)),
        _ => return None,
    };
    if i + len > b.len() {
        return None;
    }
    let mut v = init;
    for &cb in &b[i + 1..i + len] {
        if cb & 0xC0 != 0x80 {
            return None;
        }
        v = (v << 6) | u32::from(cb & 0x3F);
    }
    let min = match len {
        2 => 0x80,
        3 => 0x800,
        _ => 0x10000,
    };
    if v < min || (0xD800..=0xDFFF).contains(&v) || v > 0x10FFFF {
        return None;
    }
    Some((v, len))
}

/// What [`scan_name`] found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct NameScan {
    /// One past the last byte of the name.
    pub end: usize,
    /// The number of colons in it.
    pub colons: usize,
    /// The offset of the first colon, if any.
    pub first_colon: Option<usize>,
}

/// Scans the \[5\] `Name` starting at `b[i]`: the name runs to the first
/// character that is not a `NameChar` (bytes that are not well-formed UTF-8
/// end it too — the caller reports them). Returns `None` when no
/// `NameStartChar` is at `i`.
#[inline]
pub(crate) fn scan_name(b: &[u8], i: usize) -> Option<NameScan> {
    let len = b.len();
    let first = *b.get(i)?;
    let mut k = i;
    // The colons are counted as the name is scanned (a colon is one ASCII
    // byte, and the scan stops at each), not in a second pass over it.
    let mut colons = 0;
    let mut first_colon = None;
    if ASCII_NAME[first as usize] & 1 != 0 {
        if first == b':' {
            colons = 1;
            first_colon = Some(i);
        }
        k += 1;
    } else if first >= 0x80 {
        match decode_at(b, k) {
            Some((cp, n)) if is_name_start(cp) => k += n,
            _ => return None,
        }
    } else {
        return None;
    }
    loop {
        // ASCII name characters other than the colon, the common case, in
        // a tight loop.
        while k < len && ASCII_NAME[b[k] as usize] & 4 != 0 {
            k += 1;
        }
        if k < len {
            let c = b[k];
            if c == b':' {
                if colons == 0 {
                    first_colon = Some(k);
                }
                colons += 1;
                k += 1;
                continue;
            }
            if c >= 0x80 {
                if let Some((cp, n)) = decode_at(b, k) {
                    if is_name_char(cp) {
                        k += n;
                        continue;
                    }
                }
            }
        }
        break;
    }
    Some(NameScan {
        end: k,
        colons,
        first_colon,
    })
}

/// Whether `b` is exactly one \[5\] `Name`.
pub(crate) fn is_name(b: &[u8]) -> bool {
    matches!(scan_name(b, 0), Some(s) if s.end == b.len())
}

/// The offset of the first character in `b` (well-formed UTF-8, or bytes the
/// reader will refuse as such) that is not a \[2\] `Char`: a C0 control other
/// than tab, line feed and carriage return, or U+FFFE / U+FFFF (surrogates
/// cannot occur in well-formed UTF-8).
///
/// One pass: blocks of 32 bytes are tested with a branch-free predicate the
/// compiler vectorizes; only a block that may hold one is looked at byte by
/// byte (`0xEF` also starts other characters of U+F000–U+FFFF).
#[inline]
pub(crate) fn find_non_char(b: &[u8]) -> Option<usize> {
    if b.len() < 32 {
        let mut flag = 0u8;
        for &c in b {
            flag |= NON_CHAR_SUSPECT[c as usize];
        }
        return if flag != 0 {
            find_non_char_slow(b, 0, b.len())
        } else {
            None
        };
    }
    let mut i = 0;
    let (chunks, rem) = b.as_chunks::<32>();
    for chunk in chunks {
        let mut flag = false;
        for &c in chunk {
            flag |= ((c < 0x20) & (c != b'\t') & (c != b'\n') & (c != b'\r')) | (c == 0xEF);
        }
        if flag {
            if let Some(pos) = find_non_char_slow(b, i, i + 32) {
                return Some(pos);
            }
        }
        i += 32;
    }
    if !rem.is_empty() {
        let mut flag = 0u8;
        for &c in rem {
            flag |= NON_CHAR_SUSPECT[c as usize];
        }
        if flag != 0 {
            return find_non_char_slow(b, i, b.len());
        }
    }
    None
}

#[cold]
#[inline(never)]
fn find_non_char_slow(b: &[u8], start: usize, end: usize) -> Option<usize> {
    for j in start..end {
        let c = b[j];
        if c < 0x20 {
            if c != b'\t' && c != b'\n' && c != b'\r' {
                return Some(j);
            }
        } else if c == 0xEF
            && j + 2 < b.len()
            && b[j + 1] == 0xBF
            && (b[j + 2] == 0xBE || b[j + 2] == 0xBF)
        {
            return Some(j);
        }
    }
    None
}

/// The first character of `b` that XML 1.1 does not allow raw: a C0 control
/// other than tab, line feed and carriage return, U+007F–U+0084,
/// U+0086–U+009F (\[2a\] `RestrictedChar`), U+FFFE, U+FFFF.
pub(crate) fn find_non_char11(b: &[u8]) -> Option<usize> {
    let mut j = 0;
    while j < b.len() {
        match b[j] {
            b'\t' | b'\n' | b'\r' => {}
            0..=0x1F | 0x7F => return Some(j),
            0xC2 if matches!(b.get(j + 1), Some(0x80..=0x84 | 0x86..=0x9F)) => return Some(j),
            0xEF if b.get(j + 1) == Some(&0xBF) && matches!(b.get(j + 2), Some(0xBE | 0xBF)) => {
                return Some(j)
            }
            _ => {}
        }
        j += 1;
    }
    None
}

/// The offset of the first byte of `b` that does not belong to well-formed
/// UTF-8 (XML 1.0 §4.3.3), if any.
#[inline]
pub(crate) fn find_bad_utf8(b: &[u8]) -> Option<usize> {
    if b.is_ascii() {
        return None;
    }
    std::str::from_utf8(b).err().map(|e| e.valid_up_to())
}

/// The code point of a character reference's digits (`65`, `x41`, without
/// `&#` and `;`), any number of them, saturating above U+10FFFF; `None` when
/// they are not \[66\] `CharRef` digits (none, or a non-digit).
pub(crate) fn char_ref_value(digits: &[u8]) -> Option<u32> {
    let (hex, digits) = match digits.first() {
        Some(b'x') => (true, &digits[1..]),
        _ => (false, digits),
    };
    if digits.is_empty() {
        return None;
    }
    let mut v: u32 = 0;
    for &d in digits {
        let n = match d {
            b'0'..=b'9' => u32::from(d - b'0'),
            b'a'..=b'f' if hex => u32::from(d - b'a' + 10),
            b'A'..=b'F' if hex => u32::from(d - b'A' + 10),
            _ => return None,
        };
        v = (v * if hex { 16 } else { 10 } + n).min(0x11_0000);
    }
    Some(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn char_class() {
        for c in [
            0x9, 0xA, 0xD, 0x20, 0xD7FF, 0xE000, 0xFFFD, 0x10000, 0x10FFFF,
        ] {
            assert!(is_char(c), "{c:#X}");
        }
        for c in [
            0, 1, 8, 0xB, 0xC, 0xE, 0x1F, 0xD800, 0xDFFF, 0xFFFE, 0xFFFF, 0x110000,
        ] {
            assert!(!is_char(c), "{c:#X}");
        }
    }

    #[test]
    fn names() {
        assert!(is_name(b"a"));
        assert!(is_name(b":a"));
        assert!(is_name("é·ü.r-1_x".as_bytes()));
        assert!(is_name("a\u{300}\u{203F}".as_bytes()));
        assert!(is_name("\u{10000}".as_bytes()));
        assert!(!is_name(b""));
        assert!(!is_name(b"1a"));
        assert!(!is_name(b"-a"));
        assert!(!is_name("\u{B7}a".as_bytes()));
        assert!(!is_name(b"a/b"));
        assert!(!is_name(b"a\"b"));
        assert!(!is_name("a\u{F0000}".as_bytes()));
        let s = scan_name(b"a:b:c d", 0).unwrap();
        assert_eq!(
            s,
            NameScan {
                end: 5,
                colons: 2,
                first_colon: Some(1)
            }
        );
    }

    /// The colons a scan reports are those of the name it found: their
    /// number and the offset of the first, wherever the name starts.
    #[test]
    fn scan_name_reports_the_colons_of_the_name() {
        let pieces: [&[u8]; 12] = [
            b":",
            b"a",
            b"B",
            b"-",
            b".",
            b"7",
            b"_",
            b" ",
            b"=",
            "é".as_bytes(),
            "\u{300}".as_bytes(),
            b"\xFF",
        ];
        let mut seed = 0x9E37_79B9_7F4A_7C15u64;
        let mut next = |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n as u64) as usize
        };
        for _ in 0..20_000 {
            let mut b = Vec::new();
            for _ in 0..next(12) {
                b.extend_from_slice(pieces[next(pieces.len())]);
            }
            for i in 0..=b.len() {
                let Some(found) = scan_name(&b, i) else {
                    continue;
                };
                let name = &b[i..found.end];
                assert_eq!(found.colons, name.iter().filter(|&&c| c == b':').count());
                assert_eq!(
                    found.first_colon,
                    name.iter().position(|&c| c == b':').map(|p| i + p)
                );
            }
        }
    }

    /// A name ends where a scan that takes one character at a time ends it,
    /// wherever it starts, and there is a name only where a `NameStartChar`
    /// is: over names of ASCII and other characters, and bytes that are not
    /// UTF-8.
    #[test]
    fn scan_name_ends_where_a_scan_by_character_ends() {
        // The length of the name character at `k` (a name start character
        // if `start`), or none.
        fn name_char_at(b: &[u8], k: usize, start: bool) -> Option<usize> {
            let (c, n) = if b[k] < 0x80 {
                (u32::from(b[k]), 1)
            } else {
                decode_at(b, k)?
            };
            let is = if start {
                is_name_start(c)
            } else {
                is_name_char(c)
            };
            is.then_some(n)
        }
        let pieces: [&[u8]; 16] = [
            b":",
            b"a",
            b"Zz",
            b"-",
            b".",
            b"7",
            b"_",
            b" ",
            b"=",
            b"\x7F",
            "\u{e9}".as_bytes(),
            "\u{b7}".as_bytes(),
            "\u{300}".as_bytes(),
            "\u{d7}".as_bytes(),
            "\u{10000}".as_bytes(),
            b"\xFF",
        ];
        let mut seed = 0xD1B5_4A32_D192_ED03u64;
        let mut next = |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n as u64) as usize
        };
        let mut names = 0;
        for _ in 0..20_000 {
            let mut b = Vec::new();
            for _ in 0..next(14) {
                b.extend_from_slice(pieces[next(pieces.len())]);
            }
            for i in 0..=b.len() {
                let want = (i < b.len())
                    .then(|| name_char_at(&b, i, true))
                    .flatten()
                    .map(|n| {
                        let mut k = i + n;
                        while k < b.len() {
                            match name_char_at(&b, k, false) {
                                Some(n) => k += n,
                                None => break,
                            }
                        }
                        k
                    });
                assert_eq!(scan_name(&b, i).map(|s| s.end), want, "{b:?} at {i}");
                names += usize::from(want.is_some());
            }
        }
        assert!(names > 20_000, "{names}");
    }

    /// The scan by blocks finds the character that a scan by byte finds: over
    /// 40,000 inputs of every length up to some 200 bytes, with a control
    /// character, U+FFFE or U+FFFF at every place of a block, of the rest and
    /// across their ends, and with bytes that are not UTF-8.
    #[test]
    fn find_non_char_agrees_with_a_scan_by_byte() {
        let clean: [&[u8]; 9] = [
            b"a",
            b"a",
            b"bcdefgh",
            b" ",
            b"\t\n\r",
            "\u{e9}".as_bytes(),
            "\u{20ac}".as_bytes(),
            "\u{f000}".as_bytes(),
            "\u{fffd}".as_bytes(),
        ];
        let other: [&[u8]; 14] = [
            b"\x00",
            b"\x08",
            b"\x0B",
            b"\x0C",
            b"\x0E",
            b"\x1F",
            b"\x7F",
            "\u{fffe}".as_bytes(),
            "\u{ffff}".as_bytes(),
            "\u{1f600}".as_bytes(),
            b"\xEF",
            b"\xEF\xBF",
            b"\xBF\xBE",
            b"\xFF",
        ];
        let mut seed = 0x2545_F491_4F6C_DD1Du64;
        let mut next = |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n as u64) as usize
        };
        let (mut found, mut none) = (0, 0);
        for _ in 0..40_000 {
            let mut b = Vec::new();
            for _ in 0..next(60) {
                b.extend_from_slice(clean[next(clean.len())]);
            }
            for _ in 0..next(4) {
                b.extend_from_slice(other[next(other.len())]);
                b.extend_from_slice(clean[next(clean.len())]);
            }
            let want = (0..b.len()).find(|&j| {
                matches!(b[j], 0..=0x08 | 0x0B | 0x0C | 0x0E..=0x1F)
                    || b[j..].starts_with(b"\xEF\xBF\xBE")
                    || b[j..].starts_with(b"\xEF\xBF\xBF")
            });
            assert_eq!(find_non_char(&b), want, "{b:?}");
            match want {
                Some(_) => found += 1,
                None => none += 1,
            }
        }
        assert!(found > 10_000 && none > 10_000, "{found} {none}");
    }

    #[test]
    fn non_chars() {
        assert_eq!(find_non_char(b"abc\t\n\r"), None);
        assert_eq!(
            find_non_char("\u{FFFD}\u{FEFF}\u{F000}\u{10FFFF}".as_bytes()),
            None
        );
        assert_eq!(find_non_char(b"ab\x01"), Some(2));
        assert_eq!(find_non_char("ab\u{FFFE}".as_bytes()), Some(2));
        assert_eq!(find_non_char("ab\u{FFFF}".as_bytes()), Some(2));
        let mut long = "x".repeat(100);
        long.push('\u{B}');
        assert_eq!(find_non_char(long.as_bytes()), Some(100));
        let long = format!("{}\n{}\u{0}", " ".repeat(40), "y".repeat(40));
        assert_eq!(find_non_char(long.as_bytes()), Some(81));
    }

    #[test]
    fn char_refs() {
        assert_eq!(char_ref_value(b"65"), Some(65));
        assert_eq!(char_ref_value(b"x41"), Some(65));
        assert_eq!(char_ref_value(b"000000000001"), Some(1));
        assert_eq!(char_ref_value(b"x0000000000001"), Some(1));
        assert_eq!(char_ref_value(b"99999999999999999999"), Some(0x11_0000));
        assert_eq!(char_ref_value(b""), None);
        assert_eq!(char_ref_value(b"x"), None);
        assert_eq!(char_ref_value(b"X41"), None);
        assert_eq!(char_ref_value(b"12a"), None);
        assert_eq!(char_ref_value(b"xFFFE"), Some(0xFFFE));
    }
}
