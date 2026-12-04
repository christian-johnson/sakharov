//! Highlighting for the TeX family — LaTeX, plain TeX and ConTeXt documents,
//! package and class sources (`.sty`, `.cls`, `.dtx`) — and BibTeX databases.
//!
//! Hand-written like `crate::sql_highlight`: the published LaTeX grammar is
//! built for the tree-sitter 0.23+ ABI and ships no highlight query.  TeX can
//! change its own lexer mid-document, so no highlighter is exact; this one
//! colours the conventions real documents follow, and never needs a parse that
//! succeeds — a half-typed `\begin{` still colours sensibly.

use std::path::Path;

use ropey::Rope;

use crate::highlight::{self, Span};

/// Highlight indices into `highlight::HIGHLIGHT_NAMES`.
const COMMENT: usize = 1;
const CONSTANT: usize = 2;
const CONSTANT_BUILTIN: usize = 3;
const FUNCTION: usize = 5;
const KEYWORD: usize = 8;
const LABEL: usize = 9;
const NUMBER: usize = 11;
const OPERATOR: usize = 12;
const PROPERTY: usize = 13;
const BRACKET: usize = 15;
const DELIMITER: usize = 16;
const STRING: usize = 17;
const MATH: usize = 18;
const TYPE: usize = 20;

/// Commands that structure or define rather than typeset.
const KEYWORDS: &[&str] = &[
    "begin", "end", "documentclass", "usepackage", "RequirePackage", "input", "include",
    "includeonly", "newcommand", "renewcommand", "providecommand", "newenvironment",
    "renewenvironment", "DeclareMathOperator", "NewDocumentCommand", "RenewDocumentCommand",
    "NewDocumentEnvironment", "def", "gdef", "edef", "xdef", "let", "newif", "fi", "else",
    "makeatletter", "makeatother", "item", "starttext", "stoptext",
];

/// Commands whose braced argument gets its own colour.
const ARGUMENTS: &[(&str, usize)] = &[
    ("part", highlight::MD_HEADING_1),
    ("chapter", highlight::MD_HEADING_1),
    ("section", highlight::MD_HEADING_2),
    ("subsection", highlight::MD_HEADING_3),
    ("subsubsection", highlight::MD_HEADING_4),
    ("paragraph", highlight::MD_HEADING_5),
    ("subparagraph", highlight::MD_HEADING_6),
    ("textbf", highlight::MD_BOLD),
    ("textit", highlight::MD_ITALIC),
    ("emph", highlight::MD_ITALIC),
    ("texttt", highlight::MD_RAW),
    ("label", LABEL),
    ("ref", LABEL),
    ("eqref", LABEL),
    ("pageref", LABEL),
    ("autoref", LABEL),
    ("cref", LABEL),
    ("Cref", LABEL),
    ("cite", LABEL),
    ("citep", LABEL),
    ("citet", LABEL),
    ("parencite", LABEL),
    ("textcite", LABEL),
    ("documentclass", STRING),
    ("usepackage", STRING),
    ("RequirePackage", STRING),
    ("input", STRING),
    ("include", STRING),
    ("includegraphics", STRING),
    ("bibliography", STRING),
    ("addbibresource", STRING),
];

/// Environments whose body is math.
const MATH_ENVS: &[&str] = &[
    "equation", "align", "alignat", "gather", "multline", "flalign", "eqnarray", "math",
    "displaymath",
];

/// Environments whose body TeX reads verbatim, so nothing in it is markup.
const VERBATIM_ENVS: &[&str] = &["verbatim", "Verbatim", "lstlisting", "minted", "comment"];

/// True for TeX-family sources (`latex` language id).
pub fn is_tex(path: Option<&Path>) -> bool {
    path.and_then(crate::lang::lang_for_path) == Some("latex")
}

/// True for BibTeX databases (`bibtex` language id).
pub fn is_bibtex(path: Option<&Path>) -> bool {
    path.and_then(crate::lang::lang_for_path) == Some("bibtex")
}

/// What closes the math region currently open.
enum MathClose {
    Dollar,
    DoubleDollar,
    Paren,
    Bracket,
    Env(String),
}

