//!
//! https://tools.ietf.org/html/rfc8970
//!
//! IMAP4 Extension: Message Preview Generation
//!

use std::borrow::Cow;

use nom::{
    branch::alt,
    bytes::streaming::{escaped, tag_no_case, take_while1},
    character::streaming::{char, one_of},
    combinator::map,
    sequence::{delimited, preceded},
    IResult,
};

use crate::{
    parser::core::{literal, nil},
    types::*,
};

// [RFC8970 - 6. Formal Syntax - msg-att-static](https://tools.ietf.org/html/rfc8970#section-6)
// "PREVIEW" SP nstring
//
// The text itself: a quoted string's escapes are taken out. It is UTF-8 (section 3), which
// some servers send quoted: `quoted` would take only 7-bit text.
pub(crate) fn msg_att_preview(i: &[u8]) -> IResult<&[u8], AttributeValue<'_>> {
    let text = alt((
        map(nil, |_| None),
        map(quoted_utf8, |q| Some(unescape(q))),
        map(literal, |l| Some(Cow::Borrowed(l))),
    ));
    map(preceded(tag_no_case("PREVIEW "), text), AttributeValue::Preview)(i)
}

/// `quoted`, with 8-bit bytes in it too.
fn quoted_utf8(i: &[u8]) -> IResult<&[u8], &[u8]> {
    delimited(
        char('"'),
        escaped(
            take_while1(|b| !matches!(b, b'"' | b'\\' | b'\r' | b'\n' | 0)),
            '\\',
            one_of("\\\""),
        ),
        char('"'),
    )(i)
}

/// A quoted string's text: `\"` and `\\` are `"` and `\`.
fn unescape(quoted: &[u8]) -> Cow<'_, [u8]> {
    if !quoted.contains(&b'\\') {
        return Cow::Borrowed(quoted);
    }
    let mut text = Vec::with_capacity(quoted.len());
    let mut bytes = quoted.iter();
    while let Some(&byte) = bytes.next() {
        text.push(if byte == b'\\' {
            *bytes.next().unwrap_or(&byte)
        } else {
            byte
        });
    }
    Cow::Owned(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_preview() {
        assert_eq!(
            msg_att_preview(b"PREVIEW \"Lunch at noon?\")"),
            Ok((
                &b")"[..],
                AttributeValue::Preview(Some(Cow::Borrowed(b"Lunch at noon?")))
            ))
        );
        assert_eq!(
            msg_att_preview(b"PREVIEW \"say \\\"hi\\\" \\\\o/\")"),
            Ok((
                &b")"[..],
                AttributeValue::Preview(Some(Cow::Owned(b"say \"hi\" \\o/".to_vec())))
            ))
        );
        assert_eq!(
            msg_att_preview(b"PREVIEW {5}\r\nhello)"),
            Ok((&b")"[..], AttributeValue::Preview(Some(Cow::Borrowed(b"hello")))))
        );
        assert_eq!(
            msg_att_preview("PREVIEW \"Café\")".as_bytes()),
            Ok((
                &b")"[..],
                AttributeValue::Preview(Some(Cow::Borrowed("Café".as_bytes())))
            ))
        );
        assert_eq!(
            msg_att_preview(b"PREVIEW \"\")"),
            Ok((&b")"[..], AttributeValue::Preview(Some(Cow::Borrowed(b"")))))
        );
        assert_eq!(
            msg_att_preview(b"PREVIEW NIL)"),
            Ok((&b")"[..], AttributeValue::Preview(None)))
        );
    }
}
