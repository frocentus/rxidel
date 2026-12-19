//! Lazy lexer for XPath/XQuery with Xidel extensions.

#[derive(Clone, Debug, PartialEq)]
pub enum Tok {
    Name(String),
    Number(String),
    String(String),
    ExtString(String),
    LParen,
    RParen,
    LBracket,
    RBracket,
    LBrace,
    RBrace,
    Dollar,
    Comma,
    Semicolon,
    Slash,
    SlashSlash,
    Dot,
    DotDot,
    At,
    Colon,
    ColonColon,
    Assign,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    LtLt,
    GtGt,
    Plus,
    Minus,
    Star,
    Pipe,
    DoublePipe,
    Bang,
    Question,
    Arrow,
    Hash,
    Eof,
}

impl Tok {
    pub fn name(&self) -> Option<&str> {
        match self {
            Tok::Name(n) => Some(n),
            _ => None,
        }
    }

    pub fn is_name(&self, s: &str) -> bool {
        matches!(self, Tok::Name(n) if n == s)
    }

    pub fn describe(&self) -> String {
        match self {
            Tok::Name(n) => format!("name `{}`", n),
            Tok::Number(n) => format!("number `{}`", n),
            Tok::String(_) => "string literal".into(),
            Tok::ExtString(_) => "extended string literal".into(),
            Tok::Eof => "end of input".into(),
            other => format!("`{}`", other.symbol()),
        }
    }

