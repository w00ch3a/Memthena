//! PyYAML `safe_dump(allow_unicode=True, default_flow_style=False, sort_keys=False, width=1000)`.
//! OKF retire, move, and migration rewrite records through that dump, so the
//! bytes have to match.

use crate::frontmatter::FieldValue;
use regex::Regex;
use std::sync::OnceLock;

const WIDTH: usize = 1000;
const INDENT: usize = 2;

pub fn safe_dump(fields: &[(String, FieldValue)]) -> String {
    let mut emit = Emitter { out: String::new(), column: 0 };
    emit.mapping(fields, 0, true);
    if !emit.out.ends_with('\n') {
        emit.out.push('\n');
    }
    emit.out
}

struct Emitter {
    out: String,
    column: usize,
}

impl Emitter {
    fn mapping(&mut self, fields: &[(String, FieldValue)], indent: usize, root: bool) {
        if fields.is_empty() {
            if !root {
                self.write("{}");
            }
            return;
        }
        for (index, (key, value)) in fields.iter().enumerate() {
            if index > 0 || !root {
                if index == 0 && self.out.ends_with('\n') {
                    self.indent(indent);
                } else {
                    self.newline_indent(indent);
                }
            }
            if simple_key(key) {
                self.scalar(key, indent + INDENT, true);
                self.out.push(':');
                self.column += 1;
                self.value(value, indent, true);
            } else {
                self.write("? ");
                self.scalar(key, indent + INDENT, false);
                self.newline_indent(indent);
                self.out.push(':');
                self.column += 1;
                self.value(value, indent, true);
            }
        }
    }

    fn value(&mut self, value: &FieldValue, indent: usize, mapping_value: bool) {
        match value {
            FieldValue::Null => self.write(" null"),
            FieldValue::Bool(true) => self.write(" true"),
            FieldValue::Bool(false) => self.write(" false"),
            FieldValue::Int(n) => {
                self.out.push(' ');
                self.column += 1;
                self.write(&n.to_string());
            }
            FieldValue::Real(text) => {
                self.out.push(' ');
                self.column += 1;
                self.write(&python_float(text));
            }
            FieldValue::Text(text) => {
                self.out.push(' ');
                self.column += 1;
                self.scalar(text, indent + INDENT, false);
            }
            FieldValue::List(items) if items.is_empty() => self.write(" []"),
            FieldValue::Map(fields) if fields.is_empty() => self.write(" {}"),
            FieldValue::List(items) => {
                self.out.push('\n');
                self.column = 0;
                let child = if mapping_value { indent } else { indent + INDENT };
                self.sequence(items, child, false);
            }
            FieldValue::Map(fields) => {
                self.out.push('\n');
                self.column = 0;
                self.mapping(fields, indent + INDENT, false);
            }
        }
    }

    fn sequence(&mut self, items: &[FieldValue], indent: usize, inline: bool) {
        for (index, item) in items.iter().enumerate() {
            if index > 0 || !inline {
                if index > 0 || !self.out.ends_with('\n') && !inline {
                    if index > 0 {
                        self.out.push('\n');
                        self.column = 0;
                    }
                }
                if index > 0 || !inline {
                    self.indent(indent);
                }
            }
            self.out.push('-');
            self.column += 1;
            match item {
                FieldValue::Map(fields) if !fields.is_empty() => {
                    self.out.push(' ');
                    self.column += 1;
                    self.mapping_after_dash(fields, indent + INDENT);
                }
                FieldValue::List(inner) if !inner.is_empty() => {
                    self.out.push(' ');
                    self.column += 1;
                    self.sequence(inner, indent + INDENT, true);
                }
                other => self.value(other, indent, false),
            }
        }
    }

    fn mapping_after_dash(&mut self, fields: &[(String, FieldValue)], indent: usize) {
        for (index, (key, value)) in fields.iter().enumerate() {
            if index > 0 {
                self.newline_indent(indent);
            }
            if simple_key(key) {
                self.scalar(key, indent + INDENT, true);
                self.out.push(':');
                self.column += 1;
                self.value(value, indent, true);
            } else {
                self.write("? ");
                self.scalar(key, indent + INDENT, false);
                self.newline_indent(indent);
                self.out.push(':');
                self.column += 1;
                self.value(value, indent, true);
            }
        }
    }