/// Highlight spans for a TeX document, as `(char_start, char_end, highlight_index)`.
///
/// Math and command arguments are emitted as enclosing spans with the tokens
/// inside them on top, relying on `highlight::flatten`'s inner-wins rule.
pub fn highlight(rope: &Rope) -> Vec<Span> {
    let chars: Vec<char> = rope.chars().collect();
    let mut spans = Vec::new();
    let mut math: Option<(usize, MathClose)> = None;
    let mut i = 0usize;

    while i < chars.len() {
        match chars[i] {
            '%' => {
                let start = i;
                i = line_end(&chars, i);
                spans.push((start, i, COMMENT));
            }
            '\\' => i = command(&chars, i, &mut spans, &mut math),
            '$' => {
                let double = chars.get(i + 1) == Some(&'$');
                let width = if double { 2 } else { 1 };
                match &math {
                    Some((start, MathClose::DoubleDollar)) if double => {
                        spans.push((*start, i + 2, MATH));
                        math = None;
                    }
                    Some((start, MathClose::Dollar)) if !double => {
                        spans.push((*start, i + 1, MATH));
                        math = None;
                    }
                    None => {
                        let close = if double { MathClose::DoubleDollar } else { MathClose::Dollar };
                        math = Some((i, close));
                    }
                    Some(_) => {}
                }
                i += width;
            }
            // TeX ends inline math at a paragraph break; so does the colour.
            '\n' if matches!(math, Some((_, MathClose::Dollar | MathClose::DoubleDollar)))
                && blank_line_follows(&chars, i) =>
            {
                if let Some((start, _)) = math.take() {
                    spans.push((start, i, MATH));
                }
                i += 1;
            }
            '{' | '}' | '[' | ']' => {
                spans.push((i, i + 1, BRACKET));
                i += 1;
            }
            '&' | '~' | '^' | '_' | '#' => {
                spans.push((i, i + 1, OPERATOR));
                i += 1;
            }
            _ => i += 1,
        }
    }
    if let Some((start, _)) = math {
        spans.push((start, chars.len(), MATH));
    }
    spans
}

/// Lex the control sequence at `i` (a backslash) and return where lexing resumes.
fn command(chars: &[char], i: usize, spans: &mut Vec<Span>, math: &mut Option<(usize, MathClose)>) -> usize {
    let Some(&next) = chars.get(i + 1) else {
        spans.push((i, i + 1, CONSTANT_BUILTIN));
        return i + 1;
    };
    if !is_letter(next) {
        // A control symbol: `\\`, `\%`, `\,` — or one of the math delimiters.
        let end = i + 2;
        match (next, &*math) {
            ('(', None) => *math = Some((i, MathClose::Paren)),
            ('[', None) => *math = Some((i, MathClose::Bracket)),
            (')', Some((start, MathClose::Paren))) | (']', Some((start, MathClose::Bracket))) => {
                spans.push((*start, end, MATH));
                *math = None;
            }
            _ => spans.push((i, end, CONSTANT_BUILTIN)),
        }
        return end;
    }

    let mut end = i + 1;
    while end < chars.len() && is_letter(chars[end]) {
        end += 1;
    }
    let name: String = chars[i + 1..end].iter().collect();
    if chars.get(end) == Some(&'*') {
        end += 1;
    }

    if name == "verb" {
        return verb(chars, i, end, spans);
    }
    spans.push((i, end, if KEYWORDS.contains(&name.as_str()) { KEYWORD } else { FUNCTION }));

    if name == "begin" || name == "end" {
        return environment(chars, &name, end, spans, math);
    }
    if let Some(&(_, kind)) = ARGUMENTS.iter().find(|(cmd, _)| *cmd == name) {
        if let Some((open, close)) = argument(chars, end) {
            spans.push((open + 1, close, kind));
        }
    }
    end
}

/// Lex `{name}` after `\begin`/`\end` at `at`, entering or leaving math, and
/// skipping a verbatim body whole.  Returns where lexing resumes.
fn environment(
    chars: &[char],
    cmd: &str,
    at: usize,
    spans: &mut Vec<Span>,
    math: &mut Option<(usize, MathClose)>,
) -> usize {
    let open = skip_spaces(chars, at);
    if chars.get(open) != Some(&'{') {
        return at;
    }
    let Some(close) = (open + 1..chars.len()).find(|&k| chars[k] == '}' || chars[k] == '\n') else {
        return at;
    };
    if chars[close] != '}' {
        return at;
    }
    let name: String = chars[open + 1..close].iter().collect();
    spans.push((open, open + 1, BRACKET));
    spans.push((open + 1, close, TYPE));
    spans.push((close, close + 1, BRACKET));
    let after = close + 1;
    let base = name.trim_end_matches('*');

    if cmd == "end" {
        if let Some((start, MathClose::Env(env))) = &*math {
            if *env == name {
                // `begin_at` is the backslash of `\end`; the body ends there.
                let begin_at = (0..at).rev().find(|&k| chars[k] == '\\').unwrap_or(at);
                spans.push((*start, begin_at, MATH));
                *math = None;
            }
        }
        return after;
    }
    if VERBATIM_ENVS.contains(&base) {
        let terminator: Vec<char> = format!("\\end{{{name}}}").chars().collect();
        let body_end = find(chars, after, &terminator).unwrap_or(chars.len());
        let kind = if base == "comment" { COMMENT } else { highlight::MD_RAW };
        if after < body_end {
            spans.push((after, body_end, kind));
        }
        return body_end;
    }
    if math.is_none() && MATH_ENVS.contains(&base) {
        *math = Some((after, MathClose::Env(name)));
    }
    after
}