    pub fn symbol(&self) -> &'static str {
        match self {
            Tok::LParen => "(",
            Tok::RParen => ")",
            Tok::LBracket => "[",
            Tok::RBracket => "]",
            Tok::LBrace => "{",
            Tok::RBrace => "}",
            Tok::Dollar => "$",
            Tok::Comma => ",",
            Tok::Semicolon => ";",
            Tok::Slash => "/",
            Tok::SlashSlash => "//",
            Tok::Dot => ".",
            Tok::DotDot => "..",
            Tok::At => "@",
            Tok::Colon => ":",
            Tok::ColonColon => "::",
            Tok::Assign => ":=",
            Tok::Eq => "=",
            Tok::Ne => "!=",
            Tok::Lt => "<",
            Tok::Le => "<=",
            Tok::Gt => ">",
            Tok::Ge => ">=",
            Tok::LtLt => "<<",
            Tok::GtGt => ">>",
            Tok::Plus => "+",
            Tok::Minus => "-",
            Tok::Star => "*",
            Tok::Pipe => "|",
            Tok::DoublePipe => "||",
            Tok::Bang => "!",
            Tok::Question => "?",
            Tok::Arrow => "=>",
            Tok::Hash => "#",
            Tok::Name(_) => "name",
            Tok::Number(_) => "number",
            Tok::String(_) => "string",
            Tok::ExtString(_) => "extended string",
            Tok::Eof => "end of input",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Token {
    pub kind: Tok,
    pub start: usize,
    pub end: usize,
}

fn is_name_start(ch: char) -> bool {
    ch == '_' || ch.is_alphabetic()
}

fn is_name_char(ch: char) -> bool {
    ch == '_' || ch == '-' || ch.is_alphanumeric()
}

/// Tokenize one token starting at byte offset `pos`.
pub fn tokenize_at(src: &str, pos: usize) -> Result<Token, String> {
    let bytes = src.as_bytes();
    let len = bytes.len();
    let mut i = pos;
    // Skip whitespace and XPath comments.
    loop {
        while i < len {
            let ch = next_char(src, i);
            if ch.is_whitespace() {
                i += ch.len_utf8();
            } else {
                break;
            }
        }
        if src[i..].starts_with("(:") {
            let mut depth = 1usize;
            i += 2;
            while i < len && depth > 0 {
                if src[i..].starts_with("(:") {
                    depth += 1;
                    i += 2;
                } else if src[i..].starts_with(":)") {
                    depth -= 1;
                    i += 2;
                } else {
                    let ch = next_char(src, i);
                    i += ch.len_utf8();
                }
            }
            if depth > 0 {
                return Err("unterminated XPath comment `(: ... :)`".into());
            }
            continue;
        }
        break;
    }
    if i >= len {
        return Ok(Token {
            kind: Tok::Eof,
            start: len,
            end: len,
        });
    }
    let start = i;
    let ch = next_char(src, i);

    // Extended strings: x"..." or x'...'
    if (ch == 'x' || ch == 'X') && i + 1 < len {
        let nxt = bytes[i + 1] as char;
        if nxt == '"' || nxt == '\'' {
            let (content, end) = scan_string(src, i + 1, nxt)?;
            return Ok(Token {
                kind: Tok::ExtString(content),
                start,
                end,
            });
        }
    }

    if ch == '"' || ch == '\'' {
        let (content, end) = scan_string(src, i, ch)?;
        return Ok(Token {
            kind: Tok::String(content),
            start,
            end,
        });
    }

    if ch.is_ascii_digit() || (ch == '.' && i + 1 < len && (bytes[i + 1] as char).is_ascii_digit()) {
        let mut j = i;
        if ch == '.' {
            j += 1;
            while j < len && (bytes[j] as char).is_ascii_digit() {
                j += 1;
            }
        } else {
            while j < len && (bytes[j] as char).is_ascii_digit() {
                j += 1;
            }
            if j < len && bytes[j] == b'.' {
                j += 1;
                while j < len && (bytes[j] as char).is_ascii_digit() {
                    j += 1;
                }
            }
        }
        if j < len && (bytes[j] == b'e' || bytes[j] == b'E') {
            let mut k = j + 1;
            if k < len && (bytes[k] == b'+' || bytes[k] == b'-') {
                k += 1;
            }
            let digit_start = k;
            while k < len && (bytes[k] as char).is_ascii_digit() {
                k += 1;
            }
            if k > digit_start {
                j = k;
            }
        }
        return Ok(Token {
            kind: Tok::Number(src[i..j].to_string()),
            start,
            end: j,
        });
    }

    if is_name_start(ch) {
        let mut j = i + ch.len_utf8();
        while j < len {
            let c = next_char(src, j);
            if is_name_char(c) {
                j += c.len_utf8();
            } else {
                break;
            }
        }
        return Ok(Token {
            kind: Tok::Name(src[i..j].to_string()),
            start,
            end: j,
        });
    }

    // Two/three character operators.
    let rest = &src[i..];
    let two = |s: &str| rest.starts_with(s);
    let (kind, adv) = if two("//") {
        (Tok::SlashSlash, 2)
    } else if two("..") {
        (Tok::DotDot, 2)
    } else if two("::") {
        (Tok::ColonColon, 2)
    } else if two(":=") {
        (Tok::Assign, 2)
    } else if two("=>") {
        (Tok::Arrow, 2)
    } else if two("||") {
        (Tok::DoublePipe, 2)
    } else if two("!=") {
        (Tok::Ne, 2)
    } else if two("<=") {
        (Tok::Le, 2)
    } else if two(">=") {
        (Tok::Ge, 2)
    } else if two("<<") {
        (Tok::LtLt, 2)
    } else if two(">>") {
        (Tok::GtGt, 2)
    } else {
        let k = match ch {
            '(' => Tok::LParen,
            ')' => Tok::RParen,
            '[' => Tok::LBracket,
            ']' => Tok::RBracket,
            '{' => Tok::LBrace,
            '}' => Tok::RBrace,
            '$' => Tok::Dollar,
            ',' => Tok::Comma,
            ';' => Tok::Semicolon,
            '/' => Tok::Slash,
            '.' => Tok::Dot,
            '@' => Tok::At,
            ':' => Tok::Colon,
            '=' => Tok::Eq,
            '<' => Tok::Lt,
            '>' => Tok::Gt,
            '+' => Tok::Plus,
            '-' => Tok::Minus,
            '*' => Tok::Star,
            '|' => Tok::Pipe,
            '!' => Tok::Bang,
            '?' => Tok::Question,
            '#' => Tok::Hash,
            _ => {
                return Err(format!(
                    "unexpected character `{}` at byte {} in expression",
                    ch, i
                ))
            }
        };
        (k, ch.len_utf8())
    };
    Ok(Token {
        kind,
        start,
        end: i + adv,
    })
}

fn next_char(src: &str, pos: usize) -> char {
    src[pos..].chars().next().unwrap_or('\0')
}

/// Scan a string literal starting at the quote at `pos`; doubled quotes are
/// unescaped. Returns the content and the byte offset after the closing quote.
fn scan_string(src: &str, pos: usize, quote: char) -> Result<(String, usize), String> {
    let mut out = String::new();
    let mut i = pos + quote.len_utf8();
    let bytes = src.as_bytes();
    while i < bytes.len() {
        let ch = next_char(src, i);
        if ch == quote {
            if i + 1 < bytes.len() && bytes[i + 1] as char == quote {
                out.push(quote);
                i += 2;
            } else {
                return Ok((out, i + 1));
            }
        } else {
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    Err("unterminated string literal in expression".into())
}

/// Find the matching closing brace for the `{` at `open` (byte index).
/// Handles nested braces, string literals and XPath comments.
pub fn find_matching_brace(src: &str, open: usize) -> Result<usize, String> {
    let bytes = src.as_bytes();
    if bytes.get(open) != Some(&b'{') {
        return Err("expected `{`".into());
    }
    let mut i = open + 1;
    let mut depth = 1usize;
    while i < bytes.len() {
        // comments
        if src[i..].starts_with("(:") {
            let mut cdep = 1;
            i += 2;
            while i < bytes.len() && cdep > 0 {
                if src[i..].starts_with("(:") {
                    cdep += 1;
                    i += 2;
                } else if src[i..].starts_with(":)") {
                    cdep -= 1;
                    i += 2;
                } else {
                    i += next_char(src, i).len_utf8();
                }
            }
            continue;
        }
        let ch = next_char(src, i);
        if ch == '"' || ch == '\'' {
            // skip string literal
            i += 1;
            while i < bytes.len() {
                let c = next_char(src, i);
                if c == ch {
                    if i + 1 < bytes.len() && bytes[i + 1] as char == ch {
                        i += 2;
                    } else {
                        i += 1;
                        break;
                    }
                } else {
                    i += c.len_utf8();
                }
            }
            continue;
        }
        if ch == '{' {
            depth += 1;
        } else if ch == '}' {
            depth -= 1;
            if depth == 0 {
                return Ok(i);
            }
        }
        i += ch.len_utf8();
    }
    Err("unbalanced `{ ... }` in expression".into())
}