    fn scalar(&mut self, text: &str, cont_indent: usize, simple_key: bool) {
        match scalar_style(text, simple_key) {
            Style::Plain => self.write_plain(text, cont_indent),
            Style::Single => self.write_single(text, cont_indent),
            Style::Double => self.write_double(text, cont_indent),
        }
    }

    fn write_plain(&mut self, text: &str, cont_indent: usize) {
        let chars: Vec<char> = text.chars().collect();
        let mut start = 0;
        let mut index = 0;
        while index <= chars.len() {
            let at_space = index < chars.len() && chars[index] == ' ';
            if index == chars.len() || at_space {
                if start < index {
                    let chunk: String = chars[start..index].iter().collect();
                    self.write(&chunk);
                }
                if index == chars.len() {
                    break;
                }
                let space_start = index;
                while index < chars.len() && chars[index] == ' ' {
                    index += 1;
                }
                if index - space_start == 1 && self.column > WIDTH && space_start != 0 && index != chars.len() {
                    self.newline_indent(cont_indent);
                } else {
                    let spaces: String = chars[space_start..index].iter().collect();
                    self.write(&spaces);
                }
                start = index;
                continue;
            }
            index += 1;
        }
    }

    fn write_single(&mut self, text: &str, cont_indent: usize) {
        self.out.push('\'');
        self.column += 1;
        let chars: Vec<char> = text.chars().collect();
        let mut start = 0;
        let mut end = 0;
        let mut spaces = false;
        let mut breaks = false;
        while end <= chars.len() {
            let ch = chars.get(end).copied();
            if spaces {
                if ch != Some(' ') {
                    if start + 1 == end && self.column > WIDTH && start != 0 && end != chars.len() {
                        self.newline_indent(cont_indent);
                    } else {
                        let chunk: String = chars[start..end].iter().collect();
                        self.write(&chunk);
                    }
                    start = end;
                }
            } else if breaks {
                if !matches!(ch, Some('\n' | '\u{85}' | '\u{2028}' | '\u{2029}')) {
                    if chars.get(start) == Some(&'\n') {
                        self.out.push('\n');
                        self.column = 0;
                    }
                    for br in &chars[start..end] {
                        if *br == '\n' {
                            self.out.push('\n');
                        } else {
                            self.out.push(*br);
                        }
                        self.column = 0;
                    }
                    self.indent(cont_indent);
                    start = end;
                }
            } else if ch.is_none() || matches!(ch, Some(' ' | '\n' | '\u{85}' | '\u{2028}' | '\u{2029}' | '\'')) {
                if start < end {
                    let chunk: String = chars[start..end].iter().collect();
                    self.write(&chunk);
                    start = end;
                }
            }
            if ch == Some('\'') {
                self.write("''");
                start = end + 1;
            }
            if let Some(ch) = ch {
                spaces = ch == ' ';
                breaks = matches!(ch, '\n' | '\u{85}' | '\u{2028}' | '\u{2029}');
            }
            end += 1;
        }
        self.out.push('\'');
        self.column += 1;
    }

    fn write_double(&mut self, text: &str, cont_indent: usize) {
        self.out.push('"');
        self.column += 1;
        let chars: Vec<char> = text.chars().collect();
        let mut start = 0;
        let mut end = 0;
        while end <= chars.len() {
            let ch = chars.get(end).copied();
            let escape = match ch {
                None => true,
                Some(c) => {
                    c == '"'
                        || c == '\\'
                        || c == '\u{85}'
                        || c == '\u{2028}'
                        || c == '\u{2029}'
                        || c == '\u{feff}'
                        || !(('\u{20}'..='\u{7e}').contains(&c)
                            || ('\u{a0}'..='\u{d7ff}').contains(&c)
                            || ('\u{e000}'..='\u{fffd}').contains(&c))
                }
            };
            if escape {
                if start < end {
                    let chunk: String = chars[start..end].iter().collect();
                    self.write(&chunk);
                    start = end;
                }
                if let Some(c) = ch {
                    self.write(&double_escape(c));
                    start = end + 1;
                }
            }
            if end > 0 && end + 1 < chars.len() && (ch == Some(' ') || start >= end) && self.column + (end - start) > WIDTH {
                if start < end {
                    let chunk: String = chars[start..end].iter().collect();
                    self.write(&chunk);
                    start = end;
                }
                self.out.push('\\');
                self.column += 1;
                self.newline_indent(cont_indent);
                if chars.get(start) == Some(&' ') {
                    self.out.push('\\');
                    self.column += 1;
                }
            }
            end += 1;
        }
        self.out.push('"');
        self.column += 1;
    }