/// `\verb|text|`, with any delimiter.  Returns where lexing resumes.
fn verb(chars: &[char], start: usize, at: usize, spans: &mut Vec<Span>) -> usize {
    let Some(&delim) = chars.get(at) else {
        spans.push((start, at, FUNCTION));
        return at;
    };
    let close = (at + 1..chars.len())
        .find(|&k| chars[k] == delim || chars[k] == '\n')
        .map_or(chars.len(), |k| if chars[k] == delim { k + 1 } else { k });
    spans.push((start, at, FUNCTION));
    spans.push((at, close, highlight::MD_RAW));
    close
}

/// The `{…}` argument after a command name ending at `at`, skipping an optional
/// `[…]` first (`\section[short]{long}`).  Returns the brace positions.
fn argument(chars: &[char], at: usize) -> Option<(usize, usize)> {
    let mut k = skip_spaces(chars, at);
    if chars.get(k) == Some(&'[') {
        k = matching(chars, k, '[', ']')? + 1;
        k = skip_spaces(chars, k);
    }
    if chars.get(k) != Some(&'{') {
        return None;
    }
    Some((k, matching(chars, k, '{', '}')?))
}

/// Index of the bracket closing the one at `open`, honouring nesting and escapes.
fn matching(chars: &[char], open: usize, left: char, right: char) -> Option<usize> {
    let mut depth = 0usize;
    let mut k = open;
    while k < chars.len() {
        match chars[k] {
            '\\' => k += 1,
            c if c == left => depth += 1,
            c if c == right => {
                depth -= 1;
                if depth == 0 {
                    return Some(k);
                }
            }
            _ => {}
        }
        k += 1;
    }
    None
}

/// Highlight spans for a BibTeX database.
///
/// Entry types are keywords, citation keys labels, field names properties and
/// values strings.  Text between entries is a comment to BibTeX and is left
/// uncoloured, except `%` lines, which most tools also treat as comments.
pub fn highlight_bib(rope: &Rope) -> Vec<Span> {
    let chars: Vec<char> = rope.chars().collect();
    let mut spans = Vec::new();
    let mut in_entry = false;
    let mut i = 0usize;

    while i < chars.len() {
        let c = chars[i];
        match c {
            '%' => {
                let start = i;
                i = line_end(&chars, i);
                spans.push((start, i, COMMENT));
            }
            '@' if !in_entry => {
                let start = i;
                i += 1;
                while i < chars.len() && chars[i].is_alphanumeric() {
                    i += 1;
                }
                let kind: String = chars[start + 1..i].iter().collect::<String>().to_ascii_lowercase();
                spans.push((start, i, KEYWORD));
                let open = skip_spaces(&chars, i);
                if !matches!(chars.get(open), Some('{' | '(')) {
                    continue;
                }
                let right = if chars[open] == '{' { '}' } else { ')' };
                if kind == "comment" {
                    i = matching(&chars, open, chars[open], right).map_or(chars.len(), |k| k + 1);
                    spans.push((open, i, COMMENT));
                    continue;
                }
                spans.push((open, open + 1, BRACKET));
                in_entry = true;
                i = open + 1;
                if kind != "string" && kind != "preamble" {
                    let key_start = skip_spaces(&chars, i);
                    let key_end = (key_start..chars.len())
                        .find(|&k| matches!(chars[k], ',' | '}' | ')') || chars[k].is_whitespace())
                        .unwrap_or(chars.len());
                    if key_start < key_end {
                        spans.push((key_start, key_end, LABEL));
                    }
                    i = key_end;
                }
            }
            '{' if in_entry => {
                let start = i;
                i = matching(&chars, i, '{', '}').map_or(chars.len(), |k| k + 1);
                spans.push((start, i, STRING));
            }
            '"' if in_entry => {
                let start = i;
                i = quoted_end(&chars, i);
                spans.push((start, i, STRING));
            }
            '}' | ')' if in_entry => {
                spans.push((i, i + 1, BRACKET));
                in_entry = false;
                i += 1;
            }
            '=' | '#' if in_entry => {
                spans.push((i, i + 1, OPERATOR));
                i += 1;
            }
            ',' if in_entry => {
                spans.push((i, i + 1, DELIMITER));
                i += 1;
            }
            c if in_entry && c.is_ascii_digit() => {
                let start = i;
                while i < chars.len() && chars[i].is_ascii_digit() {
                    i += 1;
                }
                spans.push((start, i, NUMBER));
            }
            c if in_entry && (c.is_alphabetic() || c == '_') => {
                let start = i;
                while i < chars.len() && (chars[i].is_alphanumeric() || "_-:.".contains(chars[i])) {
                    i += 1;
                }
                // A word before `=` is a field; anywhere else it is a `@string` macro.
                let kind = if chars.get(skip_spaces(&chars, i)) == Some(&'=') { PROPERTY } else { CONSTANT };
                spans.push((start, i, kind));
            }
            _ => i += 1,
        }
    }
    spans
}

