// SPDX-License-Identifier: Apache-2.0

/// quick-xml reports byte offsets. Advance from the last tag so even a
/// single-line document needs only one pass to count Unicode columns.
#[derive(Default)]
pub(crate) struct Position {
    offset: usize,
    line: usize,
    column: usize,
}

impl Position {
    pub(crate) fn at(&mut self, source: &str, offset: usize) -> (usize, usize) {
        let mut end = offset.min(source.len());
        while !source.is_char_boundary(end) {
            end += 1;
        }
        // A syntax error may point back to the start of a malformed tag.
        if end < self.offset {
            *self = Self::default();
        }
        for ch in source[self.offset..end].chars() {
            if ch == '\n' {
                self.line += 1;
                self.column = 0;
            } else {
                self.column += 1;
            }
        }
        self.offset = end;
        (self.line + 1, self.column + 1)
    }

    pub(crate) fn tag(&mut self, source: &str, before: usize, after: usize) -> (usize, usize) {
        let leading = source[before..after].find('<').unwrap_or(0);
        self.at(source, before + leading)
    }
}

#[test]
fn tracks_utf8_columns_crlf_and_earlier_error_offsets() {
    let s = "甲🌳 <a/>\r\n  <b/>";
    let mut pos = Position::default();
    assert_eq!(pos.tag(s, 0, s.len()), (1, 4));
    assert_eq!(pos.tag(s, s.find('\n').unwrap(), s.len()), (2, 3));
    assert_eq!(pos.at(s, 3), (1, 2));
}