    fn write(&mut self, text: &str) {
        self.column += text.chars().count();
        self.out.push_str(text);
    }

    fn indent(&mut self, indent: usize) {
        for _ in 0..indent {
            self.out.push(' ');
        }
        self.column = indent;
    }

    fn newline_indent(&mut self, indent: usize) {
        self.out.push('\n');
        self.indent(indent);
    }
}

fn simple_key(key: &str) -> bool {
    !key.is_empty() && !key.contains('\n') && key.chars().count() < 128
}

enum Style {
    Plain,
    Single,
    Double,
}

fn scalar_style(text: &str, simple_key: bool) -> Style {
    if text.is_empty() {
        return Style::Single;
    }
    let analysis = analyze(text);
    let implicit_str = detected_tag(text) == "str";
    if implicit_str && analysis.block_plain && !analysis.multiline && !(simple_key && analysis.multiline) {
        return Style::Plain;
    }
    if analysis.single && !(simple_key && analysis.multiline) {
        return Style::Single;
    }
    Style::Double
}

struct Analysis {
    multiline: bool,
    block_plain: bool,
    single: bool,
}

fn analyze(scalar: &str) -> Analysis {
    let chars: Vec<char> = scalar.chars().collect();
    let mut block_indicators = scalar.starts_with("---") || scalar.starts_with("...");
    let mut line_breaks = false;
    let mut special = false;
    let mut leading_space = false;
    let mut leading_break = false;
    let mut trailing_space = false;
    let mut trailing_break = false;
    let mut break_space = false;
    let mut space_break = false;
    let mut previous_space = false;
    let mut previous_break = false;
    let followed = |index: usize| index + 1 >= chars.len() || is_break_or_space(chars[index + 1]);
    for (index, ch) in chars.iter().copied().enumerate() {
        if index == 0 {
            if "#,[]{}&*!|>'\"%@`".contains(ch) {
                block_indicators = true;
            }
            if (ch == '?' || ch == ':') && followed(index) {
                block_indicators = true;
            }
            if ch == '-' && followed(index) {
                block_indicators = true;
            }
        } else {
            if ch == ':' && followed(index) {
                block_indicators = true;
            }
            if ch == '#' && is_break_or_space(chars[index - 1]) {
                block_indicators = true;
            }
        }
        if matches!(ch, '\n' | '\u{85}' | '\u{2028}' | '\u{2029}') {
            line_breaks = true;
        }
        if !(ch == '\n' || ('\u{20}'..='\u{7e}').contains(&ch)) {
            let allowed_unicode = ch == '\u{85}'
                || ('\u{a0}'..='\u{d7ff}').contains(&ch)
                || ('\u{e000}'..='\u{fffd}').contains(&ch)
                || ('\u{10000}'..'\u{10ffff}').contains(&ch);
            if !(allowed_unicode && ch != '\u{feff}') {
                special = true;
            }
        }
        if ch == ' ' {
            if index == 0 {
                leading_space = true;
            }
            if index + 1 == chars.len() {
                trailing_space = true;
            }
            if previous_break {
                break_space = true;
            }
            previous_space = true;
            previous_break = false;
        } else if matches!(ch, '\n' | '\u{85}' | '\u{2028}' | '\u{2029}') {
            if index == 0 {
                leading_break = true;
            }
            if index + 1 == chars.len() {
                trailing_break = true;
            }
            if previous_space {
                space_break = true;
            }
            previous_space = false;
            previous_break = true;
        } else {
            previous_space = false;
            previous_break = false;
        }
    }
    let mut block_plain = true;
    let mut single = true;
    if leading_space || leading_break || trailing_space || trailing_break {
        block_plain = false;
    }
    if break_space {
        block_plain = false;
        single = false;
    }
    if space_break || special {
        block_plain = false;
        single = false;
    }
    if line_breaks {
        block_plain = false;
    }
    if block_indicators {
        block_plain = false;
    }
    Analysis {
        multiline: line_breaks,
        block_plain,
        single,
    }
}

fn is_break_or_space(ch: char) -> bool {
    matches!(ch, '\0' | ' ' | '\t' | '\r' | '\n' | '\u{85}' | '\u{2028}' | '\u{2029}')
}