/// Index just past a `"…"` BibTeX value, where quotes inside braces don't count.
fn quoted_end(chars: &[char], open: usize) -> usize {
    let mut depth = 0usize;
    for (k, &c) in chars.iter().enumerate().skip(open + 1) {
        match c {
            '{' => depth += 1,
            '}' if depth > 0 => depth -= 1,
            '"' if depth == 0 => return k + 1,
            _ => {}
        }
    }
    chars.len()
}

/// Letters of a control word.  `@` counts, as it does inside packages and
/// classes, where most of TeX's internals are named with it.
fn is_letter(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '@'
}

fn line_end(chars: &[char], from: usize) -> usize {
    (from..chars.len()).find(|&k| chars[k] == '\n').unwrap_or(chars.len())
}

fn skip_spaces(chars: &[char], from: usize) -> usize {
    (from..chars.len()).find(|&k| chars[k] != ' ' && chars[k] != '\t').unwrap_or(chars.len())
}

/// True if the line after the newline at `nl` holds only whitespace.
fn blank_line_follows(chars: &[char], nl: usize) -> bool {
    chars[nl + 1..].iter().take_while(|&&c| c != '\n').all(|c| c.is_whitespace())
        && nl + 1 < chars.len()
}

fn find(chars: &[char], from: usize, needle: &[char]) -> Option<usize> {
    (from..=chars.len().saturating_sub(needle.len())).find(|&k| chars[k..].starts_with(needle))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The flattened highlight covering the first occurrence of `text`.
    fn kind_of(spans: Vec<Span>, src: &str, text: &str) -> Option<usize> {
        let byte = src.find(text).unwrap_or_else(|| panic!("{text:?} not in source"));
        let start = src[..byte].chars().count();
        let end = start + text.chars().count();
        let flat = highlight::flatten(spans);
        let covering: Vec<usize> = flat
            .iter()
            .filter(|&&(s, e, _)| s < end && e > start)
            .map(|&(_, _, k)| k)
            .collect();
        let whole = flat.iter().any(|&(s, e, _)| s <= start && e >= end);
        match covering.as_slice() {
            [k] if whole => Some(*k),
            [] => None,
            other => panic!("{text:?} is split across {other:?}"),
        }
    }

    fn tex(src: &str, text: &str) -> Option<usize> {
        kind_of(highlight(&Rope::from_str(src)), src, text)
    }

    fn bib(src: &str, text: &str) -> Option<usize> {
        kind_of(highlight_bib(&Rope::from_str(src)), src, text)
    }

    #[test]
    fn a_latex_document_is_coloured() {
        let src = "\\documentclass{article}\n\\usepackage[utf8]{inputenc}\n\\begin{document}\n\
                   \\section*{Intro} See \\ref{sec:a} and \\textbf{bold} text. 50\\% off\\\\\n\
                   \\end{document} % done\n";
        assert_eq!(tex(src, "\\documentclass"), Some(KEYWORD));
        assert_eq!(tex(src, "article"), Some(STRING));
        assert_eq!(tex(src, "inputenc"), Some(STRING));
        assert_eq!(tex("\\begin{document}", "document"), Some(TYPE));
        assert_eq!(tex(src, "\\section*"), Some(FUNCTION));
        assert_eq!(tex(src, "Intro"), Some(highlight::MD_HEADING_2));
        assert_eq!(tex(src, "sec:a"), Some(LABEL));
        assert_eq!(tex(src, "bold"), Some(highlight::MD_BOLD));
        assert_eq!(tex(src, "\\%"), Some(CONSTANT_BUILTIN));
        assert_eq!(tex(src, "% done"), Some(COMMENT));
        // Prose stays in the foreground colour.
        assert_eq!(tex(src, "See"), None);
    }

    #[test]
    fn math_is_coloured_with_commands_on_top() {
        let src = "Let $x^2$ and \\[ \\alpha + y \\] then\n\\begin{align*}\nz &= w\n\\end{align*}\n";
        assert_eq!(tex(src, "$x"), Some(MATH));
        assert_eq!(tex(src, "^"), Some(OPERATOR));
        assert_eq!(tex(src, "\\["), Some(MATH));
        assert_eq!(tex(src, " + y "), Some(MATH));
        assert_eq!(tex(src, "\\alpha"), Some(FUNCTION));
        assert_eq!(tex(src, "z "), Some(MATH));
        assert_eq!(tex(src, "align*"), Some(TYPE));
        assert_eq!(tex(src, "then"), None);
    }

    #[test]
    fn unclosed_inline_math_stops_at_the_paragraph() {
        let src = "Half $typed math\n\nNext paragraph\n";
        assert_eq!(tex(src, "typed"), Some(MATH));
        assert_eq!(tex(src, "Next"), None);
    }

    #[test]
    fn verbatim_text_is_not_markup() {
        let src = "\\verb|$not math%| and\n\\begin{verbatim}\n\\section{x} % y\n\\end{verbatim}\nafter $m$\n";
        assert_eq!(tex(src, "|$not math%|"), Some(highlight::MD_RAW));
        assert_eq!(tex(src, "and"), None);
        assert_eq!(tex(src, "\\section{x} % y"), Some(highlight::MD_RAW));
        assert_eq!(tex(src, "$m$"), Some(MATH));
    }

    #[test]
    fn package_internals_use_at_letters() {
        assert_eq!(tex("\\makeatletter\\def\\@foo{}", "\\@foo"), Some(FUNCTION));
        assert_eq!(tex("\\makeatletter\\def\\@foo{}", "\\def"), Some(KEYWORD));
    }

    #[test]
    fn a_bibtex_entry_is_coloured() {
        let src = "% refs\n@string{jan = \"January\"}\n@Article{knuth84,\n  title = {The {TeX}book},\n  \
                   month = jan,\n  year = 1984,\n}\nloose text\n";
        assert_eq!(bib(src, "% refs"), Some(COMMENT));
        assert_eq!(bib(src, "@Article"), Some(KEYWORD));
        assert_eq!(bib(src, "knuth84"), Some(LABEL));
        assert_eq!(bib(src, "title"), Some(PROPERTY));
        assert_eq!(bib(src, "{The {TeX}book}"), Some(STRING));
        assert_eq!(bib(src, "\"January\""), Some(STRING));
        assert_eq!(bib(src, "1984"), Some(NUMBER));
        assert_eq!(bib(&src.replace("month = jan", "month = feb"), "feb"), Some(CONSTANT));
        assert_eq!(bib(src, "loose"), None);
    }

    #[test]
    fn tex_family_files_are_recognised() {
        for name in ["a.tex", "A.TEX", "pkg.sty", "doc.cls", "src.dtx", "ctx.mkiv"] {
            assert!(is_tex(Some(Path::new(name))), "{name}");
        }
        assert!(is_bibtex(Some(Path::new("refs.bib"))));
        assert!(!is_tex(Some(Path::new("refs.bib"))));
        assert!(!is_tex(None));
    }

    /// Unterminated constructs at the end of a buffer — the state an edit
    /// leaves them in — must not panic or produce empty/backwards spans.
    #[test]
    fn truncated_input_is_safe() {
        for src in ["\\", "$", "$$x", "\\begin{", "\\begin{verbatim}", "\\verb", "\\verb|x", "\\textbf{x",
                    "\\[ x", "@", "@article{", "@article{k, t = {x", "@comment{"] {
            for (s, e, _) in highlight(&Rope::from_str(src)).into_iter().chain(highlight_bib(&Rope::from_str(src))) {
                assert!(s < e && e <= src.chars().count(), "{src:?}: {s}..{e}");
            }
        }
    }
}
