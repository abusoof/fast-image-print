//! The "which pictures" text field: `1-3, 5, 8-`.

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RangeError {
    /// Something other than numbers, dashes and commas.
    Syntax,
    /// A number that no picture has.
    NoSuch(usize),
}

/// Which of `count` pictures the text names. Empty text names none.
pub fn parse(text: &str, count: usize) -> Result<Vec<bool>, RangeError> {
    let mut chosen = vec![false; count];
    let mut tokens = tokens(text)?.into_iter().peekable();
    while let Some(token) = tokens.next() {
        let (from, to) = match token {
            Token::Comma => continue,
            Token::Number(from) => match tokens.next_if_eq(&Token::Dash) {
                None => (from, from),
                Some(_) => match tokens.next_if(|t| matches!(t, Token::Number(_))) {
                    Some(Token::Number(to)) => (from, to),
                    _ => (from, count.max(from)),
                },
            },
            Token::Dash => match tokens.next() {
                Some(Token::Number(to)) => (1, to),
                _ => return Err(RangeError::Syntax),
            },
        };
        if tokens.peek() == Some(&Token::Dash) {
            return Err(RangeError::Syntax);
        }
        for number in [from, to] {
            if number == 0 || number > count {
                return Err(RangeError::NoSuch(number));
            }
        }
        chosen[from.min(to) - 1..from.max(to)].fill(true);
    }
    Ok(chosen)
}

#[derive(PartialEq)]
enum Token {
    Number(usize),
    Dash,
    Comma,
}

fn tokens(text: &str) -> Result<Vec<Token>, RangeError> {
    let mut found = Vec::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if let Some(first) = digit(c) {
            let mut number = first;
            while let Some(next) = chars.peek().copied().and_then(digit) {
                number = number.saturating_mul(10).saturating_add(next);
                chars.next();
            }
            found.push(Token::Number(number));
        } else if matches!(c, '-' | '‐' | '‑' | '–' | '—' | '−' | 'ـ') {
            found.push(Token::Dash);
        } else if matches!(c, ',' | '،' | ';' | '؛') {
            found.push(Token::Comma);
        } else if !c.is_whitespace() {
            return Err(RangeError::Syntax);
        }
    }
    Ok(found)
}

/// Western, Arabic and Persian digits.
fn digit(c: char) -> Option<usize> {
    let zero = match c {
        '0'..='9' => '0',
        '٠'..='٩' => '٠',
        '۰'..='۹' => '۰',
        _ => return None,
    };
    Some(c as usize - zero as usize)
}

/// The shortest text for a selection.
pub fn format(chosen: &[bool]) -> String {
    let mut spans: Vec<(usize, usize)> = Vec::new();
    for number in (1..=chosen.len()).filter(|n| chosen[n - 1]) {
        match spans.last_mut() {
            Some((_, end)) if *end + 1 == number => *end = number,
            _ => spans.push((number, number)),
        }
    }
    let texts: Vec<String> = spans.iter().map(|(a, b)| if a == b { a.to_string() } else { format!("{a}-{b}") }).collect();
    texts.join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn numbers(text: &str, count: usize) -> Result<Vec<usize>, RangeError> {
        Ok(parse(text, count)?.iter().enumerate().filter(|(_, on)| **on).map(|(i, _)| i + 1).collect())
    }

    #[test]
    fn single_numbers_and_spans() {
        assert_eq!(numbers("1-3, 5", 6), Ok(vec![1, 2, 3, 5]));
        assert_eq!(numbers("4", 6), Ok(vec![4]));
        assert_eq!(numbers("5,1,5", 6), Ok(vec![1, 5]));
    }

    #[test]
    fn open_ended_spans_reach_the_ends() {
        assert_eq!(numbers("4-", 6), Ok(vec![4, 5, 6]));
        assert_eq!(numbers("-2", 6), Ok(vec![1, 2]));
    }

    #[test]
    fn backward_spans_work() {
        assert_eq!(numbers("4-2", 6), Ok(vec![2, 3, 4]));
    }

    #[test]
    fn arabic_digits_and_separators_parse() {
        assert_eq!(numbers("١-٣، ٥", 6), Ok(vec![1, 2, 3, 5]));
        assert_eq!(numbers("۲ – ۴؛ 6", 6), Ok(vec![2, 3, 4, 6]));
    }

    #[test]
    fn loose_spacing_and_trailing_commas_are_fine() {
        assert_eq!(numbers("  2 ,, 3 , ", 6), Ok(vec![2, 3]));
        assert_eq!(numbers("1 3", 6), Ok(vec![1, 3]));
        assert_eq!(numbers("", 6), Ok(vec![]));
    }

    #[test]
    fn bad_text_is_rejected() {
        for text in ["a", "1-2-3", "-", "1.5", "1+2"] {
            assert_eq!(parse(text, 6), Err(RangeError::Syntax), "{text}");
        }
        assert_eq!(parse("7", 6), Err(RangeError::NoSuch(7)));
        assert_eq!(parse("0", 6), Err(RangeError::NoSuch(0)));
        assert_eq!(parse("2-9", 6), Err(RangeError::NoSuch(9)));
        assert_eq!(parse("99999999999999999999999", 6), Err(RangeError::NoSuch(usize::MAX)));
    }

    #[test]
    fn selection_round_trips() {
        let mut dice = 12345u64;
        for count in [1, 2, 7, 50] {
            for _ in 0..40 {
                let chosen: Vec<bool> = (0..count)
                    .map(|_| {
                        dice = dice.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                        dice >> 63 == 1
                    })
                    .collect();
                assert_eq!(parse(&format(&chosen), count), Ok(chosen));
            }
        }
    }

    #[test]
    fn format_is_short() {
        assert_eq!(format(&[true; 50]), "1-50");
        assert_eq!(format(&[true, true, false, true]), "1-2, 4");
        assert_eq!(format(&[false; 3]), "");
        assert_eq!(format(&[]), "");
    }
}