fn double_escape(ch: char) -> String {
    match ch {
        '\0' => "\\0".into(),
        '\u{7}' => "\\a".into(),
        '\u{8}' => "\\b".into(),
        '\t' => "\\t".into(),
        '\n' => "\\n".into(),
        '\u{b}' => "\\v".into(),
        '\u{c}' => "\\f".into(),
        '\r' => "\\r".into(),
        '\u{1b}' => "\\e".into(),
        '"' => "\\\"".into(),
        '\\' => "\\\\".into(),
        '\u{85}' => "\\N".into(),
        '\u{a0}' => "\\_".into(),
        '\u{2028}' => "\\L".into(),
        '\u{2029}' => "\\P".into(),
        c => {
            let code = c as u32;
            if code <= 0xff {
                format!("\\x{code:02X}")
            } else if code <= 0xffff {
                format!("\\u{code:04X}")
            } else {
                format!("\\U{code:08X}")
            }
        }
    }
}

fn detected_tag(text: &str) -> &'static str {
    if text.is_empty() {
        return "null";
    }
    let first = text.chars().next().unwrap_or('\0');
    if "yYnNtTfFoO".contains(first) && bool_re().is_match(text) {
        return "bool";
    }
    if "-+0123456789.".contains(first) && float_re().is_match(text) {
        return "float";
    }
    if "-+0123456789".contains(first) && int_re().is_match(text) {
        return "int";
    }
    if first == '<' && text == "<<" {
        return "merge";
    }
    if matches!(first, '~' | 'n' | 'N') && null_re().is_match(text) {
        return "null";
    }
    if first.is_ascii_digit() && timestamp_re().is_match(text) {
        return "timestamp";
    }
    if first == '=' && text == "=" {
        return "value";
    }
    "str"
}

fn bool_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^(?:yes|Yes|YES|no|No|NO|true|True|TRUE|false|False|FALSE|on|On|ON|off|Off|OFF)$").unwrap())
}

fn float_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"^(?:[-+]?(?:[0-9][0-9_]*)\.[0-9_]*(?:[eE][-+][0-9]+)?|\.[0-9][0-9_]*(?:[eE][-+][0-9]+)?|[-+]?[0-9][0-9_]*(?::[0-5]?[0-9])+\.[0-9_]*|[-+]?\.(?:inf|Inf|INF)|\.(?:nan|NaN|NAN))$").unwrap()
    })
}

fn int_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"^(?:[-+]?0b[0-1_]+|[-+]?0[0-7_]+|[-+]?(?:0|[1-9][0-9_]*)|[-+]?0x[0-9a-fA-F_]+|[-+]?[1-9][0-9_]*(?::[0-5]?[0-9])+)$").unwrap()
    })
}

fn null_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^(?:~|null|Null|NULL)$").unwrap())
}

fn timestamp_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"^(?:[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]|[0-9][0-9][0-9][0-9]-[0-9][0-9]?-[0-9][0-9]?(?:[Tt]|[ \t]+)[0-9][0-9]?:[0-9][0-9]:[0-9][0-9](?:\.[0-9]*)?(?:[ \t]*(?:Z|[-+][0-9][0-9]?(?::[0-9][0-9])?))?)$").unwrap()
    })
}

fn python_float(text: &str) -> String {
    let Ok(value) = text.parse::<f64>() else {
        return text.to_string();
    };
    if value.is_nan() {
        return ".nan".into();
    }
    if value.is_infinite() {
        return if value.is_sign_negative() { "-.inf".into() } else { ".inf".into() };
    }
    let rendered = python_repr_float(value);
    if !rendered.contains('.') && rendered.contains('e') {
        rendered.replacen('e', ".0e", 1)
    } else {
        rendered
    }
}

fn python_repr_float(value: f64) -> String {
    // CPython repr switches to scientific notation outside 1e-4 .. 1e16.
    let abs = value.abs();
    if value == 0.0 {
        return if value.is_sign_negative() { "-0.0".into() } else { "0.0".into() };
    }
    if !(1e-4..1e16).contains(&abs) {
        let raw = format!("{value:e}");
        let (mantissa, exp) = raw.split_once('e').unwrap_or((raw.as_str(), "0"));
        let exp_num: i32 = exp.parse().unwrap_or(0);
        let mantissa = if mantissa.contains('.') { mantissa.to_string() } else { format!("{mantissa}.0") };
        let sign = if exp_num < 0 { "-" } else { "+" };
        return format!("{mantissa}e{sign}{:02}", exp_num.abs());
    }
    let mut rendered = format!("{value}");
    if !rendered.contains('.') {
        rendered.push_str(".0");
    }
    rendered
}
