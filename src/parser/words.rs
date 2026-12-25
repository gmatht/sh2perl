use crate::ast::*;
use crate::lexer::{Lexer, Token};
use crate::parser::commands::Parser;
use crate::parser::errors::ParserError;
use crate::parser::redirects::parse_redirect;
use crate::parser::utilities::ParserUtilities;
use std::collections::BTreeMap;

fn parse_at_prefixed_word(lexer: &mut Lexer) -> Option<Word> {
    if !matches!(lexer.peek(), Some(Token::At)) {
        return None;
    }

    let mut combined = String::new();
    while matches!(
        lexer.peek(),
        Some(Token::At) | Some(Token::Dollar) | Some(Token::Identifier) | Some(Token::Number)
    ) {
        if let Some(text) = lexer.get_current_text() {
            combined.push_str(&text);
            lexer.next();
        } else {
            break;
        }
    }

    if combined.is_empty() {
        None
    } else {
        lexer.skip_inline_whitespace_and_comments();
        Some(Word::Literal(combined, None))
    }
}

fn plain_text_of_word(word: &Word) -> Option<String> {
    match word {
        Word::Literal(text, _) => Some(text.clone()),
        Word::StringInterpolation(interp, _) => {
            let mut text = String::new();
            for part in &interp.parts {
                if let StringPart::Literal(s) = part {
                    text.push_str(s);
                } else {
                    return None;
                }
            }
            Some(text)
        }
        _ => None,
    }
}

fn append_plain_text(word: &mut Word, fragment: &str) -> bool {
    match word {
        Word::Literal(text, _) => {
            text.push_str(fragment);
            true
        }
        Word::StringInterpolation(interp, _) => {
            if let Some(StringPart::Literal(last)) = interp.parts.last_mut() {
                last.push_str(fragment);
            } else {
                interp.parts.push(StringPart::Literal(fragment.to_string()));
            }
            true
        }
        Word::Variable(var_name, _, _) => {
            let mut parts = vec![StringPart::Variable(var_name.clone())];
            parts.push(StringPart::Literal(fragment.to_string()));
            *word = Word::StringInterpolation(StringInterpolation { parts }, None);
            true
        }
        // A backtick substitution with text glued on: `` `pwd`-x ``.
        Word::CommandSubstitution(cmd, _) => {
            let mut parts = vec![StringPart::CommandSubstitution(cmd.clone())];
            parts.push(StringPart::Literal(fragment.to_string()));
            *word = Word::StringInterpolation(StringInterpolation { parts }, None);
            true
        }
        _ => false,
    }
}

/// Convert a parsed `$`-expansion word into interpolation parts. Every shape
/// parse_variable_expansion can return maps to a StringPart — a missed shape
/// would silently DISCARD the consumed expansion (a value-losing bug), so the
/// match must be exhaustive over Word.
fn expansion_into_parts(expansion: Word) -> Option<Vec<StringPart>> {
    match expansion {
        Word::Variable(name, _, _) => Some(vec![StringPart::Variable(name)]),
        Word::Arithmetic(a, _) => Some(vec![StringPart::Arithmetic(a)]),
        Word::ParameterExpansion(pe, _) => Some(vec![StringPart::ParameterExpansion(pe)]),
        Word::MapAccess(name, key, _) => Some(vec![StringPart::MapAccess(name, key)]),
        Word::MapKeys(name, _) => Some(vec![StringPart::MapKeys(name)]),
        Word::MapLength(name, _) => Some(vec![StringPart::MapLength(name)]),
        Word::ArraySlice(name, offset, len, _) => {
            Some(vec![StringPart::ArraySlice(name, offset, len)])
        }
        Word::Arithmetic(a, _) => Some(vec![StringPart::Arithmetic(a)]),
        Word::CommandSubstitution(c, _) => Some(vec![StringPart::CommandSubstitution(c)]),
        Word::StringInterpolation(interp, _) => Some(interp.parts),
        _ => None,
    }
}

/// Merge a parsed `$`-expansion word into the current word as interpolation
/// parts: `x` + `$var` -> StringInterpolation[Literal("x"), Variable("var")].
/// Returns false when the shapes can't be merged (caller breaks the loop).
fn merge_expansion_into_word(word: &mut Word, expansion: Word) -> bool {
    let Some(parts) = expansion_into_parts(expansion) else {
        return false;
    };
    match word {
        Word::Literal(s, _) => {
            let lit = std::mem::take(s);
            let mut new_parts = vec![StringPart::Literal(lit)];
            new_parts.extend(parts);
            *word = Word::StringInterpolation(StringInterpolation { parts: new_parts }, None);
            true
        }
        Word::Variable(name, _, _) => {
            let mut new_parts = vec![StringPart::Variable(name.clone())];
            new_parts.extend(parts);
            *word = Word::StringInterpolation(StringInterpolation { parts: new_parts }, None);
            true
        }
        Word::StringInterpolation(interp, _) => {
            // Coalesce adjacent Literal parts (e.g. SI[Lit("x")] + SI[Lit("y"), Var]).
            if let Some(StringPart::Literal(last)) = interp.parts.last_mut() {
                if let Some(StringPart::Literal(first)) = parts.first() {
                    last.push_str(first);
                    interp.parts.extend(parts.into_iter().skip(1));
                    return true;
                }
            }
            interp.parts.extend(parts);
            true
        }
        _ => {
            // Any other leading expansion word (`${a%.*}`, `$(cmd)`,
            // `${m[k]}`...) glued to a following expansion: demote the
            // leader to the first interpolation part instead of dropping
            // the follower. Without this `${a%.*}${a#*.}` silently lost
            // its second half (the game clock froze in whole seconds).
            // Leaders with no part mapping (Array, BraceExpansion) keep
            // the old refuse-and-break behaviour.
            let leader = std::mem::replace(word, Word::Literal(String::new(), None));
            let Some(mut new_parts) = expansion_into_parts(leader) else {
                return false;
            };
            new_parts.extend(parts);
            *word = Word::StringInterpolation(StringInterpolation { parts: new_parts }, None);
            true
        }
    }
}

/// Append a raw token's text to the word (used for glued literal fragments
/// that follow a single-token word like `$$/x` or `'a'-suffix`).
fn append_raw_token_text(lexer: &mut Lexer, word: &mut Word) -> Result<bool, ParserError> {
    if let Some(text) = lexer.get_current_text() {
        let ok = append_plain_text(word, &text);
        lexer.next();
        // Token::Escape: also consume+append the escaped character
        // (mirrors the combine loop's `\x` handling).
        if text == "\\" {
            if let Some(escaped_text) = lexer.get_current_text() {
                let ok2 = append_plain_text(word, &escaped_text);
                lexer.next();
                return Ok(ok && ok2);
            }
        }
        return Ok(ok);
    }
    Ok(false)
}

fn merge_contiguous_quoted_fragments(
    lexer: &mut Lexer,
    word: &mut Word,
) -> Result<(), ParserError> {
    loop {
        let prev_end = match lexer.tokens.get(lexer.current.saturating_sub(1)) {
            Some((_, _, end)) => *end,
            None => break,
        };
        let next_start = match lexer.tokens.get(lexer.current) {
            Some((_, start, _)) => *start,
            None => break,
        };

        if next_start != prev_end {
            break;
        }

        let fragment = match lexer.peek() {
            Some(Token::SingleQuotedString) => {
                let text = lexer.get_string_text()?;
                strip_outer_quotes(&text)
            }
            Some(Token::DoubleQuotedString) => {
                let fragment_word = parse_string_interpolation(lexer)?;
                match plain_text_of_word(&fragment_word) {
                    Some(text) => text,
                    None => {
                        // The DoubleQuotedString contains variables or
                        // other non-plain-text parts.  Merge the parsed
                        // parts into the current word.
                        let word_literal = match word {
                            Word::Literal(s, _) => Some(s.clone()),
                            Word::StringInterpolation(interp, _) => {
                                let mut s = String::new();
                                for p in &interp.parts {
                                    if let StringPart::Literal(t) = p {
                                        s.push_str(t);
                                    }
                                }
                                if s.is_empty() {
                                    None
                                } else {
                                    Some(s)
                                }
                            }
                            _ => None,
                        };
                        if let Word::StringInterpolation(frag_interp, _) = fragment_word {
                            let mut new_parts = Vec::new();
                            if let Some(lit) = word_literal {
                                new_parts.push(StringPart::Literal(lit));
                            }
                            new_parts.extend(frag_interp.parts);
                            *word = Word::StringInterpolation(
                                StringInterpolation { parts: new_parts },
                                None,
                            );
                        }
                        // We consumed the fragment but cannot represent it
                        // as a plain string.  Break out so the merged word
                        // (now a StringInterpolation) is returned as-is.
                        break;
                    }
                }
            }
            Some(Token::DollarSingleQuotedString) => match parse_ansic_quoted_string(lexer)? {
                Word::Literal(text, _) => text,
                _ => break,
            },
            // `$`-expansions glued to the word (no whitespace): `x$$`, `x$var`,
            // `x${y}`, `x$?`, ... — merge as interpolation parts.
            Some(Token::Dollar) => {
                let is_var_ref = lexer
                    .peek_n(1)
                    .map(|t| matches!(t, Token::Identifier | Token::Number))
                    .unwrap_or(false);
                if !is_var_ref {
                    // literal `$` (e.g. `'a'$/x`) — append the raw char
                    if !append_raw_token_text(lexer, word)? {
                        break;
                    }
                    continue;
                }
                let expansion = parse_variable_expansion(lexer)?;
                if !merge_expansion_into_word(word, expansion) {
                    break;
                }
                continue;
            }
            Some(Token::DollarBrace)
            | Some(Token::DollarParen)
            | Some(Token::DollarHashSimple)
            | Some(Token::DollarAtSimple)
            | Some(Token::DollarStarSimple)
            | Some(Token::DollarQuestion)
            | Some(Token::DollarDollar)
            | Some(Token::DollarBang)
            | Some(Token::DollarMinus)
            | Some(Token::DollarBraceHash)
            | Some(Token::DollarBraceBang)
            | Some(Token::DollarBraceStar)
            | Some(Token::DollarBraceAt)
            | Some(Token::DollarBraceHashStar)
            | Some(Token::DollarBraceHashAt)
            | Some(Token::DollarBraceBangStar)
            | Some(Token::DollarBraceBangAt) => {
                let expansion = parse_variable_expansion(lexer)?;
                if !merge_expansion_into_word(word, expansion) {
                    break;
                }
                continue;
            }
            // `$(( ... ))` glued to the word (`x=$((1+2))` — one bash word):
            // the lexer emits a distinct Arithmetic token the combine loop
            // stops at, so merge the parsed arithmetic as a part here.
            Some(Token::Arithmetic) | Some(Token::ArithmeticEval) => {
                if let Ok(arith) = parse_arithmetic_expression(lexer) {
                    if !merge_expansion_into_word(word, arith) {
                        break;
                    }
                    continue;
                }
                break;
            }
            // Escape fragments (`\'`, `\"`, `\x`) glued after a word:
            // keep the raw text — the renderers unescape it (like `echo a\'b`).
            Some(Token::Escape)
            | Some(Token::EscapedDoubleQuote)
            | Some(Token::EscapedSingleQuote)
            | Some(Token::EscapedBacktick) => {
                if !append_raw_token_text(lexer, word)? {
                    break;
                }
                continue;
            }
            // Adjacent backtick substitution (`` `a``b` ``, `` `pwd`/`basename x` ``,
            // `pre`cmd`post`): another PART of the same word, never a reason to
            // stop — dropping it lost the text and left the token stream
            // misaligned, which swallowed the statements that followed.
            Some(Token::BacktickChar) => {
                let sub = parse_backtick_word(lexer)?;
                if !merge_expansion_into_word(word, sub) {
                    break;
                }
                continue;
            }
            Some(Token::BacktickString) => {
                let sub = parse_backtick_command_substitution(lexer)?;
                if !merge_expansion_into_word(word, sub) {
                    break;
                }
                continue;
            }
            // Literal continuation after a single-token word: `$$/x`, `$var/x`,
            // `'a'-suffix`. Same token set the combine loop treats as
            // word-continuation characters (dead in branch A — the loop already
            // consumed them; live for branch B results).
            Some(Token::Identifier)
            | Some(Token::Number)
            | Some(Token::Float)
            | Some(Token::PaddedNumber)
            | Some(Token::HexNumber)
            | Some(Token::Slash)
            | Some(Token::Dot)
            | Some(Token::Range)
            | Some(Token::Plus)
            | Some(Token::Minus)
            | Some(Token::Colon)
            | Some(Token::Star)
            | Some(Token::Percent)
            | Some(Token::Comma)
            | Some(Token::Question)
            | Some(Token::BraceClose)
            | Some(Token::TestBracket)
            | Some(Token::TestBracketClose)
            | Some(Token::Equality)
            | Some(Token::Caret)
            | Some(Token::PlusAssign)
            | Some(Token::MinusAssign)
            | Some(Token::StarAssign)
            | Some(Token::SlashAssign)
            | Some(Token::PercentAssign)
            | Some(Token::Assign) => {
                if !append_raw_token_text(lexer, word)? {
                    break;
                }
                continue;
            }
            _ => break,
        };

        if !append_plain_text(word, &fragment) {
            break;
        }
    }

    Ok(())
}

fn strip_outer_quotes(text: &str) -> String {
    if (text.starts_with('"') && text.ends_with('"'))
        || (text.starts_with('\'') && text.ends_with('\''))
    {
        text[1..text.len() - 1].to_string()
    } else {
        text.to_string()
    }
}

/// CRLF line endings (Windows-style scripts): bash treats `\r` as a
/// LITERAL word character — a CR at the end of a line JOINS the last word
/// (`echo "hello world"\r\n` prints `hello world\r`); it is not a line
/// terminator. The lexer emits a CarriageReturn token that the parser
/// otherwise treats as a line separator; when one directly follows a word
/// (no whitespace between), append its text to the word so the emitted
/// string matches bash byte-for-byte (crlf-line-endings.sh,
/// parse-crlf-shebang.sh). A CR after whitespace/comments or in other
/// positions keeps its line-separator treatment.
fn append_adjacent_cr(lexer: &mut Lexer, mut word: Word) -> Result<Word, ParserError> {
    if !matches!(lexer.peek(), Some(Token::CarriageReturn)) {
        return Ok(word);
    }
    // The CR is adjacent iff it starts exactly where the word's last real
    // token ended (walk back over any inline whitespace/comments the word
    // parser consumed after the word).
    let mut i = lexer.current;
    while i > 0 {
        match lexer.tokens.get(i - 1).map(|(t, _, _)| t) {
            Some(Token::Space | Token::Tab | Token::Comment) => i -= 1,
            _ => break,
        }
    }
    let adjacent = i > 0 && lexer.tokens[i - 1].2 == lexer.tokens[lexer.current].1;
    if !adjacent {
        return Ok(word);
    }
    let text = lexer.get_string_text()?; // consume the CR token ("\r")
    match &mut word {
        Word::Literal(s, _) => s.push_str(&text),
        Word::StringInterpolation(interp, _) => {
            interp.parts.push(StringPart::Literal(text));
        }
        _ => {}
    }
    Ok(word)
}

pub fn parse_word(lexer: &mut Lexer) -> Result<Word, ParserError> {
    let w = parse_word_inner(lexer)?;
    append_adjacent_cr(lexer, w)
}

/// Scan one backtick command substitution (the opening `Token::BacktickChar`
/// must be at the cursor) and parse its body.
///
/// Callers must NOT return the result on its own: bash backticks are a WORD
/// part, so `k=`pwd`-`pwd`` and ``m=pre`echo hi`post`` continue with more
/// text (and possibly more backticks) glued to the same word. Returning here
/// dropped everything after the first pair — and, because the leftover
/// tokens were never consumed, the following STATEMENTS too. Use
/// `merge_contiguous_quoted_fragments` afterwards.
fn parse_backtick_word(lexer: &mut Lexer) -> Result<Word, ParserError> {
    lexer.next(); // consume the opening backtick
    let mut cmd_content = String::new();
    while let Some(token) = lexer.peek() {
        match token {
            Token::BacktickChar => {
                lexer.next(); // consume the closing backtick
                break;
            }
            _ => {
                if let Some(text) = lexer.get_current_text() {
                    cmd_content.push_str(&text);
                }
                lexer.next();
            }
        }
    }
    if crate::debug::is_debug_enabled() {
        eprintln!("DEBUG: Backtick content: '{}'", cmd_content);
    }
    // A nested `$(…)` inside the body must stay a real substitution: the
    // body text is parsed as shell, so its `$()` reaches the IR as an inner
    // capture, never as a literal `$(`.
    match crate::parser::commands::parse_pipeline_from_text(&cmd_content) {
        Ok(command) => {
            if crate::debug::is_debug_enabled() {
                eprintln!("DEBUG: Successfully parsed backtick command: {:?}", command);
            }
            Ok(Word::CommandSubstitution(Box::new(command), None))
        }
        Err(e) => {
            eprintln!(
                "DEBUG: Failed to parse backtick command '{}': {:?}",
                cmd_content, e
            );
            Ok(Word::Literal(format!("`{}`", cmd_content), None))
        }
    }
}

fn parse_word_inner(lexer: &mut Lexer) -> Result<Word, ParserError> {
    // Backtick command substitution OPENING the word. The word does not end
    // there: `pwd`-suffix`, `pre`cmd`post` and `` `a``b` `` are one word with
    // the substitution as its first part.
    if matches!(lexer.peek(), Some(Token::BacktickChar)) {
        if crate::debug::is_debug_enabled() {
            eprintln!("DEBUG: Found backtick in parse_word");
        }
        let mut word = parse_backtick_word(lexer)?;
        merge_contiguous_quoted_fragments(lexer, &mut word)?;
        lexer.skip_inline_whitespace_and_comments();
        return Ok(word);
    }

    if let Some(word) = parse_at_prefixed_word(lexer) {
        return Ok(word);
    }

    // Combine contiguous bare-word tokens (identifiers, numbers, slashes, dots, plus, minus, colons,
    // and compound assignment operators like +=) into a single literal.
    // This handles filenames like "file.txt" by combining Identifier + Dot + Identifier
    // and also handles find arguments like "+1M" by combining Plus + Number + Identifier
    // and let arguments like "bits+=${#val}" by combining Identifier + PlusAssign + ...
    if matches!(
        lexer.peek(),
        Some(Token::Identifier)
            | Some(Token::Number)
            | Some(Token::Float)
            | Some(Token::PaddedNumber)
            | Some(Token::HexNumber)
            | Some(Token::Slash)
            | Some(Token::Dot)
            | Some(Token::Range)
            | Some(Token::Plus)
            | Some(Token::Minus)
            | Some(Token::Escape)
            | Some(Token::EscapedDoubleQuote) | Some(Token::EscapedSingleQuote) | Some(Token::EscapedBacktick)
            | Some(Token::Colon)
            | Some(Token::Star)
// Test-operator tokens are intentionally included so combined

// short flags (`rm -rf`, `echo -rf`) re-join into ONE literal

// instead of lexing as `-r` + `f`. The lexer emits them as

// distinct tokens for the test-expression parsers (`[ -f x ]`),

// which consume them directly; here in argument position the

// whitespace in the source is the discriminator — `-rf` combines,

// `-r f` stays two args, exactly like bash. (History: before this,

// `rm -rf x` and `rm -r f x` parsed identically and rm.rs had a

// workaround that conflated them, eating a real file named `f`.)

| Some(Token::Eq) | Some(Token::Ne) | Some(Token::Lt) | Some(Token::Le)

| Some(Token::Gt) | Some(Token::Ge) | Some(Token::Zero) | Some(Token::NonZero)

| Some(Token::File) | Some(Token::Directory) | Some(Token::Exists)

| Some(Token::Readable) | Some(Token::Writable) | Some(Token::Executable)

| Some(Token::Size) | Some(Token::Symlink) | Some(Token::SymlinkH)

| Some(Token::PipeFile) | Some(Token::Socket) | Some(Token::Block)

| Some(Token::Character) | Some(Token::SetGid) | Some(Token::Sticky)

| Some(Token::SetUid) | Some(Token::Owned) | Some(Token::GroupOwned)

| Some(Token::Modified) | Some(Token::NewerThan) | Some(Token::OlderThan)

| Some(Token::SameFile)

            | Some(Token::Percent)
            | Some(Token::Comma)
            | Some(Token::Question)
            | Some(Token::BraceClose)
            | Some(Token::TestBracket)
            | Some(Token::TestBracketClose)
            | Some(Token::Equality)
            | Some(Token::Caret)
            | Some(Token::PlusAssign)
            | Some(Token::MinusAssign)
            | Some(Token::StarAssign)
            | Some(Token::SlashAssign)
            | Some(Token::PercentAssign)
            | Some(Token::Assign)
            // Keywords that can appear in argument position (e.g. `dd if=/dev/zero`)
            | Some(Token::If) | Some(Token::Then) | Some(Token::Else) | Some(Token::Elif)
            | Some(Token::Fi) | Some(Token::Do) | Some(Token::Done)
            | Some(Token::While) | Some(Token::Until) | Some(Token::For)
            | Some(Token::Case) | Some(Token::Esac) | Some(Token::In)
            | Some(Token::Select) | Some(Token::Function) | Some(Token::Source)
            // `true`/`false` and the builtin names below are reserved only as
            // WHOLE words; glued into a word they are ordinary text. The
            // escaped `${…}` payload is such a context: `echo \${v+set}`
            // lexes `set` as Token::Set, and stopping there split the word
            // into `\${v+` + `set}` (bash prints one word, `${v+set}`).
            | Some(Token::True) | Some(Token::False)
            | Some(Token::Set) | Some(Token::Eval) | Some(Token::Exec)
            | Some(Token::Trap) | Some(Token::Wait) | Some(Token::Shopt)
            | Some(Token::Let) | Some(Token::Break) | Some(Token::Continue)
            | Some(Token::Return) | Some(Token::Exit) | Some(Token::Export)
            | Some(Token::Readonly) | Some(Token::Local) | Some(Token::Declare)
            | Some(Token::Typeset) | Some(Token::Unset) | Some(Token::Shift)
    ) {
        let mut combined = String::new();
        loop {
            match lexer.peek() {
                Some(Token::Identifier)
                | Some(Token::Number)
                | Some(Token::Float)
                | Some(Token::PaddedNumber)
                | Some(Token::HexNumber)
                | Some(Token::Slash)
                | Some(Token::Dot)
                | Some(Token::Range)
                | Some(Token::Plus)
                | Some(Token::Minus)
                | Some(Token::Escape)
                | Some(Token::EscapedDoubleQuote) | Some(Token::EscapedSingleQuote) | Some(Token::EscapedBacktick)
            | Some(Token::Colon)
                | Some(Token::Star)
// Test-operator tokens are intentionally included so combined

// short flags (`rm -rf`, `echo -rf`) re-join into ONE literal

// instead of lexing as `-r` + `f`. The lexer emits them as

// distinct tokens for the test-expression parsers (`[ -f x ]`),

// which consume them directly; here in argument position the

// whitespace in the source is the discriminator — `-rf` combines,

// `-r f` stays two args, exactly like bash. (History: before this,

// `rm -rf x` and `rm -r f x` parsed identically and rm.rs had a

// workaround that conflated them, eating a real file named `f`.)

| Some(Token::Eq) | Some(Token::Ne) | Some(Token::Lt) | Some(Token::Le)

| Some(Token::Gt) | Some(Token::Ge) | Some(Token::Zero) | Some(Token::NonZero)

| Some(Token::File) | Some(Token::Directory) | Some(Token::Exists)

| Some(Token::Readable) | Some(Token::Writable) | Some(Token::Executable)

| Some(Token::Size) | Some(Token::Symlink) | Some(Token::SymlinkH)

| Some(Token::PipeFile) | Some(Token::Socket) | Some(Token::Block)

| Some(Token::Character) | Some(Token::SetGid) | Some(Token::Sticky)

| Some(Token::SetUid) | Some(Token::Owned) | Some(Token::GroupOwned)

| Some(Token::Modified) | Some(Token::NewerThan) | Some(Token::OlderThan)

| Some(Token::SameFile)

                | Some(Token::Percent)
                | Some(Token::Comma)
                | Some(Token::Question)
                | Some(Token::BraceClose)
                | Some(Token::TestBracket)
                | Some(Token::TestBracketClose)
                | Some(Token::Assign)
                | Some(Token::Dollar)
                // Keywords that can appear in argument position
                | Some(Token::If) | Some(Token::Then) | Some(Token::Else) | Some(Token::Elif)
                | Some(Token::Fi) | Some(Token::Do) | Some(Token::Done)
                | Some(Token::While) | Some(Token::Until) | Some(Token::For)
                | Some(Token::Case) | Some(Token::Esac) | Some(Token::In)
                | Some(Token::Select) | Some(Token::Function) | Some(Token::Source)
                // `true`/`false` are reserved only as WHOLE words in bash; when
                // the lexer's keyword token arrives mid-word (`/bin/false`,
                // `a=true`) it is ordinary text and must continue the word.
                | Some(Token::True) | Some(Token::False)
                // Builtin-name keywords are whole-word-only too; mid-word they
                // are text (`\${v+set}` must not split at `set`).
                | Some(Token::Set) | Some(Token::Eval) | Some(Token::Exec)
                | Some(Token::Trap) | Some(Token::Wait) | Some(Token::Shopt)
                | Some(Token::Let) | Some(Token::Break) | Some(Token::Continue)
                | Some(Token::Return) | Some(Token::Exit) | Some(Token::Export)
                | Some(Token::Readonly) | Some(Token::Local) | Some(Token::Declare)
                | Some(Token::Typeset) | Some(Token::Unset) | Some(Token::Shift)
                => {
                    // For $, check if the NEXT token is a variable name
                    // (Identifier or Number). If so, break out so that
                    // parse_variable_expansion handles the variable reference.
                    if matches!(lexer.peek(), Some(Token::Dollar)) {
                        let is_var_ref = lexer.peek_n(1).map(|t| {
                            matches!(t, Token::Identifier | Token::Number)
                        }).unwrap_or(false);
                        if is_var_ref {
                            break;
                        }
                    }
                    // Append raw token text and consume
                    if let Some(text) = lexer.get_current_text() {
                        combined.push_str(&text);
                        lexer.next();
                        // If this was an escape character, also consume and append
                        // the escaped character that follows (e.g. \$ -> literal $)
                        if matches!(text.as_str(), "\\") {
                            if let Some(escaped_text) = lexer.get_current_text() {
                                combined.push_str(&escaped_text);
                                lexer.next();
                            }
                        }
                    } else {
                        break;
                    }
                }
                _ => break,
            }
        }
        // If the next token is a BraceOpen, merge the combined literal as
        // a prefix of the brace expansion so that `*.{txt,log,dat}` becomes
        // a BraceExpansion with prefix "*." and items ["txt","log","dat"].
        if matches!(lexer.peek(), Some(Token::BraceOpen)) {
            let brace_word = parse_brace_expansion(lexer)?;
            if let Word::BraceExpansion(mut be, _) = brace_word {
                be.prefix = Some(combined);
                // After the closing brace, consume any immediately adjacent
                // literal text (Identifier, Number, Dot, etc.) as the suffix.
                // This handles `{a,b}suf` where the trailing literal is
                // not followed by another brace expansion.
                let mut suffix = String::new();
                while let Some(tok) = lexer.peek() {
                    match tok {
                        Token::Identifier
                        | Token::Number
                        | Token::Float
                        | Token::PaddedNumber
                        | Token::HexNumber
                        | Token::Slash
                        | Token::Dot
                        | Token::Range
                        | Token::Plus
                        | Token::Minus
                        | Token::Escape
                        | Token::Colon
                        | Token::Star
                        | Token::Percent
                        | Token::Comma
                        | Token::Question
                        | Token::BraceClose
                        | Token::TestBracket
                        | Token::TestBracketClose
                        | Token::Assign
                        | Token::Dollar => {
                            // Stop at Dollar if followed by a variable name
                            // (that would be a new variable expansion)
                            if matches!(tok, Token::Dollar) {
                                let is_var_ref = lexer
                                    .peek_n(1)
                                    .map(|t| matches!(t, Token::Identifier | Token::Number))
                                    .unwrap_or(false);
                                if is_var_ref {
                                    break;
                                }
                            }
                            if let Some(text) = lexer.get_current_text() {
                                suffix.push_str(&text);
                                lexer.next();
                                // Handle escape sequences like in the merge loop
                                if matches!(text.as_str(), "\\") {
                                    if let Some(escaped_text) = lexer.get_current_text() {
                                        suffix.push_str(&escaped_text);
                                        lexer.next();
                                    }
                                }
                            } else {
                                break;
                            }
                        }
                        _ => break,
                    }
                }
                if !suffix.is_empty() {
                    be.suffix = Some(suffix);
                }
                return Ok(Word::BraceExpansion(be, None));
            }
        }

        // Check for immediately adjacent quoted fragments (no whitespace)
        // before skipping whitespace, so `of="$tmpf"` is merged into one word.
        let mut word = Word::Literal(combined, None);
        merge_contiguous_quoted_fragments(lexer, &mut word)?;
        // Skip inline whitespace after consuming the word
        lexer.skip_inline_whitespace_and_comments();
        return Ok(word);
    }

    let result = match lexer.peek() {
        Some(Token::Identifier) => Ok(Word::Literal(lexer.get_identifier_text()?, None)),
        Some(Token::Number) => Ok(Word::Literal(lexer.get_number_text()?, None)),
        Some(Token::Float) => Ok(Word::Literal(lexer.get_raw_token_text()?, None)),
        Some(Token::PaddedNumber) => Ok(Word::Literal(lexer.get_raw_token_text()?, None)),
        Some(Token::HexNumber) => Ok(Word::Literal(lexer.get_raw_token_text()?, None)),
        Some(Token::DoubleQuote) => {
            // Handle a bare DoubleQuote that logos could not match as a full
            // DoubleQuotedString (e.g. because of backslash-newline continuation
            // inside the string). Scan forward through the raw input bytes to
            // find the matching closing quote, resolving backslash-newlines.
            let whole = lexer.scan_double_quoted_string()?;
            // Create a temporary lexer from the cleaned string and parse it
            // as a normal double-quoted string.
            let mut sub_lexer = Lexer::new(&whole);
            if let Some(Token::DoubleQuotedString) = sub_lexer.peek() {
                Ok(parse_string_interpolation(&mut sub_lexer)?)
            } else {
                // Fallback: return the content as a literal
                let inner = if whole.len() >= 2 && whole.as_bytes()[0] == b'"' {
                    &whole[1..]
                } else {
                    &whole
                };
                let inner = if inner.ends_with('"') {
                    &inner[..inner.len() - 1]
                } else {
                    inner
                };
                Ok(Word::Literal(inner.to_string(), None))
            }
        }
        Some(Token::DoubleQuotedString) => {
            // Always parse as string interpolation for double-quoted strings
            // This handles both strings and strings with variables
            Ok(parse_string_interpolation(lexer)?)
        }
        Some(Token::SingleQuotedString) => {
            let quoted_text = lexer.get_string_text()?;
            // Strip the outer quotes from single-quoted strings
            let content = if quoted_text.starts_with("'") && quoted_text.ends_with("'") {
                quoted_text[1..quoted_text.len() - 1].to_string()
            } else {
                quoted_text
            };
            Ok(Word::Literal(content, Some(())))
        }
        Some(Token::SingleQuote) => {
            // Handle a bare single-quote token that wasn't paired into
            // a SingleQuotedString by the lexer (e.g. after heredoc
            // re-tokenization or multi-line single-quoted strings).
            // Scan forward through the raw input to find the matching
            // closing quote.
            let cur = lexer.current;
            let start = if let Some((_, s, _)) = lexer.tokens.get(cur) {
                *s
            } else {
                let pos = lexer.current_position();
                let (line, col) = lexer.offset_to_line_col(pos);
                return Err(ParserError::UnexpectedToken {
                    token: Token::SingleQuote,
                    line,
                    col,
                });
            };
            let bytes = lexer.input.as_bytes();
            let mut pos = start + 1;
            while pos < bytes.len() && bytes[pos] != b'\'' {
                pos += 1;
            }
            let content = if pos < bytes.len() {
                // Found matching close quote
                let end = pos + 1;
                // Advance lexer past all tokens covered by this span
                while lexer.current < lexer.tokens.len() && lexer.tokens[lexer.current].2 <= end {
                    lexer.current += 1;
                }
                lexer.input[start + 1..pos].to_string()
            } else {
                // No matching close quote found - treat the rest as literal
                lexer.current = lexer.tokens.len();
                lexer.input[start + 1..].to_string()
            };
            Ok(Word::Literal(content, Some(())))
        }
        Some(Token::BacktickString) => parse_backtick_command_substitution(lexer),
        Some(Token::DollarSingleQuotedString) => Ok(parse_ansic_quoted_string(lexer)?),
        Some(Token::DollarDoubleQuotedString) => Ok(parse_string_interpolation(lexer)?),
        Some(Token::BraceOpen) => {
            let mut be_word = parse_brace_expansion(lexer)?;
            // After the closing brace, consume immediately adjacent
            // literal text as suffix (e.g. `{a,b}suf`).
            if let Word::BraceExpansion(ref mut be, _) = be_word {
                let mut suffix = String::new();
                while let Some(tok) = lexer.peek() {
                    match tok {
                        Token::Identifier
                        | Token::Number
                        | Token::Float
                        | Token::PaddedNumber
                        | Token::HexNumber
                        | Token::Slash
                        | Token::Dot
                        | Token::Range
                        | Token::Plus
                        | Token::Minus
                        | Token::Escape
                        | Token::Colon
                        | Token::Star
                        | Token::Percent
                        | Token::Comma
                        | Token::Question
                        | Token::BraceClose
                        | Token::TestBracket
                        | Token::TestBracketClose
                        | Token::Assign
                        | Token::Dollar => {
                            if matches!(tok, Token::Dollar) {
                                let is_var_ref = lexer
                                    .peek_n(1)
                                    .map(|t| matches!(t, Token::Identifier | Token::Number))
                                    .unwrap_or(false);
                                if is_var_ref {
                                    break;
                                }
                            }
                            if let Some(text) = lexer.get_current_text() {
                                suffix.push_str(&text);
                                lexer.next();
                                if matches!(text.as_str(), "\\") {
                                    if let Some(escaped_text) = lexer.get_current_text() {
                                        suffix.push_str(&escaped_text);
                                        lexer.next();
                                    }
                                }
                            } else {
                                break;
                            }
                        }
                        _ => break,
                    }
                }
                if !suffix.is_empty() {
                    be.suffix = Some(suffix);
                }
            }
            Ok(be_word)
        }
        Some(Token::Source) => {
            // Treat standalone 'source' as a normal word (e.g., `source file.sh`)
            lexer.next();
            Ok(Word::Literal("source".to_string(), None))
        }
        Some(Token::Set) => {
            // Treat standalone 'set' as a normal word (e.g., `set -euo pipefail`)
            lexer.next();
            Ok(Word::Literal("set".to_string(), None))
        }
        Some(Token::Declare) => {
            // Treat standalone 'declare' as a normal word (e.g., `declare -a arr`)
            lexer.next();
            Ok(Word::Literal("declare".to_string(), None))
        }
        Some(Token::Unset) => {
            // Treat standalone 'unset' as a normal word (e.g., `unset var`)
            lexer.next();
            Ok(Word::Literal("unset".to_string(), None))
        }
        Some(Token::Export) => {
            // Treat standalone 'export' as a normal word (e.g., `export PATH`)
            lexer.next();
            Ok(Word::Literal("export".to_string(), None))
        }
        Some(Token::Readonly) => {
            // Treat standalone 'readonly' as a normal word (e.g., `readonly VAR`)
            lexer.next();
            Ok(Word::Literal("readonly".to_string(), None))
        }
        Some(Token::Typeset) => {
            // Treat standalone 'typeset' as a normal word (e.g., `typeset -i var`)
            lexer.next();
            Ok(Word::Literal("typeset".to_string(), None))
        }
        Some(Token::Local) => {
            // Treat standalone 'local' as a normal word (e.g., `local var`)
            lexer.next();
            Ok(Word::Literal("local".to_string(), None))
        }
        Some(Token::Shift) => {
            // Treat standalone 'shift' as a normal word (e.g., `shift 2`)
            lexer.next();
            Ok(Word::Literal("shift".to_string(), None))
        }
        Some(Token::Eval) => {
            // Treat standalone 'eval' as a normal word (e.g., `eval $cmd`)
            lexer.next();
            Ok(Word::Literal("eval".to_string(), None))
        }
        Some(Token::Exec) => {
            // Treat standalone 'exec' as a normal word (e.g., `exec cmd`)
            lexer.next();
            Ok(Word::Literal("exec".to_string(), None))
        }
        Some(Token::Trap) => {
            // Treat standalone 'trap' as a normal word (e.g., `trap 'echo' INT`)
            lexer.next();
            Ok(Word::Literal("trap".to_string(), None))
        }
        Some(Token::Wait) => {
            // Treat standalone 'wait' as a normal word (e.g., `wait $pid`)
            lexer.next();
            Ok(Word::Literal("wait".to_string(), None))
        }
        Some(Token::Exit) => {
            // Treat standalone 'exit' as a normal word (e.g., `exit 0`)
            lexer.next();
            Ok(Word::Literal("exit".to_string(), None))
        }
        Some(Token::Range) => {
            // Treat standalone '..' as a literal (e.g., `cd ..`)
            lexer.next();
            Ok(Word::Literal("..".to_string(), None))
        }
        Some(Token::Star) | Some(Token::Percent) => {
            // Treat standalone '*' as a literal (e.g., `ls *`)
            lexer.next();
            Ok(Word::Literal("*".to_string(), None))
        }
        Some(Token::Dot) => {
            // Treat standalone '.' as a literal (e.g., `ls .`)
            lexer.next();
            Ok(Word::Literal(".".to_string(), None))
        }
        Some(Token::TestBracket) => {
            // Treat [...] expressions as literals (case patterns, array subscripts, etc.)
            let mut text = String::from("[");
            lexer.next(); // consume [
            loop {
                match lexer.peek() {
                    Some(Token::TestBracketClose) => {
                        text.push(']');
                        lexer.next();
                        break;
                    }
                    Some(Token::Escape) => {
                        text.push('\\');
                        lexer.next();
                        if let Some(escaped) = lexer.get_current_text() {
                            text.push_str(&escaped);
                            lexer.next();
                        }
                    }
                    _ => {
                        if let Some(t) = lexer.get_current_text() {
                            text.push_str(&t);
                        }
                        lexer.next();
                    }
                }
            }
            Ok(Word::Literal(text, None))
        }
        Some(Token::Slash) => {
            // Treat standalone '/' as a literal (e.g., `cd /`)
            lexer.next();
            Ok(Word::Literal("/".to_string(), None))
        }
        // Test operators
        Some(Token::File) => {
            lexer.next();
            Ok(Word::Literal("-f".to_string(), None))
        }
        Some(Token::Directory) => {
            lexer.next();
            Ok(Word::Literal("-d".to_string(), None))
        }
        Some(Token::Exists) => {
            lexer.next();
            Ok(Word::Literal("-e".to_string(), None))
        }
        Some(Token::Readable) => {
            lexer.next();
            Ok(Word::Literal("-r".to_string(), None))
        }
        Some(Token::Writable) => {
            lexer.next();
            Ok(Word::Literal("-w".to_string(), None))
        }
        Some(Token::Executable) => {
            lexer.next();
            Ok(Word::Literal("-x".to_string(), None))
        }
        Some(Token::Size) => {
            lexer.next();
            Ok(Word::Literal("-s".to_string(), None))
        }
        Some(Token::Symlink) => {
            lexer.next();
            Ok(Word::Literal("-L".to_string(), None))
        }
        Some(Token::TestBracketClose) => {
            lexer.next();
            Ok(Word::Literal("]".to_string(), None))
        }
        Some(Token::Tilde) => {
            // Treat standalone '~' as a literal (e.g., `cd ~`)
            lexer.next();
            Ok(Word::Literal("~".to_string(), None))
        }
        Some(Token::LongOption) => {
            // Treat long options like --color=always as literals
            let mut text = lexer.get_raw_token_text()?;
            // If long option ends with =, merge with following quoted string
            // e.g. --long-option="value with spaces" should be one argument
            if text.ends_with('=') {
                if let Some(next) = lexer.peek() {
                    match next {
                        Token::DoubleQuotedString => {
                            let quoted = lexer.get_string_text()?;
                            let inner = if quoted.starts_with('"') && quoted.ends_with('"') {
                                &quoted[1..quoted.len() - 1]
                            } else {
                                &quoted
                            };
                            // If the quoted value contains an expansion
                            // (`--x="${VAR}"`), flattening it into the literal
                            // would lose the variable reference (the generated
                            // Perl then prints `\${VAR}` literally).  Parse the
                            // quoted content as an interpolation word and keep
                            // the prefix as a literal part.
                            if inner.contains('$') {
                                let prefix = text.clone();
                                if let Ok(interp) =
                                    parse_string_interpolation_from_literal(inner)
                                {
                                    let mut parts = vec![StringPart::Literal(prefix)];
                                    parts.extend(interp.parts);
                                    return Ok(Word::StringInterpolation(
                                        StringInterpolation { parts },
                                        None,
                                    ));
                                }
                            }
                            text.push_str(inner);
                        }
                        Token::SingleQuotedString => {
                            let quoted = lexer.get_string_text()?;
                            let inner = if quoted.starts_with('\'') && quoted.ends_with('\'') {
                                &quoted[1..quoted.len() - 1]
                            } else {
                                &quoted
                            };
                            text.push_str(inner);
                        }
                        _ => {}
                    }
                }
            } else {
                // Strip quotes from value if the regex captured them as part of the token
                // (e.g. --option="value" or --option='value')
                if let Some(eq_pos) = text.find('=') {
                    let value_part = &text[eq_pos + 1..];
                    if value_part.len() >= 2 {
                        if (value_part.starts_with('"') && value_part.ends_with('"'))
                            || (value_part.starts_with('\'') && value_part.ends_with('\''))
                        {
                            let inner = &value_part[1..value_part.len() - 1];
                            // `--x="${X}"` — the quoted value holds an expansion;
                            // keep it as a real interpolation so the generated
                            // Perl substitutes $X instead of printing `\${X}`.
                            if inner.contains('$') {
                                if let Ok(interp) =
                                    parse_string_interpolation_from_literal(inner)
                                {
                                    let mut parts =
                                        vec![StringPart::Literal(format!("{}=", &text[..eq_pos]))];
                                    parts.extend(interp.parts);
                                    return Ok(Word::StringInterpolation(
                                        StringInterpolation { parts },
                                        None,
                                    ));
                                }
                            }
                            text = format!("{}={}", &text[..eq_pos], inner);
                        }
                    }
                }
            }
            Ok(Word::Literal(text, None))
        }
        Some(Token::RegexPattern) => {
            // Treat regex patterns as literals
            let text = lexer.get_raw_token_text()?;
            Ok(Word::Literal(text, None))
        }
        Some(Token::RegexMatch) => {
            // Treat regex match operator as literal
            let text = lexer.get_raw_token_text()?;
            Ok(Word::Literal(text, None))
        }
        Some(Token::NameFlag) | Some(Token::MaxDepthFlag) | Some(Token::TypeFlag) => {
            // Treat command-line flags as literals
            let text = lexer.get_raw_token_text()?;
            Ok(Word::Literal(text, None))
        }
        Some(Token::Minus) => {
            // Handle minus tokens like -l, -c, etc.
            // Consume the minus and combine with following identifier or number if present
            lexer.next(); // consume the minus
            let mut combined = "-".to_string();

            // Look ahead to see if there's an identifier or number following
            if let Some(Token::Identifier) = lexer.peek() {
                let identifier = lexer.get_identifier_text()?;
                combined.push_str(&identifier);
            } else if let Some(Token::Number) = lexer.peek() {
                let number = lexer.get_number_text()?;
                combined.push_str(&number);
            }

            Ok(Word::Literal(combined, None))
        }
        Some(Token::Assign)
        | Some(Token::Character)
        | Some(Token::NonZero)
        | Some(Token::SymlinkH)
        | Some(Token::PipeFile)
        | Some(Token::Socket)
        | Some(Token::Block)
        | Some(Token::SetGid)
        | Some(Token::Sticky)
        | Some(Token::SetUid)
        | Some(Token::Owned)
        | Some(Token::GroupOwned)
        | Some(Token::Modified)
        | Some(Token::Eq)
        | Some(Token::Ne)
        | Some(Token::Lt)
        | Some(Token::Le)
        | Some(Token::Gt)
        | Some(Token::Ge)
        | Some(Token::Zero)
        | Some(Token::SameFile)
        | Some(Token::NewerThan)
        | Some(Token::OlderThan) => {
            // Handle test operator tokens like -e, -f, -d, -ef, -nt, -ot, etc.
            // These are already complete flags, just get their text
            let text = lexer.get_raw_token_text()?;
            Ok(Word::Literal(text, None))
        }
        Some(Token::Dollar) => Ok(parse_variable_expansion(lexer)?),
        Some(Token::DollarBrace)
        | Some(Token::DollarParen)
        | Some(Token::DollarHashSimple)
        | Some(Token::DollarAtSimple)
        | Some(Token::DollarStarSimple)
        | Some(Token::DollarQuestion)
        | Some(Token::DollarDollar)
        | Some(Token::DollarBang)
        | Some(Token::DollarMinus)
        | Some(Token::DollarBraceHash)
        | Some(Token::DollarBraceBang)
        | Some(Token::DollarBraceStar)
        | Some(Token::DollarBraceAt)
        | Some(Token::DollarBraceHashStar)
        | Some(Token::DollarBraceHashAt)
        | Some(Token::DollarBraceBangStar)
        | Some(Token::DollarBraceBangAt) => Ok(parse_variable_expansion(lexer)?),
        Some(Token::Arithmetic) | Some(Token::ArithmeticEval) => {
            Ok(parse_arithmetic_expression(lexer)?)
        }
        Some(Token::ArithmeticBracket) => Ok(parse_arithmetic_bracket(lexer)?),
        Some(Token::True) => {
            // Treat standalone 'true' as a normal word (e.g., `true` or `command || true`)
            lexer.next();
            Ok(Word::Literal("true".to_string(), None))
        }
        Some(Token::False) => {
            // Treat standalone 'false' as a normal word (e.g., `false` or `command && false`)
            lexer.next();
            Ok(Word::Literal("false".to_string(), None))
        }
        Some(Token::ParenOpen) => {
            let text = lexer.capture_parenthetical_text()?;
            Ok(Word::Literal(text, None))
        }
        token => {
            // If we encounter a shell keyword token in argument position,
            // treat it as a literal word rather than failing.
            match token {
                Some(Token::If)
                | Some(Token::Then)
                | Some(Token::Else)
                | Some(Token::Elif)
                | Some(Token::Fi)
                | Some(Token::Do)
                | Some(Token::Done)
                | Some(Token::While)
                | Some(Token::Until)
                | Some(Token::For)
                | Some(Token::Case)
                | Some(Token::Esac)
                | Some(Token::In)
                | Some(Token::Select)
                | Some(Token::Function)
                | Some(Token::Bang)
                | Some(Token::Let)
                | Some(Token::Break)
                | Some(Token::Continue)
                | Some(Token::Return)
                | Some(Token::Exit)
                | Some(Token::Shift)
                | Some(Token::Eval)
                | Some(Token::Exec)
                | Some(Token::Source)
                | Some(Token::Trap)
                | Some(Token::Wait)
                | Some(Token::Unset)
                | Some(Token::Set)
                | Some(Token::Export)
                | Some(Token::Readonly)
                | Some(Token::Declare)
                | Some(Token::Typeset)
                | Some(Token::Local) => {
                    let text = lexer.get_current_text().unwrap_or_default();
                    lexer.next();
                    Ok(Word::Literal(text, None))
                }
                Some(Token::Question) => {
                    // A standalone ? in word position is a valid glob character
                    lexer.next();
                    Ok(Word::Literal("?".to_string(), None))
                }
                _ => {
                    let token = token.unwrap_or(Token::Identifier);
                    // Use the actual byte offset of the current token for error position
                    if let Some((_, start, _)) = lexer.tokens.get(lexer.current) {
                        let (line, col) = lexer.offset_to_line_col(*start);
                        Err(ParserError::UnexpectedToken { token, line, col })
                    } else {
                        let current_pos = lexer.current_position();
                        let (line, col) = lexer.offset_to_line_col(current_pos);
                        Err(ParserError::UnexpectedToken { token, line, col })
                    }
                }
            }
        }
    };

    let mut result = result?;
    merge_contiguous_quoted_fragments(lexer, &mut result)?;

    // Skip inline whitespace after consuming the word
    lexer.skip_inline_whitespace_and_comments();

    Ok(result)
}

/// Parse a word without skipping newlines at the end.
/// This is used specifically for argument parsing where we want to preserve newlines.
pub fn parse_word_no_newline_skip(lexer: &mut Lexer) -> Result<Word, ParserError> {
    let w = parse_word_no_newline_skip_inner(lexer)?;
    append_adjacent_cr(lexer, w)
}

fn parse_word_no_newline_skip_inner(lexer: &mut Lexer) -> Result<Word, ParserError> {
    if let Some(word) = parse_at_prefixed_word(lexer) {
        return Ok(word);
    }

    // When parsing command arguments, preserve token boundaries between
    // whitespace-separated words. Adjacent quoted fragments are only merged
    // by parse_word(), which is used in contexts that need that behavior.
    let start_pos = lexer.current_position();

    // Combine contiguous bare-word tokens (identifiers, numbers, slashes, dots, plus, minus, colons,
    // and compound assignment operators like +=) into a single literal.
    // This handles filenames like "file.txt" by combining Identifier + Dot + Identifier
    // and also handles find arguments like "+1M" by combining Plus + Number + Identifier
    // and let arguments like "bits+=${#val}" by combining Identifier + PlusAssign + ...
    if matches!(
        lexer.peek(),
        Some(Token::Identifier)
            | Some(Token::Number)
            | Some(Token::Float)
            | Some(Token::PaddedNumber)
            | Some(Token::HexNumber)
            | Some(Token::Slash)
            | Some(Token::Dot)
            | Some(Token::Range)
            | Some(Token::Plus)
            | Some(Token::Minus)
            | Some(Token::Escape)
            | Some(Token::EscapedDoubleQuote) | Some(Token::EscapedSingleQuote) | Some(Token::EscapedBacktick)
            | Some(Token::Colon)
            | Some(Token::Star)
// Test-operator tokens are intentionally included so combined

// short flags (`rm -rf`, `echo -rf`) re-join into ONE literal

// instead of lexing as `-r` + `f`. The lexer emits them as

// distinct tokens for the test-expression parsers (`[ -f x ]`),

// which consume them directly; here in argument position the

// whitespace in the source is the discriminator — `-rf` combines,

// `-r f` stays two args, exactly like bash. (History: before this,

// `rm -rf x` and `rm -r f x` parsed identically and rm.rs had a

// workaround that conflated them, eating a real file named `f`.)

| Some(Token::Eq) | Some(Token::Ne) | Some(Token::Lt) | Some(Token::Le)

| Some(Token::Gt) | Some(Token::Ge) | Some(Token::Zero) | Some(Token::NonZero)

| Some(Token::File) | Some(Token::Directory) | Some(Token::Exists)

| Some(Token::Readable) | Some(Token::Writable) | Some(Token::Executable)

| Some(Token::Size) | Some(Token::Symlink) | Some(Token::SymlinkH)

| Some(Token::PipeFile) | Some(Token::Socket) | Some(Token::Block)

| Some(Token::Character) | Some(Token::SetGid) | Some(Token::Sticky)

| Some(Token::SetUid) | Some(Token::Owned) | Some(Token::GroupOwned)

| Some(Token::Modified) | Some(Token::NewerThan) | Some(Token::OlderThan)

| Some(Token::SameFile)

            | Some(Token::Percent)
            | Some(Token::Comma)
            | Some(Token::Question)
            | Some(Token::BraceClose)
            | Some(Token::TestBracket)
            | Some(Token::TestBracketClose)
            | Some(Token::Equality)
            | Some(Token::Caret)
            | Some(Token::PlusAssign)
            | Some(Token::MinusAssign)
            | Some(Token::StarAssign)
            | Some(Token::SlashAssign)
            | Some(Token::PercentAssign)
            | Some(Token::Assign)
            // Keywords that can appear in argument position (e.g. `dd if=/dev/zero`)
            | Some(Token::If) | Some(Token::Then) | Some(Token::Else) | Some(Token::Elif)
            | Some(Token::Fi) | Some(Token::Do) | Some(Token::Done)
            | Some(Token::While) | Some(Token::Until) | Some(Token::For)
            | Some(Token::Case) | Some(Token::Esac) | Some(Token::In)
            | Some(Token::Select) | Some(Token::Function) | Some(Token::Source)
            // `true`/`false` and the builtin names below are reserved only as
            // WHOLE words; glued into a word they are ordinary text. The
            // escaped `${…}` payload is such a context: `echo \${v+set}`
            // lexes `set` as Token::Set, and stopping there split the word
            // into `\${v+` + `set}` (bash prints one word, `${v+set}`).
            | Some(Token::True) | Some(Token::False)
            | Some(Token::Set) | Some(Token::Eval) | Some(Token::Exec)
            | Some(Token::Trap) | Some(Token::Wait) | Some(Token::Shopt)
            | Some(Token::Let) | Some(Token::Break) | Some(Token::Continue)
            | Some(Token::Return) | Some(Token::Exit) | Some(Token::Export)
            | Some(Token::Readonly) | Some(Token::Local) | Some(Token::Declare)
            | Some(Token::Typeset) | Some(Token::Unset) | Some(Token::Shift)
    ) {
        let mut combined = String::new();
        loop {
            match lexer.peek() {
                Some(Token::Identifier)
                | Some(Token::Number)
                | Some(Token::Float)
                | Some(Token::PaddedNumber)
                | Some(Token::HexNumber)
                | Some(Token::Slash)
                | Some(Token::Dot)
                | Some(Token::Range)
                | Some(Token::Plus)
                | Some(Token::Minus)
                | Some(Token::Escape)
                | Some(Token::EscapedDoubleQuote) | Some(Token::EscapedSingleQuote) | Some(Token::EscapedBacktick)
            | Some(Token::Colon)
                | Some(Token::Star)
// Test-operator tokens are intentionally included so combined

// short flags (`rm -rf`, `echo -rf`) re-join into ONE literal

// instead of lexing as `-r` + `f`. The lexer emits them as

// distinct tokens for the test-expression parsers (`[ -f x ]`),

// which consume them directly; here in argument position the

// whitespace in the source is the discriminator — `-rf` combines,

// `-r f` stays two args, exactly like bash. (History: before this,

// `rm -rf x` and `rm -r f x` parsed identically and rm.rs had a

// workaround that conflated them, eating a real file named `f`.)

| Some(Token::Eq) | Some(Token::Ne) | Some(Token::Lt) | Some(Token::Le)

| Some(Token::Gt) | Some(Token::Ge) | Some(Token::Zero) | Some(Token::NonZero)

| Some(Token::File) | Some(Token::Directory) | Some(Token::Exists)

| Some(Token::Readable) | Some(Token::Writable) | Some(Token::Executable)

| Some(Token::Size) | Some(Token::Symlink) | Some(Token::SymlinkH)

| Some(Token::PipeFile) | Some(Token::Socket) | Some(Token::Block)

| Some(Token::Character) | Some(Token::SetGid) | Some(Token::Sticky)

| Some(Token::SetUid) | Some(Token::Owned) | Some(Token::GroupOwned)

| Some(Token::Modified) | Some(Token::NewerThan) | Some(Token::OlderThan)

| Some(Token::SameFile)

                | Some(Token::Percent)
                | Some(Token::Comma)
                | Some(Token::Question)
                | Some(Token::BraceClose)
                | Some(Token::TestBracket)
                | Some(Token::TestBracketClose)
                | Some(Token::Equality)
                | Some(Token::Caret)
                | Some(Token::PlusAssign)
                | Some(Token::MinusAssign)
                | Some(Token::StarAssign)
                | Some(Token::SlashAssign)
                | Some(Token::PercentAssign)
                | Some(Token::Assign)
                | Some(Token::Dollar)
                // Keywords that can appear in argument position
                | Some(Token::If) | Some(Token::Then) | Some(Token::Else) | Some(Token::Elif)
                | Some(Token::Fi) | Some(Token::Do) | Some(Token::Done)
                | Some(Token::While) | Some(Token::Until) | Some(Token::For)
                | Some(Token::Case) | Some(Token::Esac) | Some(Token::In)
                | Some(Token::Select) | Some(Token::Function) | Some(Token::Source)
                // `true`/`false` are reserved only as WHOLE words in bash; when
                // the lexer's keyword token arrives mid-word (`/bin/false`,
                // `a=true`) it is ordinary text and must continue the word.
                | Some(Token::True) | Some(Token::False)
                // Builtin-name keywords are whole-word-only too; mid-word they
                // are text (`\${v+set}` must not split at `set`).
                | Some(Token::Set) | Some(Token::Eval) | Some(Token::Exec)
                | Some(Token::Trap) | Some(Token::Wait) | Some(Token::Shopt)
                | Some(Token::Let) | Some(Token::Break) | Some(Token::Continue)
                | Some(Token::Return) | Some(Token::Exit) | Some(Token::Export)
                | Some(Token::Readonly) | Some(Token::Local) | Some(Token::Declare)
                | Some(Token::Typeset) | Some(Token::Unset) | Some(Token::Shift)
                => {
                    // For $, check if the NEXT token is a variable name
                    // (Identifier or Number). If so, break out so that
                    // parse_variable_expansion handles the variable reference.
                    if matches!(lexer.peek(), Some(Token::Dollar)) {
                        let is_var_ref = lexer.peek_n(1).map(|t| {
                            matches!(t, Token::Identifier | Token::Number)
                        }).unwrap_or(false);
                        if is_var_ref {
                            break;
                        }
                    }
                    // Append raw token text and consume
                    if let Some(text) = lexer.get_current_text() {
                        combined.push_str(&text);
                        lexer.next();
                        // If this was an escape character, also consume and append
                        // the escaped character that follows (e.g. \$ -> literal $)
                        if matches!(text.as_str(), "\\") {
                            if let Some(escaped_text) = lexer.get_current_text() {
                                combined.push_str(&escaped_text);
                                lexer.next();
                            }
                        }
                    } else {
                        break;
                    }
                }
                _ => break,
            }
        }
        // If the next token is a BraceOpen, merge the combined literal as
        // a prefix of the brace expansion so that `file.{txt,md}` becomes
        // a BraceExpansion with prefix "file." and items ["txt","md"].
        if matches!(lexer.peek(), Some(Token::BraceOpen)) {
            let brace_word = parse_brace_expansion(lexer)?;
            if let Word::BraceExpansion(mut be, _) = brace_word {
                be.prefix = Some(combined);
                // After the closing brace, consume any immediately adjacent
                // literal text (Identifier, Number, Dot, etc.) as the suffix.
                // This handles `{a,b}suf` where the trailing literal is
                // not followed by another brace expansion.
                let mut suffix = String::new();
                while let Some(tok) = lexer.peek() {
                    match tok {
                        Token::Identifier
                        | Token::Number
                        | Token::Float
                        | Token::PaddedNumber
                        | Token::HexNumber
                        | Token::Slash
                        | Token::Dot
                        | Token::Range
                        | Token::Plus
                        | Token::Minus
                        | Token::Escape
                        | Token::Colon
                        | Token::Star
                        | Token::Percent
                        | Token::Comma
                        | Token::Question
                        | Token::BraceClose
                        | Token::TestBracket
                        | Token::TestBracketClose
                        | Token::Assign
                        | Token::Dollar => {
                            // Stop at Dollar if followed by a variable name
                            // (that would be a new variable expansion)
                            if matches!(tok, Token::Dollar) {
                                let is_var_ref = lexer
                                    .peek_n(1)
                                    .map(|t| matches!(t, Token::Identifier | Token::Number))
                                    .unwrap_or(false);
                                if is_var_ref {
                                    break;
                                }
                            }
                            if let Some(text) = lexer.get_current_text() {
                                suffix.push_str(&text);
                                lexer.next();
                                // Handle escape sequences like in the merge loop
                                if matches!(text.as_str(), "\\") {
                                    if let Some(escaped_text) = lexer.get_current_text() {
                                        suffix.push_str(&escaped_text);
                                        lexer.next();
                                    }
                                }
                            } else {
                                break;
                            }
                        }
                        _ => break,
                    }
                }
                if !suffix.is_empty() {
                    be.suffix = Some(suffix);
                }
                return Ok(Word::BraceExpansion(be, None));
            }
        }
        // Check for immediately adjacent quoted fragments (no whitespace)
        // before skipping whitespace, so `of="$tmpf"` is merged into one word.
        let mut word = Word::Literal(combined, None);
        merge_contiguous_quoted_fragments(lexer, &mut word)?;
        // Skip inline whitespace after consuming the word, but NOT newlines
        lexer.skip_inline_whitespace_and_comments();
        return Ok(word);
    }

    let result = match lexer.peek() {
        Some(Token::Identifier) => Ok(Word::Literal(lexer.get_identifier_text()?, None)),
        Some(Token::Number) => Ok(Word::Literal(lexer.get_number_text()?, None)),
        Some(Token::Float) => Ok(Word::Literal(lexer.get_raw_token_text()?, None)),
        Some(Token::PaddedNumber) => Ok(Word::Literal(lexer.get_raw_token_text()?, None)),
        Some(Token::HexNumber) => Ok(Word::Literal(lexer.get_raw_token_text()?, None)),
        Some(Token::DoubleQuote) => {
            // Handle a bare DoubleQuote that logos could not match as a full
            // DoubleQuotedString (e.g. because of backslash-newline continuation
            // inside the string). Scan forward through the raw input bytes to
            // find the matching closing quote, resolving backslash-newlines.
            let whole = lexer.scan_double_quoted_string()?;
            // Create a temporary lexer from the cleaned string and parse it
            // as a normal double-quoted string.
            let mut sub_lexer = Lexer::new(&whole);
            if let Some(Token::DoubleQuotedString) = sub_lexer.peek() {
                Ok(parse_string_interpolation(&mut sub_lexer)?)
            } else {
                // Fallback: return the content as a literal
                let inner = if whole.len() >= 2 && whole.as_bytes()[0] == b'"' {
                    &whole[1..]
                } else {
                    &whole
                };
                let inner = if inner.ends_with('"') {
                    &inner[..inner.len() - 1]
                } else {
                    inner
                };
                Ok(Word::Literal(inner.to_string(), None))
            }
        }
        Some(Token::DoubleQuotedString) => {
            // Always parse as string interpolation for double-quoted strings
            // This handles both simple strings and strings with variables
            Ok(parse_string_interpolation(lexer)?)
        }
        Some(Token::SingleQuotedString) => {
            let quoted_text = lexer.get_string_text()?;
            // Strip the outer quotes from single-quoted strings
            let content = if quoted_text.starts_with("'") && quoted_text.ends_with("'") {
                quoted_text[1..quoted_text.len() - 1].to_string()
            } else {
                quoted_text
            };
            Ok(Word::Literal(content, Some(())))
        }
        Some(Token::SingleQuote) => {
            // Handle a bare single-quote token that wasn't paired into
            // a SingleQuotedString by the lexer (e.g. after heredoc
            // re-tokenization or multi-line single-quoted strings).
            // Scan forward through the raw input to find the matching
            // closing quote.
            let cur = lexer.current;
            let start = if let Some((_, s, _)) = lexer.tokens.get(cur) {
                *s
            } else {
                let pos = lexer.current_position();
                let (line, col) = lexer.offset_to_line_col(pos);
                return Err(ParserError::UnexpectedToken {
                    token: Token::SingleQuote,
                    line,
                    col,
                });
            };
            let bytes = lexer.input.as_bytes();
            let mut pos = start + 1;
            while pos < bytes.len() && bytes[pos] != b'\'' {
                pos += 1;
            }
            let content = if pos < bytes.len() {
                // Found matching close quote
                let end = pos + 1;
                // Advance lexer past all tokens covered by this span
                while lexer.current < lexer.tokens.len() && lexer.tokens[lexer.current].2 <= end {
                    lexer.current += 1;
                }
                lexer.input[start + 1..pos].to_string()
            } else {
                // No matching close quote found - treat the rest as literal
                lexer.current = lexer.tokens.len();
                lexer.input[start + 1..].to_string()
            };
            Ok(Word::Literal(content, Some(())))
        }
        Some(Token::BacktickString) => parse_backtick_command_substitution(lexer),
        Some(Token::DollarSingleQuotedString) => Ok(parse_ansic_quoted_string(lexer)?),
        Some(Token::DollarDoubleQuotedString) => Ok(parse_string_interpolation(lexer)?),
        Some(Token::BraceOpen) => {
            let mut be_word = parse_brace_expansion(lexer)?;
            // After the closing brace, consume immediately adjacent
            // literal text as suffix (e.g. `{a,b}suf`).
            if let Word::BraceExpansion(ref mut be, _) = be_word {
                let mut suffix = String::new();
                while let Some(tok) = lexer.peek() {
                    match tok {
                        Token::Identifier
                        | Token::Number
                        | Token::Float
                        | Token::PaddedNumber
                        | Token::HexNumber
                        | Token::Slash
                        | Token::Dot
                        | Token::Range
                        | Token::Plus
                        | Token::Minus
                        | Token::Escape
                        | Token::Colon
                        | Token::Star
                        | Token::Percent
                        | Token::Comma
                        | Token::Question
                        | Token::BraceClose
                        | Token::TestBracket
                        | Token::TestBracketClose
                        | Token::Assign
                        | Token::Dollar => {
                            if matches!(tok, Token::Dollar) {
                                let is_var_ref = lexer
                                    .peek_n(1)
                                    .map(|t| matches!(t, Token::Identifier | Token::Number))
                                    .unwrap_or(false);
                                if is_var_ref {
                                    break;
                                }
                            }
                            if let Some(text) = lexer.get_current_text() {
                                suffix.push_str(&text);
                                lexer.next();
                                if matches!(text.as_str(), "\\") {
                                    if let Some(escaped_text) = lexer.get_current_text() {
                                        suffix.push_str(&escaped_text);
                                        lexer.next();
                                    }
                                }
                            } else {
                                break;
                            }
                        }
                        _ => break,
                    }
                }
                if !suffix.is_empty() {
                    be.suffix = Some(suffix);
                }
            }
            Ok(be_word)
        }
        Some(Token::Source) => {
            // Treat standalone 'source' as a normal word (e.g., `source file.sh`)
            lexer.next();
            Ok(Word::Literal("source".to_string(), None))
        }
        Some(Token::Set) => {
            // Treat standalone 'set' as a normal word (e.g., `set -euo pipefail`)
            lexer.next();
            Ok(Word::Literal("set".to_string(), None))
        }
        Some(Token::Declare) => {
            // Treat standalone 'declare' as a normal word (e.g., `declare -a arr`)
            lexer.next();
            Ok(Word::Literal("declare".to_string(), None))
        }
        Some(Token::Unset) => {
            // Treat standalone 'unset' as a normal word (e.g., `unset var`)
            lexer.next();
            Ok(Word::Literal("unset".to_string(), None))
        }
        Some(Token::Export) => {
            // Treat standalone 'export' as a normal word (e.g., `export PATH`)
            lexer.next();
            Ok(Word::Literal("export".to_string(), None))
        }
        Some(Token::Readonly) => {
            // Treat standalone 'readonly' as a normal word (e.g., `readonly VAR`)
            lexer.next();
            Ok(Word::Literal("readonly".to_string(), None))
        }
        Some(Token::Typeset) => {
            // Treat standalone 'typeset' as a normal word (e.g., `typeset -i var`)
            lexer.next();
            Ok(Word::Literal("typeset".to_string(), None))
        }
        Some(Token::Local) => {
            // Treat standalone 'local' as a normal word (e.g., `local var`)
            lexer.next();
            Ok(Word::Literal("local".to_string(), None))
        }
        Some(Token::Shift) => {
            // Treat standalone 'shift' as a normal word (e.g., `shift 2`)
            lexer.next();
            Ok(Word::Literal("shift".to_string(), None))
        }
        Some(Token::Eval) => {
            // Treat standalone 'eval' as a normal word (e.g., `eval $cmd`)
            lexer.next();
            Ok(Word::Literal("eval".to_string(), None))
        }
        Some(Token::Exec) => {
            // Treat standalone 'exec' as a normal word (e.g., `exec cmd`)
            lexer.next();
            Ok(Word::Literal("exec".to_string(), None))
        }
        Some(Token::Trap) => {
            // Treat standalone 'trap' as a normal word (e.g., `trap 'echo' INT`)
            lexer.next();
            Ok(Word::Literal("trap".to_string(), None))
        }
        Some(Token::Wait) => {
            // Treat standalone 'wait' as a normal word (e.g., `wait $pid`)
            lexer.next();
            Ok(Word::Literal("wait".to_string(), None))
        }
        Some(Token::Exit) => {
            // Treat standalone 'exit' as a normal word (e.g., `exit 0`)
            lexer.next();
            Ok(Word::Literal("exit".to_string(), None))
        }
        Some(Token::Range) => {
            // Treat standalone '..' as a literal (e.g., `cd ..`)
            lexer.next();
            Ok(Word::Literal("..".to_string(), None))
        }
        Some(Token::Star) | Some(Token::Percent) | Some(Token::Question) => {
            // Treat standalone '*' as a literal (e.g., `ls *`)
            lexer.next();
            let raw = lexer.get_current_text().unwrap_or_default();
            let text = if raw.is_empty() { "*".to_string() } else { raw };
            Ok(Word::Literal(text, None))
        }
        Some(Token::Dot) => {
            // Treat standalone '.' as a literal (e.g., `ls .`)
            lexer.next();
            Ok(Word::Literal(".".to_string(), None))
        }
        Some(Token::TestBracket) => {
            // Treat [...] expressions as literals (case patterns, array subscripts, etc.)
            let mut text = String::from("[");
            lexer.next(); // consume [
            loop {
                match lexer.peek() {
                    Some(Token::TestBracketClose) => {
                        text.push(']');
                        lexer.next();
                        break;
                    }
                    Some(Token::Escape) => {
                        text.push('\\');
                        lexer.next();
                        if let Some(escaped) = lexer.get_current_text() {
                            text.push_str(&escaped);
                            lexer.next();
                        }
                    }
                    _ => {
                        if let Some(t) = lexer.get_current_text() {
                            text.push_str(&t);
                        }
                        lexer.next();
                    }
                }
            }
            Ok(Word::Literal(text, None))
        }
        Some(Token::Slash) => {
            // Treat standalone '/' as a literal (e.g., `cd /`)
            lexer.next();
            Ok(Word::Literal("/".to_string(), None))
        }
        // Test operators
        Some(Token::File) => {
            lexer.next();
            Ok(Word::Literal("-f".to_string(), None))
        }
        Some(Token::Directory) => {
            lexer.next();
            Ok(Word::Literal("-d".to_string(), None))
        }
        Some(Token::Exists) => {
            lexer.next();
            Ok(Word::Literal("-e".to_string(), None))
        }
        Some(Token::Readable) => {
            lexer.next();
            Ok(Word::Literal("-r".to_string(), None))
        }
        Some(Token::Writable) => {
            lexer.next();
            Ok(Word::Literal("-w".to_string(), None))
        }
        Some(Token::Executable) => {
            lexer.next();
            Ok(Word::Literal("-x".to_string(), None))
        }
        Some(Token::Size) => {
            lexer.next();
            Ok(Word::Literal("-s".to_string(), None))
        }
        Some(Token::Symlink) => {
            lexer.next();
            Ok(Word::Literal("-L".to_string(), None))
        }
        Some(Token::TestBracketClose) => {
            lexer.next();
            Ok(Word::Literal("]".to_string(), None))
        }
        Some(Token::Tilde) => {
            // Treat standalone '~' as a literal (e.g., `cd ~`)
            lexer.next();
            Ok(Word::Literal("~".to_string(), None))
        }
        Some(Token::LongOption) => {
            // Treat long options like --color=always as literals
            let mut text = lexer.get_raw_token_text()?;
            // If long option ends with =, merge with following quoted string
            // e.g. --long-option="value with spaces" should be one argument
            if text.ends_with('=') {
                if let Some(next) = lexer.peek() {
                    match next {
                        Token::DoubleQuotedString => {
                            let quoted = lexer.get_string_text()?;
                            let inner = if quoted.starts_with('"') && quoted.ends_with('"') {
                                &quoted[1..quoted.len() - 1]
                            } else {
                                &quoted
                            };
                            // If the quoted value contains an expansion
                            // (`--x="${VAR}"`), flattening it into the literal
                            // would lose the variable reference (the generated
                            // Perl then prints `\${VAR}` literally).  Parse the
                            // quoted content as an interpolation word and keep
                            // the prefix as a literal part.
                            if inner.contains('$') {
                                let prefix = text.clone();
                                if let Ok(interp) =
                                    parse_string_interpolation_from_literal(inner)
                                {
                                    let mut parts = vec![StringPart::Literal(prefix)];
                                    parts.extend(interp.parts);
                                    return Ok(Word::StringInterpolation(
                                        StringInterpolation { parts },
                                        None,
                                    ));
                                }
                            }
                            text.push_str(inner);
                        }
                        Token::SingleQuotedString => {
                            let quoted = lexer.get_string_text()?;
                            let inner = if quoted.starts_with('\'') && quoted.ends_with('\'') {
                                &quoted[1..quoted.len() - 1]
                            } else {
                                &quoted
                            };
                            text.push_str(inner);
                        }
                        _ => {}
                    }
                }
            } else {
                // Strip quotes from value if the regex captured them as part of the token
                // (e.g. --option="value" or --option='value')
                if let Some(eq_pos) = text.find('=') {
                    let value_part = &text[eq_pos + 1..];
                    if value_part.len() >= 2 {
                        if (value_part.starts_with('"') && value_part.ends_with('"'))
                            || (value_part.starts_with('\'') && value_part.ends_with('\''))
                        {
                            let inner = &value_part[1..value_part.len() - 1];
                            // `--x="${X}"` — the quoted value holds an expansion;
                            // keep it as a real interpolation so the generated
                            // Perl substitutes $X instead of printing `\${X}`.
                            if inner.contains('$') {
                                if let Ok(interp) =
                                    parse_string_interpolation_from_literal(inner)
                                {
                                    let mut parts =
                                        vec![StringPart::Literal(format!("{}=", &text[..eq_pos]))];
                                    parts.extend(interp.parts);
                                    return Ok(Word::StringInterpolation(
                                        StringInterpolation { parts },
                                        None,
                                    ));
                                }
                            }
                            text = format!("{}={}", &text[..eq_pos], inner);
                        }
                    }
                }
            }
            Ok(Word::Literal(text, None))
        }
        Some(Token::RegexPattern) => {
            // Treat regex patterns as literals
            let text = lexer.get_raw_token_text()?;
            Ok(Word::Literal(text, None))
        }
        Some(Token::RegexMatch) => {
            // Treat regex match operator as literal
            let text = lexer.get_raw_token_text()?;
            Ok(Word::Literal(text, None))
        }
        Some(Token::NameFlag) | Some(Token::MaxDepthFlag) | Some(Token::TypeFlag) => {
            // Treat command-line flags as literals
            let text = lexer.get_raw_token_text()?;
            Ok(Word::Literal(text, None))
        }
        Some(Token::Minus) => {
            // Handle minus tokens like -l, -c, etc.
            // Consume the minus and combine with following identifier or number if present
            lexer.next(); // consume the minus
            let mut combined = "-".to_string();

            // Look ahead to see if there's an identifier or number following
            if let Some(Token::Identifier) = lexer.peek() {
                let identifier = lexer.get_identifier_text()?;
                combined.push_str(&identifier);
            } else if let Some(Token::Number) = lexer.peek() {
                let number = lexer.get_number_text()?;
                combined.push_str(&number);
            }

            Ok(Word::Literal(combined, None))
        }
        Some(Token::Assign)
        | Some(Token::Character)
        | Some(Token::NonZero)
        | Some(Token::SymlinkH)
        | Some(Token::PipeFile)
        | Some(Token::Socket)
        | Some(Token::Block)
        | Some(Token::SetGid)
        | Some(Token::Sticky)
        | Some(Token::SetUid)
        | Some(Token::Owned)
        | Some(Token::GroupOwned)
        | Some(Token::Modified)
        | Some(Token::Eq)
        | Some(Token::Ne)
        | Some(Token::Lt)
        | Some(Token::Le)
        | Some(Token::Gt)
        | Some(Token::Ge)
        | Some(Token::Zero)
        | Some(Token::SameFile)
        | Some(Token::NewerThan)
        | Some(Token::OlderThan) => {
            // Handle test operator tokens like -e, -f, -d, -ef, -nt, -ot, etc.
            // These are already complete flags, just get their text
            let text = lexer.get_raw_token_text()?;
            Ok(Word::Literal(text, None))
        }
        Some(Token::Dollar) => Ok(parse_variable_expansion(lexer)?),
        Some(Token::DollarBrace)
        | Some(Token::DollarParen)
        | Some(Token::DollarHashSimple)
        | Some(Token::DollarAtSimple)
        | Some(Token::DollarStarSimple)
        | Some(Token::DollarQuestion)
        | Some(Token::DollarDollar)
        | Some(Token::DollarBang)
        | Some(Token::DollarMinus)
        | Some(Token::DollarBraceHash)
        | Some(Token::DollarBraceBang)
        | Some(Token::DollarBraceStar)
        | Some(Token::DollarBraceAt)
        | Some(Token::DollarBraceHashStar)
        | Some(Token::DollarBraceHashAt)
        | Some(Token::DollarBraceBangStar)
        | Some(Token::DollarBraceBangAt) => Ok(parse_variable_expansion(lexer)?),
        Some(Token::Arithmetic) | Some(Token::ArithmeticEval) => {
            Ok(parse_arithmetic_expression(lexer)?)
        }
        Some(Token::ArithmeticBracket) => Ok(parse_arithmetic_bracket(lexer)?),
        Some(Token::True) => {
            // Treat standalone 'true' as a normal word (e.g., `true` or `command || true`)
            lexer.next();
            Ok(Word::Literal("true".to_string(), None))
        }
        Some(Token::False) => {
            // Treat standalone 'false' as a normal word (e.g., `false` or `command && false`)
            lexer.next();
            Ok(Word::Literal("false".to_string(), None))
        }
        Some(Token::ParenOpen) => {
            let text = lexer.capture_parenthetical_text()?;
            Ok(Word::Literal(text, None))
        }
        token => {
            // If we encounter a shell keyword token in argument position,
            // treat it as a literal word rather than failing.
            match token {
                Some(Token::If)
                | Some(Token::Then)
                | Some(Token::Else)
                | Some(Token::Elif)
                | Some(Token::Fi)
                | Some(Token::Do)
                | Some(Token::Done)
                | Some(Token::While)
                | Some(Token::Until)
                | Some(Token::For)
                | Some(Token::Case)
                | Some(Token::Esac)
                | Some(Token::In)
                | Some(Token::Select)
                | Some(Token::Function)
                | Some(Token::Bang)
                | Some(Token::Let)
                | Some(Token::Break)
                | Some(Token::Continue)
                | Some(Token::Return)
                | Some(Token::Exit)
                | Some(Token::Shift)
                | Some(Token::Eval)
                | Some(Token::Exec)
                | Some(Token::Source)
                | Some(Token::Trap)
                | Some(Token::Wait)
                | Some(Token::Unset)
                | Some(Token::Set)
                | Some(Token::Export)
                | Some(Token::Readonly)
                | Some(Token::Declare)
                | Some(Token::Typeset)
                | Some(Token::Local) => {
                    let text = lexer.get_current_text().unwrap_or_default();
                    lexer.next();
                    Ok(Word::Literal(text, None))
                }
                _ => {
                    let token = token.unwrap_or(Token::Identifier);
                    // Use the actual byte offset of the current token for error position
                    if let Some((_, start, _)) = lexer.tokens.get(lexer.current) {
                        let (line, col) = lexer.offset_to_line_col(*start);
                        Err(ParserError::UnexpectedToken { token, line, col })
                    } else {
                        let current_pos = lexer.current_position();
                        let (line, col) = lexer.offset_to_line_col(current_pos);
                        Err(ParserError::UnexpectedToken { token, line, col })
                    }
                }
            }
        }
    };

    let mut result = result?;
    if lexer.current_position() != start_pos {
        merge_contiguous_quoted_fragments(lexer, &mut result)?;
    }

    // Don't skip inline whitespace after consuming the word - this preserves newlines
    // for argument parsing context

    Ok(result)
}

pub fn parse_variable_expansion(lexer: &mut Lexer) -> Result<Word, ParserError> {
    let w = parse_variable_expansion_inner(lexer)?;
    // A bare `${...}`: both operand kinds follow the unquoted word rule.
    Ok(unescape_word_operands(w, false))
}

/// The parser proper; `parse_variable_expansion` wraps it to apply the
/// operand backslash rules. Do not call this directly from new code.
fn parse_variable_expansion_inner(lexer: &mut Lexer) -> Result<Word, ParserError> {
    match lexer.peek() {
        Some(Token::Dollar) => {
            lexer.next();
            if let Some(Token::Identifier) = lexer.peek() {
                // Variable names in shell can only contain alphanumeric characters
                // and underscores.  The identifier token may include extra characters
                // like `-`, `*`, `?` (e.g. `$CODESET-*`).  Extract only the valid
                // variable name prefix BEFORE calling get_identifier_text (which
                // advances past the token).  Modify the token span so the suffix
                // characters become separate tokens for the merge block.
                let var_name = if let Some(text) = lexer.get_current_text() {
                    text
                } else {
                    return Err(ParserError::InvalidSyntax(
                        "Failed to get identifier text".to_string(),
                    ));
                };
                let valid_var_end = var_name
                    .bytes()
                    .position(|b| !b.is_ascii_alphanumeric() && b != b'_')
                    .unwrap_or(var_name.len());
                if valid_var_end < var_name.len() {
                    let valid_name = &var_name[..valid_var_end];
                    let suffix = &var_name[valid_var_end..];
                    // Truncate the current identifier token to only the valid variable name
                    if let Some((_, start, end)) = lexer.tokens.get_mut(lexer.current) {
                        *end = *start + valid_var_end;
                    }
                    // Insert synthetic tokens for each remaining suffix byte
                    if let Some((_, start, _)) = lexer.tokens.get(lexer.current) {
                        let suffix_start = *start + valid_var_end;
                        for (i, byte) in suffix.bytes().enumerate() {
                            let tok = match byte {
                                b'-' => Token::Minus,
                                b'*' => Token::Star,
                                b'?' => Token::Question,
                                b'.' => Token::Dot,
                                b'/' => Token::Slash,
                                b':' => Token::Colon,
                                _ => Token::Identifier,
                            };
                            lexer.tokens.insert(
                                lexer.current + 1 + i,
                                (tok, suffix_start + i, suffix_start + i + 1),
                            );
                        }
                    }
                    // Now consume the (now-truncated) identifier token
                    lexer.next();
                    return Ok(Word::Variable(valid_name.to_string(), false, None));
                }
                let var_name = lexer.get_identifier_text()?;

                // Check if this is followed by a bracket for array/map access like $map[key]
                if let Some(Token::TestBracket) = lexer.peek() {
                    // This is $map[key] syntax - parse the array/map access
                    lexer.next(); // consume the [

                    // Parse the array index content until we find the closing ]
                    let mut index_content = String::new();
                    let mut bracket_depth = 1;

                    while bracket_depth > 0 {
                        if let Some((start, end)) = lexer.get_span() {
                            let token = lexer.peek();

                            match token {
                                Some(Token::TestBracket) => {
                                    bracket_depth += 1;
                                    let text = lexer.get_text(start, end);
                                    index_content.push_str(&text);
                                    lexer.next();
                                }
                                Some(Token::TestBracketClose) => {
                                    bracket_depth -= 1;
                                    if bracket_depth == 0 {
                                        // Consume the closing ]
                                        lexer.next();
                                        break;
                                    } else {
                                        let text = lexer.get_text(start, end);
                                        index_content.push_str(&text);
                                        lexer.next();
                                    }
                                }
                                Some(Token::Dollar) => {
                                    // Handle variable references in the key like $k
                                    let text = lexer.get_text(start, end);
                                    index_content.push_str(&text);
                                    lexer.next();

                                    // If followed by an identifier, consume it too
                                    if let Some(Token::Identifier) = lexer.peek() {
                                        let var_text = lexer.get_identifier_text()?;
                                        index_content.push_str(&var_text);
                                    }
                                }
                                _ => {
                                    let text = lexer.get_text(start, end);
                                    index_content.push_str(&text);
                                    lexer.next();
                                }
                            }
                        } else {
                            break;
                        }
                    }

                    // Return the map access
                    return Ok(Word::MapAccess(var_name, index_content, None));
                }

                // Check for adjacent suffix tokens (no whitespace gap) that
                // should be concatenated, like $DEST.new or $var-suffix.
                if let Some(next_start) = lexer.tokens.get(lexer.current).map(|(_, s, _)| *s) {
                    let prev_end = lexer
                        .tokens
                        .get(lexer.current.checked_sub(1).unwrap_or(0))
                        .map(|(_, _, e)| *e)
                        .unwrap_or(0);
                    if next_start == prev_end {
                        if let Some(Token::Dot) = lexer.peek() {
                            // $var.suffix — consume . and following identifier
                            let mut parts = vec![StringPart::Variable(var_name.clone())];
                            lexer.next(); // consume the Dot
                            if let Some(Token::Identifier) = lexer.peek() {
                                if let Some(id_text) = lexer.get_current_text() {
                                    parts.push(StringPart::Literal(format!(".{}", id_text)));
                                    lexer.next();
                                    return Ok(Word::StringInterpolation(
                                        StringInterpolation { parts },
                                        None,
                                    ));
                                }
                            }
                            // Just the dot
                            parts.push(StringPart::Literal(".".to_string()));
                            return Ok(Word::StringInterpolation(
                                StringInterpolation { parts },
                                None,
                            ));
                        }
                        if let Some(Token::Minus) = lexer.peek() {
                            // $var-suffix — consume - and following identifier
                            let mut parts = vec![StringPart::Variable(var_name.clone())];
                            lexer.next(); // consume the Minus
                            if let Some(Token::Identifier) = lexer.peek() {
                                if let Some(id_text) = lexer.get_current_text() {
                                    parts.push(StringPart::Literal(format!("-{}", id_text)));
                                    lexer.next();
                                    return Ok(Word::StringInterpolation(
                                        StringInterpolation { parts },
                                        None,
                                    ));
                                }
                            }
                            parts.push(StringPart::Literal("-".to_string()));
                            return Ok(Word::StringInterpolation(
                                StringInterpolation { parts },
                                None,
                            ));
                        }
                    }
                }

                Ok(Word::Variable(var_name, false, None))
            } else if let Some(Token::Number) = lexer.peek() {
                // Handle special shell variables like $0, $1, $2, etc.
                let var_name = lexer.get_number_text()?;
                Ok(Word::Variable(var_name, false, None))
            } else {
                // After $, also accept keyword tokens that match shell keywords
                // (e.g., $exec, $prog) since they are valid variable names.
                // Fall back to treating any token text as a variable name.
                if let Some(text) = lexer.get_current_text() {
                    let _first = text.chars().next().unwrap_or(' ');
                    if text.starts_with(|c: char| c.is_alphanumeric() || c == '_') {
                        let var_name = text;
                        lexer.next();
                        Ok(Word::Variable(var_name, false, None))
                    } else {
                        // $ followed by non-identifier (e.g., $/ in sed s/$$//)
                        // is a literal $ character. Return it as a literal Word.
                        // IMPORTANT: we have NOT consumed the next token yet,
                        // so a subsequent parse_word call will handle it.
                        return Ok(Word::Literal("$".to_string(), None));
                    }
                } else {
                    Err(ParserError::InvalidSyntax(
                        "Expected identifier or number after $".to_string(),
                    ))
                }
            }
        }
        Some(Token::DollarHashSimple) => {
            lexer.next();
            Ok(Word::Variable("#".to_string(), false, None))
        }
        Some(Token::DollarAtSimple) => {
            lexer.next();
            Ok(Word::Variable("@".to_string(), false, None))
        }
        Some(Token::DollarStarSimple) => {
            lexer.next();
            Ok(Word::Variable("*".to_string(), false, None))
        }
        Some(Token::DollarQuestion) => {
            lexer.next();
            Ok(Word::Variable("?".to_string(), false, None))
        }
        Some(Token::DollarDollar) => {
            lexer.next();
            Ok(Word::Variable("$".to_string(), false, None))
        }
        Some(Token::DollarBang) => {
            lexer.next();
            Ok(Word::Variable("!".to_string(), false, None))
        }
        Some(Token::DollarMinus) => {
            lexer.next();
            Ok(Word::Variable("-".to_string(), false, None))
        }
        Some(Token::DollarBrace) => {
            // Parse ${...} expansions
            lexer.next(); // consume ${

            // Parse the entire braced content first, then analyze it
            let braced_content = parse_braced_variable_name(lexer)?;
            // Consume the closing } that parse_braced_variable_name leaves unconsumed
            if matches!(lexer.peek(), Some(Token::BraceClose)) {
                lexer.next();
            }

            // zsh `${(flags)...}` flag prefix (core request
            // zsh-sh-go-20260815-000728): `${(f)x}`, `${(s:,:)x}`,
            // `${(j:,:)arr}`, `${(U)x}`, `${(t)x}`. Real bash rejects
            // `${(...` as a bad substitution, so no bash shape can
            // collide with the prefix. Only the plain-name form carries
            // the flag contract (`param("", name, flags[, sep])`); a flag
            // combined with a bash operator (`${(U)x:-d}`) falls through
            // to the legacy opaque shape (flag absorbed into the name).
            if let Some((zflags, zsep, zrest)) = split_zsh_flag_prefix(&braced_content) {
                if is_plain_zsh_var_name(zrest) {
                    return Ok(Word::ParameterExpansion(
                        ParameterExpansion {
                            variable: zrest.to_string(),
                            operator: ParameterExpansionOperator::ZshFlags(zflags, zsep),
                            is_mutable: true,
                        },
                        None,
                    ));
                }
            }

            pdebug!(
                "DEBUG parse_variable_expansion: braced_content='{}'",
                braced_content
            );
            // PATTERN TRIMS FIRST: `${v#pat}`, `${v##pat}`, `${v%pat}`,
            // `${v%%pat}`. Bash takes everything after the operator as the
            // pattern, so a `:`/`[`/`]`/`!` inside it is pattern text — the
            // colon-slice arm below used to claim `${v##*[![:space:]]}` first
            // and emit a substring of a variable named `v##*[![`.
            if let Some(pe) = trim_expansion(&braced_content) {
                return Ok(Word::ParameterExpansion(pe, None));
            }

            // Check if this is array syntax first
            if braced_content.starts_with('#')
                && braced_content.contains('[')
                && braced_content.contains(']')
            {
                // This is ${#arr[@]} - array length
                if let Some(bracket_start) = braced_content.find('[') {
                    if let Some(_bracket_end) = braced_content.rfind(']') {
                        let array_name = &braced_content[1..bracket_start]; // Remove # prefix
                        return Ok(Word::MapLength(array_name.to_string(), None));
                    }
                }
            } else if braced_content.starts_with('!')
                && braced_content.contains('[')
                && braced_content.contains(']')
            {
                // This is ${!map[@]} - get keys of associative array
                if let Some(bracket_start) = braced_content.find('[') {
                    if let Some(_bracket_end) = braced_content.rfind(']') {
                        let map_name = &braced_content[1..bracket_start]; // Remove ! prefix
                        return Ok(Word::MapKeys(map_name.to_string(), None));
                    }
                }
            } else if braced_content.starts_with('!')
                && (braced_content.ends_with('@') || braced_content.ends_with('*'))
                && !braced_content.contains('[')
                && !braced_content.contains(']')
            {
                // This is ${!prefix@} or ${!prefix*} - indirect expansion.
                // In bash this expands to all variable names starting with prefix.
                // Generate as keys %prefix for Perl.
                let var_name = &braced_content[1..braced_content.len() - 1];
                return Ok(Word::MapKeys(var_name.to_string(), None));
            } else if braced_content.contains("::") {
                // ${var::offset} or ${var::offset:length} - substring syntax
                // with empty offset (defaults to 0). Must check before :-
                // because ::-2 contains :- as a substring.
                let colon_pos = braced_content.find("::").unwrap();
                let var_name = &braced_content[..colon_pos];
                let rest = &braced_content[colon_pos + 2..];
                // rest is the length (since offset is empty = 0)
                return Ok(Word::ParameterExpansion(
                    ParameterExpansion {
                        variable: var_name.to_string(),
                        operator: ParameterExpansionOperator::ArraySlice(
                            "0".to_string(),
                            Some(rest.to_string()),
                        ),
                        is_mutable: true,
                    },
                    None,
                ));
            } else if let Some((var, op, operand)) = split_colon_operator(&braced_content) {
                // `${v:-d}` / `${v:=d}` / `${v:+d}` / `${v:?d}` — only when
                // the FIRST colon introduces the operator; a later `:-` is
                // operand text (`${s:1:-1}`).
                return Ok(Word::ParameterExpansion(
                    colon_operator_expansion(var, op, operand),
                    None,
                ));
            } else if braced_content.contains(':') && !braced_content.contains("::") {
                // ${var:offset} or ${var:offset:length} - substring/array-slice
                // The first colon must not be part of any two-char operator.
                let colon_pos = braced_content.find(':').unwrap();
                let var_name = &braced_content[..colon_pos];
                let rest = &braced_content[colon_pos + 1..];
                if let Some(second_colon) = rest.find(':') {
                    let offset = &rest[..second_colon];
                    let length = &rest[second_colon + 1..];
                    return Ok(Word::ParameterExpansion(
                        ParameterExpansion {
                            variable: var_name.to_string(),
                            operator: ParameterExpansionOperator::ArraySlice(
                                offset.to_string(),
                                Some(length.to_string()),
                            ),
                            is_mutable: true,
                        },
                        None,
                    ));
                } else {
                    return Ok(Word::ParameterExpansion(
                        ParameterExpansion {
                            variable: var_name.to_string(),
                            operator: ParameterExpansionOperator::ArraySlice(
                                rest.to_string(),
                                None,
                            ),
                            is_mutable: true,
                        },
                        None,
                    ));
                }
            } else if braced_content.contains('[') && braced_content.contains(']') {
                // This might be a map/array access like ${map[foo]} or ${arr[1]} or ${map[$k]}
                // OR it might be a parameter expansion with brackets in the pattern
                // (e.g. ${0##*[/\]}).  Check if the part before `[` contains pattern
                // operators: if so, fall through to the pattern-operator checks below.
                if let Some(bracket_start) = braced_content.find('[') {
                    if let Some(bracket_end) = braced_content.rfind(']') {
                        let map_name = &braced_content[..bracket_start];
                        let key = &braced_content[bracket_start + 1..bracket_end];

                        // Guard: if the variable-name portion before `[` contains
                        // pattern-removal or substitution operators, this is a
                        // parameter expansion with brackets in the pattern, not
                        // an array/map access.
                        if !(map_name.contains('#')
                            || map_name.contains('%')
                            || map_name.contains('/'))
                        {
                            // Special case: if key is "@", this is array iteration.
                            // `[*]` joins the SAME slice arm when a ':' follows:
                            // `${arr[*]:1:2}` slices the element list exactly like
                            // `${arr[@]:1:2}` (bash) — without this it fell through
                            // to the subscript path and the OFFSET AND LENGTH WERE
                            // DROPPED, expanding to the whole array (measured:
                            // `${a[*]:1:2}` over `(x y z)` printed `x y z`).
                            // The no-colon `[*]` keeps its own handling below.
                            if key == "@"
                                || (key == "*"
                                    && braced_content[bracket_end + 1..].starts_with(':'))
                            {
                                // Check if there's array slicing in braced_content after ']'
                                let after_bracket = &braced_content[bracket_end + 1..];
                                if after_bracket.starts_with(':') {
                                    // This is array slicing like ${arr[@]:start:length}
                                    //
                                    // The FACE rides in the name: bash joins the
                                    // `[*]` slice on IFS[0] and the `[@]` slice on
                                    // a space, so the two must not reach the
                                    // renderer as one shape.  Slice arms strip a
                                    // trailing `[@]`/`[*]` (c_backend,
                                    // sh_backend), so the subscript is inert for
                                    // every consumer but the face.
                                    let face_name = if key == "*" {
                                        format!("{map_name}[*]")
                                    } else {
                                        map_name.to_string()
                                    };
                                    let slice_part = &after_bracket[1..]; // skip leading ':'
                                    if let Some(second_colon) = slice_part.find(':') {
                                        let offset = &slice_part[..second_colon];
                                        let length = &slice_part[second_colon + 1..];
                                        return Ok(Word::array_slice(
                                            face_name,
                                            offset.to_string(),
                                            Some(length.to_string()),
                                        ));
                                    } else {
                                        return Ok(Word::array_slice(
                                            face_name,
                                            slice_part.to_string(),
                                            None,
                                        ));
                                    }
                                }
                                return Ok(Word::MapAccess(
                                    map_name.to_string(),
                                    "@".to_string(),
                                    None,
                                ));
                            }

                            // Trailing junk after `]` in a NON-@ subscript
                            // (e.g. `${arr[1]>2}`): bash rejects the whole
                            // expansion as a "bad substitution" (skips the
                            // command, status 1). A `:` continuation is a
                            // valid element slice (`${arr[1]:0:2}`) — kept
                            // as-is below (pre-existing behavior).
                            let after_bracket = &braced_content[bracket_end + 1..];
                            if !after_bracket.is_empty() && !after_bracket.starts_with(':') {
                                return Ok(Word::ParameterExpansion(
                                    ParameterExpansion {
                                        variable: braced_content.to_string(),
                                        operator: ParameterExpansionOperator::BadSubstitution,
                                        is_mutable: true,
                                    },
                                    None,
                                ));
                            }

                            // zsh subscript SEARCH flags — `${arr[(i)pat]}`
                            // / `[(I)]` / `[(k)]` / `[(r)]`: same flagged
                            // param shape as the quoted path
                            // (`param("", "arr", "i", "pat")`).
                            if let Some((sflag, spat)) = split_zsh_subscript_flag(key) {
                                return Ok(Word::ParameterExpansion(
                                    ParameterExpansion {
                                        variable: map_name.to_string(),
                                        operator: ParameterExpansionOperator::ZshFlags(
                                            sflag,
                                            Some(spat),
                                        ),
                                        is_mutable: true,
                                    },
                                    None,
                                ));
                            }

                            return Ok(Word::MapAccess(
                                map_name.to_string(),
                                key.to_string(),
                                None,
                            ));
                        }
                        // else: fall through to parameter expansion checks below
                    }
                }
            }

            // Check for parameter expansion operators
            // Note: colon-prefix operators like :- := :+ :? are handled above
            // before the array access check, so only non-colon operators remain here.

            // Check if this is a parameter expansion with operators
            // Check longer patterns first to avoid partial matches
            if braced_content.ends_with("^^") {
                let base_var = braced_content.trim_end_matches("^^");
                Ok(Word::ParameterExpansion(
                    ParameterExpansion {
                        variable: base_var.to_string(),
                        operator: ParameterExpansionOperator::UppercaseAll,
                        is_mutable: true,
                    },
                    None,
                ))
            } else if braced_content.ends_with(",,") {
                let base_var = braced_content.trim_end_matches(",,");
                Ok(Word::ParameterExpansion(
                    ParameterExpansion {
                        variable: base_var.to_string(),
                        operator: ParameterExpansionOperator::LowercaseAll,
                        is_mutable: true,
                    },
                    None,
                ))
            } else if braced_content.ends_with("^") && !braced_content.ends_with("^^") {
                let base_var = braced_content.trim_end_matches("^");
                Ok(Word::ParameterExpansion(
                    ParameterExpansion {
                        variable: base_var.to_string(),
                        operator: ParameterExpansionOperator::UppercaseFirst,
                        is_mutable: true,
                    },
                    None,
                ))
            } else if braced_content.ends_with(",") && !braced_content.ends_with(",,") {
                let base_var = braced_content.trim_end_matches(",");
                Ok(Word::ParameterExpansion(
                    ParameterExpansion {
                        variable: base_var.to_string(),
                        operator: ParameterExpansionOperator::LowercaseFirst,
                        is_mutable: true,
                    },
                    None,
                ))
            } else if braced_content.ends_with("##*/")
                // Also guard: the `#` of `#*/` must not be preceded by `#`
                // (otherwise this is actually `${var##pattern}` not `${var##*/}`).
                && !braced_content.ends_with("###*/")
            {
                let base_var = braced_content.trim_end_matches("##*/");
                Ok(Word::ParameterExpansion(
                    ParameterExpansion {
                        variable: base_var.to_string(),
                        operator: ParameterExpansionOperator::Basename,
                        is_mutable: true,
                    },
                    None,
                ))
            } else if braced_content.ends_with("%/*")
                // Guard: the `%` of `%/*` must not be preceded by `%`
                // (otherwise this is actually `${var%%pattern}` not `${var%/*}`).
                && !braced_content.ends_with("%%/*")
            {
                let base_var = braced_content.trim_end_matches("%/*");
                Ok(Word::ParameterExpansion(
                    ParameterExpansion {
                        variable: base_var.to_string(),
                        operator: ParameterExpansionOperator::Dirname,
                        is_mutable: true,
                    },
                    None,
                ))
            } else if braced_content.contains("##")
                && !braced_content.ends_with("##*/")
                && braced_content
                    .find('/')
                    .map_or(true, |s| braced_content.find("##").unwrap_or(0) < s)
            {
                let parts: Vec<&str> = braced_content.split("##").collect();
                if parts.len() == 2 {
                    Ok(Word::ParameterExpansion(
                        ParameterExpansion {
                            variable: parts[0].to_string(),
                            operator: ParameterExpansionOperator::RemoveLongestPrefix(
                                parts[1].to_string(),
                            ),
                            is_mutable: true,
                        },
                        None,
                    ))
                } else {
                    Ok(Word::Variable(braced_content, true, None))
                }
            } else if braced_content.contains("%%")
                && !(braced_content.ends_with("%/*") && !braced_content.ends_with("%%/*"))
                && braced_content
                    .find('/')
                    .map_or(true, |s| braced_content.find("%%").unwrap_or(0) < s)
            {
                let parts: Vec<&str> = braced_content.split("%%").collect();
                if parts.len() == 2 {
                    Ok(Word::ParameterExpansion(
                        ParameterExpansion {
                            variable: parts[0].to_string(),
                            operator: ParameterExpansionOperator::RemoveLongestSuffix(
                                parts[1].to_string(),
                            ),
                            is_mutable: true,
                        },
                        None,
                    ))
                } else {
                    Ok(Word::Variable(braced_content, true, None))
                }
            } else if braced_content.contains("#")
                && !braced_content.contains("##")
                && braced_content
                    .find('/')
                    .map_or(true, |s| braced_content.find('#').unwrap_or(0) < s)
            {
                let parts: Vec<&str> = braced_content.splitn(2, "#").collect();
                if parts.len() == 2 {
                    Ok(Word::ParameterExpansion(
                        ParameterExpansion {
                            variable: parts[0].to_string(),
                            operator: ParameterExpansionOperator::RemoveShortestPrefix(
                                parts[1].to_string(),
                            ),
                            is_mutable: true,
                        },
                        None,
                    ))
                } else {
                    Ok(Word::Variable(braced_content, true, None))
                }
            } else if braced_content.contains("%")
                && !braced_content.contains("%%")
                && !(braced_content.ends_with("%/*") && !braced_content.ends_with("%%/*"))
                && braced_content
                    .find('/')
                    .map_or(true, |s| braced_content.find('%').unwrap_or(0) < s)
            {
                let parts: Vec<&str> = braced_content.splitn(2, "%").collect();
                if parts.len() == 2 {
                    Ok(Word::ParameterExpansion(
                        ParameterExpansion {
                            variable: parts[0].to_string(),
                            operator: ParameterExpansionOperator::RemoveShortestSuffix(
                                parts[1].to_string(),
                            ),
                            is_mutable: true,
                        },
                        None,
                    ))
                } else {
                    Ok(Word::Variable(braced_content, true, None))
                }
            } else if braced_content.contains("//") {
                // `${var//pattern/replacement}`. Split at the FIRST `//` and
                // then at the FIRST `/` inside the remainder — the
                // replacement may itself contain slashes
                // (`${s/a/b/c}`, `${x//p/}`), and counting split parts
                // instead (the old rule) baked those into a
                // `Word::Variable("s/a/b/c")` name that no backend can
                // resolve. Mirrors the quoted path
                // (parse_parameter_expansion_content_inner).
                let parts: Vec<&str> = braced_content.splitn(2, "//").collect();
                match parts.get(1).and_then(|rest| rest.find('/').map(|i| (i, *rest))) {
                    Some((slash_pos, rest)) => Ok(Word::ParameterExpansion(
                        ParameterExpansion {
                            variable: parts[0].to_string(),
                            operator: ParameterExpansionOperator::SubstituteAll(
                                rest[..slash_pos].to_string(),
                                rest[slash_pos + 1..].to_string(),
                            ),
                            is_mutable: true,
                        },
                        None,
                    )),
                    None => Ok(Word::Variable(braced_content, true, None)),
                }
            } else if braced_content.contains("/") && !braced_content.contains("//") {
                // `${var/pattern/replacement}` — same first-two-slashes rule
                // (the replacement may contain `/`).
                let parts: Vec<&str> = braced_content.splitn(3, "/").collect();
                if parts.len() == 3 {
                    Ok(Word::ParameterExpansion(
                        ParameterExpansion {
                            variable: parts[0].to_string(),
                            operator: ParameterExpansionOperator::SubstituteFirst(
                                parts[1].to_string(),
                                parts[2].to_string(),
                            ),
                            is_mutable: true,
                        },
                        None,
                    ))
                } else {
                    Ok(Word::Variable(braced_content, true, None))
                }
            } else if let Some(minus_pos) = braced_content.find('-') {
                // ${var-default} or ${var-default_value} - use default if var is UNSET (not empty)
                // The first `-` after position 0 is the operator (variable names can't contain hyphens).
                if minus_pos > 0 {
                    let var_name = &braced_content[..minus_pos];
                    let default_val = &braced_content[minus_pos + 1..];
                    Ok(Word::ParameterExpansion(
                        ParameterExpansion {
                            variable: var_name.to_string(),
                            operator: ParameterExpansionOperator::DefaultValue(
                                default_val.to_string(),
                            ),
                            is_mutable: true,
                        },
                        None,
                    ))
                } else {
                    Ok(Word::Variable(braced_content, true, None))
                }
            } else if let Some(plus_pos) = braced_content.find('+') {
                // ${var+alt} or ${var+alt_value} - use alt if var is SET
                // (including set-to-empty). The unquoted path used to map
                // this to DefaultValue, i.e. read `${v+}` as `${v:-}` and
                // substitute the VARIABLE; the quoted path already used
                // UseAlternative.
                if plus_pos > 0 {
                    let var_name = &braced_content[..plus_pos];
                    let alt_val = &braced_content[plus_pos + 1..];
                    Ok(Word::ParameterExpansion(
                        ParameterExpansion {
                            variable: var_name.to_string(),
                            operator: ParameterExpansionOperator::UseAlternative(
                                alt_val.to_string(),
                                false,
                            ),
                            is_mutable: true,
                        },
                        None,
                    ))
                } else {
                    Ok(Word::Variable(braced_content, true, None))
                }
            } else if let Some(quest_pos) = braced_content.find('?') {
                // ${var?error} - error if var is UNSET
                if quest_pos > 0 {
                    let var_name = &braced_content[..quest_pos];
                    let error_msg = &braced_content[quest_pos + 1..];
                    Ok(Word::ParameterExpansion(
                        ParameterExpansion {
                            variable: var_name.to_string(),
                            operator: ParameterExpansionOperator::ErrorIfUnset(
                                error_msg.to_string(),
                            ),
                            is_mutable: true,
                        },
                        None,
                    ))
                } else {
                    Ok(Word::Variable(braced_content, true, None))
                }
            } else if let Some(eq_pos) = braced_content.find('=') {
                // ${var=default} - assign default if var is UNSET
                if eq_pos > 0 {
                    let var_name = &braced_content[..eq_pos];
                    let default_val = &braced_content[eq_pos + 1..];
                    Ok(Word::ParameterExpansion(
                        ParameterExpansion {
                            variable: var_name.to_string(),
                            operator: ParameterExpansionOperator::AssignDefault(
                                default_val.to_string(),
                            ),
                            is_mutable: true,
                        },
                        None,
                    ))
                } else {
                    Ok(Word::Variable(braced_content, true, None))
                }
            } else {
                // If it's not a special case, return as a variable
                Ok(Word::Variable(braced_content, true, None))
            }
        }
        Some(Token::DollarBraceHash) => {
            lexer.next();
            let braced_content = parse_braced_variable_name(lexer)?;
            if matches!(lexer.peek(), Some(Token::BraceClose)) {
                lexer.next();
            }
            let prefixed = format!("#{}", braced_content);
            // ${#...} - variable length
            if prefixed.starts_with('#') && prefixed.contains('[') && prefixed.contains(']') {
                // ${#arr[@]} - array length
                Ok(Word::MapLength(
                    braced_content[..braced_content.find('[').unwrap_or(0)].to_string(),
                    None,
                ))
            } else {
                // ${#name} - scalar length: keep the `#` in the variable
                // name so `param_ir` lowers it to `param("len", name)`
                // (rendered as `__sh_len(...)` / native `${#name}`).  The
                // old `Word::Variable("#name")` was an env-var lookup of
                // the literally-named `#name`, which is wrong.
                Ok(Word::ParameterExpansion(
                    ParameterExpansion {
                        variable: prefixed,
                        operator: ParameterExpansionOperator::None,
                        is_mutable: true,
                    },
                    None,
                ))
            }
        }
        Some(Token::DollarBraceBang) => {
            lexer.next();
            let braced_content = parse_braced_variable_name(lexer)?;
            if matches!(lexer.peek(), Some(Token::BraceClose)) {
                lexer.next();
            }
            let prefixed = format!("!{}", braced_content);
            // ${!...} - indirect reference or map keys
            if prefixed.starts_with('!') && prefixed.contains('[') && prefixed.contains(']') {
                if let Some(bracket_start) = prefixed.find('[') {
                    if prefixed[bracket_start..].contains('@')
                        || prefixed[bracket_start..].contains('*')
                    {
                        // ${!map[@]} - get keys
                        let map_name = &prefixed[1..bracket_start];
                        return Ok(Word::MapKeys(map_name.to_string(), None));
                    }
                }
            } else if prefixed.starts_with('!')
                && (prefixed.ends_with('@') || prefixed.ends_with('*'))
                && !prefixed.contains('[')
                && !prefixed.contains(']')
            {
                // ${!prefix@} or ${!prefix*} - indirect expansion.
                // In bash this expands to all variable names starting with prefix.
                // Generate as keys %prefix for Perl.
                let var_name = &prefixed[1..prefixed.len() - 1];
                return Ok(Word::MapKeys(var_name.to_string(), None));
            }
            Ok(Word::Variable(prefixed, true, None))
        }
        Some(Token::DollarBraceStar) => {
            lexer.next();
            if matches!(lexer.peek(), Some(Token::BraceClose)) {
                lexer.next();
                Ok(Word::Variable("*".to_string(), true, None))
            } else {
                // ${*...} with additional operators — build content and analyze
                let mut content = String::from("*");
                let rest = parse_braced_variable_name(lexer)?;
                if matches!(lexer.peek(), Some(Token::BraceClose)) {
                    lexer.next();
                }
                content.push_str(&rest);
                // Reuse the same analysis as DollarBraceAt (inline below)
                if let Some((var, op, operand)) = split_colon_operator(&content) {
                    Ok(Word::ParameterExpansion(
                        colon_operator_expansion(var, op, operand),
                        None,
                    ))
                } else if let Some(minus_pos) = content.find('-') {
                    if minus_pos > 0 {
                        let var_name = &content[..minus_pos];
                        let default_val = &content[minus_pos + 1..];
                        Ok(Word::ParameterExpansion(
                            ParameterExpansion {
                                variable: var_name.to_string(),
                                operator: ParameterExpansionOperator::DefaultValue(
                                    default_val.to_string(),
                                ),
                                is_mutable: true,
                            },
                            None,
                        ))
                    } else {
                        Ok(Word::Variable(content, true, None))
                    }
                } else if let Some(plus_pos) = content.find('+') {
                    if plus_pos > 0 {
                        let var_name = &content[..plus_pos];
                        let alt_val = &content[plus_pos + 1..];
                        Ok(Word::ParameterExpansion(
                            ParameterExpansion {
                                variable: var_name.to_string(),
                                operator: ParameterExpansionOperator::DefaultValue(
                                    alt_val.to_string(),
                                ),
                                is_mutable: true,
                            },
                            None,
                        ))
                    } else {
                        Ok(Word::Variable(content, true, None))
                    }
                } else if let Some(quest_pos) = content.find('?') {
                    if quest_pos > 0 {
                        let var_name = &content[..quest_pos];
                        let error_msg = &content[quest_pos + 1..];
                        Ok(Word::ParameterExpansion(
                            ParameterExpansion {
                                variable: var_name.to_string(),
                                operator: ParameterExpansionOperator::ErrorIfUnset(
                                    error_msg.to_string(),
                                ),
                                is_mutable: true,
                            },
                            None,
                        ))
                    } else {
                        Ok(Word::Variable(content, true, None))
                    }
                } else if let Some(eq_pos) = content.find('=') {
                    if eq_pos > 0 {
                        let var_name = &content[..eq_pos];
                        let default_val = &content[eq_pos + 1..];
                        Ok(Word::ParameterExpansion(
                            ParameterExpansion {
                                variable: var_name.to_string(),
                                operator: ParameterExpansionOperator::AssignDefault(
                                    default_val.to_string(),
                                ),
                                is_mutable: true,
                            },
                            None,
                        ))
                    } else {
                        Ok(Word::Variable(content, true, None))
                    }
                } else if content.contains(':') && !content.contains("::") {
                    // ${*:offset} or ${*:offset:length} - array slice
                    let colon_pos = content.find(':').unwrap();
                    let var_name = &content[..colon_pos];
                    let rest = &content[colon_pos + 1..];
                    if let Some(second_colon) = rest.find(':') {
                        let offset = &rest[..second_colon];
                        let length = &rest[second_colon + 1..];
                        Ok(Word::ParameterExpansion(
                            ParameterExpansion {
                                variable: var_name.to_string(),
                                operator: ParameterExpansionOperator::ArraySlice(
                                    offset.to_string(),
                                    Some(length.to_string()),
                                ),
                                is_mutable: true,
                            },
                            None,
                        ))
                    } else {
                        Ok(Word::ParameterExpansion(
                            ParameterExpansion {
                                variable: var_name.to_string(),
                                operator: ParameterExpansionOperator::ArraySlice(
                                    rest.to_string(),
                                    None,
                                ),
                                is_mutable: true,
                            },
                            None,
                        ))
                    }
                } else {
                    Ok(Word::Variable(content, true, None))
                }
            }
        }
        Some(Token::DollarBraceAt) => {
            lexer.next();
            eprintln!("DEBUG DollarBraceAt: peek={:?}", lexer.peek());
            if matches!(lexer.peek(), Some(Token::BraceClose)) {
                lexer.next();
                eprintln!("DEBUG DollarBraceAt: just @");
                Ok(Word::Variable("@".to_string(), true, None))
            } else {
                // ${@...} with additional operators — build content and analyze
                let mut content = String::from("@");
                let rest = parse_braced_variable_name(lexer)?;
                if matches!(lexer.peek(), Some(Token::BraceClose)) {
                    lexer.next();
                }
                content.push_str(&rest);
                // `${@##pat}` / `${*#pat}` — same name-first trim rule as the
                // DollarBrace arm (a `:` in the pattern is pattern text).
                if let Some(pe) = trim_expansion(&content) {
                    return Ok(Word::ParameterExpansion(pe, None));
                }
                // Analyze the content using the same logic as the DollarBrace branch
                // (inline analysis, same as lines ~1030-1275)
                if let Some((var, op, operand)) = split_colon_operator(&content) {
                    Ok(Word::ParameterExpansion(
                        colon_operator_expansion(var, op, operand),
                        None,
                    ))
                } else if let Some(minus_pos) = content.find('-') {
                    // ${@var-default} - use default if var is UNSET
                    if minus_pos > 0 {
                        let var_name = &content[..minus_pos];
                        let default_val = &content[minus_pos + 1..];
                        Ok(Word::ParameterExpansion(
                            ParameterExpansion {
                                variable: var_name.to_string(),
                                operator: ParameterExpansionOperator::DefaultValue(
                                    default_val.to_string(),
                                ),
                                is_mutable: true,
                            },
                            None,
                        ))
                    } else {
                        Ok(Word::Variable(content, true, None))
                    }
                } else if let Some(plus_pos) = content.find('+') {
                    // ${@var+alt} - use alt if var is SET
                    if plus_pos > 0 {
                        let var_name = &content[..plus_pos];
                        let alt_val = &content[plus_pos + 1..];
                        Ok(Word::ParameterExpansion(
                            ParameterExpansion {
                                variable: var_name.to_string(),
                                operator: ParameterExpansionOperator::DefaultValue(
                                    alt_val.to_string(),
                                ),
                                is_mutable: true,
                            },
                            None,
                        ))
                    } else {
                        Ok(Word::Variable(content, true, None))
                    }
                } else if let Some(quest_pos) = content.find('?') {
                    // ${@var?error} - error if var is UNSET
                    if quest_pos > 0 {
                        let var_name = &content[..quest_pos];
                        let error_msg = &content[quest_pos + 1..];
                        Ok(Word::ParameterExpansion(
                            ParameterExpansion {
                                variable: var_name.to_string(),
                                operator: ParameterExpansionOperator::ErrorIfUnset(
                                    error_msg.to_string(),
                                ),
                                is_mutable: true,
                            },
                            None,
                        ))
                    } else {
                        Ok(Word::Variable(content, true, None))
                    }
                } else if let Some(eq_pos) = content.find('=') {
                    // ${@var=default} - assign default if var is UNSET
                    if eq_pos > 0 {
                        let var_name = &content[..eq_pos];
                        let default_val = &content[eq_pos + 1..];
                        Ok(Word::ParameterExpansion(
                            ParameterExpansion {
                                variable: var_name.to_string(),
                                operator: ParameterExpansionOperator::AssignDefault(
                                    default_val.to_string(),
                                ),
                                is_mutable: true,
                            },
                            None,
                        ))
                    } else {
                        Ok(Word::Variable(content, true, None))
                    }
                } else if content.contains(':') && !content.contains("::") {
                    // ${@:offset} or ${@:offset:length} - array slice
                    let colon_pos = content.find(':').unwrap();
                    let var_name = &content[..colon_pos];
                    let rest = &content[colon_pos + 1..];
                    if let Some(second_colon) = rest.find(':') {
                        let offset = &rest[..second_colon];
                        let length = &rest[second_colon + 1..];
                        Ok(Word::ParameterExpansion(
                            ParameterExpansion {
                                variable: var_name.to_string(),
                                operator: ParameterExpansionOperator::ArraySlice(
                                    offset.to_string(),
                                    Some(length.to_string()),
                                ),
                                is_mutable: true,
                            },
                            None,
                        ))
                    } else {
                        Ok(Word::ParameterExpansion(
                            ParameterExpansion {
                                variable: var_name.to_string(),
                                operator: ParameterExpansionOperator::ArraySlice(
                                    rest.to_string(),
                                    None,
                                ),
                                is_mutable: true,
                            },
                            None,
                        ))
                    }
                } else {
                    Ok(Word::Variable(content, true, None))
                }
            }
        }
        Some(Token::DollarBraceHashStar) => {
            lexer.next();
            if matches!(lexer.peek(), Some(Token::BraceClose)) {
                lexer.next();
            }
            Ok(Word::Variable("#*".to_string(), true, None))
        }
        Some(Token::DollarBraceHashAt) => {
            lexer.next();
            if matches!(lexer.peek(), Some(Token::BraceClose)) {
                lexer.next();
            }
            Ok(Word::Variable("#@".to_string(), true, None))
        }
        Some(Token::DollarBraceBangStar) => {
            lexer.next();
            if matches!(lexer.peek(), Some(Token::BraceClose)) {
                lexer.next();
            }
            Ok(Word::Variable("!*".to_string(), true, None))
        }
        Some(Token::DollarBraceBangAt) => {
            lexer.next();
            if matches!(lexer.peek(), Some(Token::BraceClose)) {
                lexer.next();
            }
            Ok(Word::Variable("!@".to_string(), true, None))
        }
        Some(Token::DollarParen) => {
            // Parse $(...) command substitution
            let command_text = lexer.capture_parenthetical_text()?;
            // Parse the command_text into an actual Command
            let sub_lexer = Lexer::new(&command_text);
            let mut sub_parser = Parser::new_with_lexer(sub_lexer);
            match sub_parser.parse() {
                Ok(commands) => {
                    if commands.is_empty() {
                        // If no commands parsed, treat as a simple command with the text as argument
                        let placeholder_cmd = Command::Simple(SimpleCommand {
                            name: Word::Literal("echo".to_string(), None),
                            args: vec![Word::Literal(command_text, None)],
                            redirects: Vec::new(),
                            env_vars: BTreeMap::new(),
                            stdout_used: true,
                            stderr_used: true,
                        });
                        Ok(Word::CommandSubstitution(Box::new(placeholder_cmd), None))
                    } else if commands.len() == 1 {
                        Ok(Word::CommandSubstitution(
                            Box::new(commands[0].clone()),
                            None,
                        ))
                    } else {
                        // Multiple commands: wrap in a Block so the whole
                        // body runs (a `$(cmd1\ncmd2)` substitution captures
                        // both — parse-dollar-paren-pipe.sh).
                        let block = crate::ast::Block { commands };
                        Ok(Word::CommandSubstitution(
                            Box::new(crate::ast::Command::Block(block)),
                            None,
                        ))
                    }
                }
                Err(_) => {
                    // Fallback: treat as a simple command with the text as argument
                    let placeholder_cmd = Command::Simple(SimpleCommand {
                        name: Word::Literal("echo".to_string(), None),
                        args: vec![Word::Literal(command_text, None)],
                        redirects: Vec::new(),
                        env_vars: BTreeMap::new(),
                        stdout_used: true,
                        stderr_used: true,
                    });
                    Ok(Word::CommandSubstitution(Box::new(placeholder_cmd), None))
                }
            }
        }
        _ => {
            let current_pos = lexer.current_position();
            let (line, col) = lexer.offset_to_line_col(current_pos);
            Err(ParserError::UnexpectedToken {
                token: Token::Identifier,
                line,
                col,
            })
        }
    }
}

// Placeholder functions - these would need to be implemented based on the actual AST structures

fn parse_string_interpolation(lexer: &mut Lexer) -> Result<Word, ParserError> {
    use crate::ast::{StringInterpolation, Word};

    // Get the double-quoted string content (this includes the quotes)
    let string_content = lexer.get_string_text()?;

    // Remove the outer quotes. `$"..."` (the DollarDoubleQuotedString
    // token — the bash/zsh translated string, core request
    // zsh-sh-go-20260814-200005 + re-filing 20260815-003454) additionally
    // strips the `$"` prefix; the word is then MARKED so word_ir lowers
    // it as `translate(...)` (the runner resolves the language at the
    // execution boundary: bash → content, zsh → `$` + content — this zsh
    // build has no gettext catalog).
    let (translated, content) = if let Some(inner) = string_content.strip_prefix("$\"") {
        (true, inner.strip_suffix('"').unwrap_or(inner))
    } else if string_content.starts_with('"') && string_content.ends_with('"') {
        (false, &string_content[1..string_content.len() - 1])
    } else {
        (false, string_content.as_str())
    };

    let content = unescape_interpolation_content(content);

    if crate::debug::is_debug_enabled() {
        eprintln!(
            "DEBUG parse_string_interpolation: content len={}, content={:?}",
            content.len(),
            &content[..content.len().min(80)]
        );
    }

    let parts = scan_interpolation_parts(&content)?;

    Ok(Word::StringInterpolation(
        StringInterpolation { parts },
        if translated { Some(()) } else { None },
    ))
}

/// The double-quoted-string content preprocessing shared by both
/// interpolation scanners.
///
/// It resolves ONLY the two escapes that change how the content is SCANNED:
/// `\"` → `"` (an escaped quote must not terminate or open anything) and
/// backslash-newline line continuations (the lexer's DoubleQuotedString regex
/// captures them inside the token). Every other escape is left intact for
/// `scan_interpolation_parts`, which knows which of them is literal.
///
/// This has to be ONE left-to-right pass, not the chained `str::replace`
/// calls it used to be. `.replace("\\\\", "\\")` collapses a doubled
/// backslash but leaves the SINGLE remaining backslash in front of whatever
/// followed the pair, so the scanner then re-read it as an escape of that
/// character — a second, extra level of unescaping that bash never applies:
/// (`printf '%s\n' "a\\$b"` prints `a\`: bash collapses `\\` to one
/// literal backslash and then expands the unset `$b`; the collapsed text
/// `a\$b` reached the scanner as an escaped dollar and printed the literal
/// `a$b`). Measured against bash, the pre-pass corrupted EVERY `\\` followed
/// by `$` or by a backtick.
///
/// It is also what makes the raw shIR contract able to tell two DIFFERENT
/// shells apart. `parse_parameter_expansion_content` slices its operands out
/// of this string verbatim, and bash applies exactly one level of backslash
/// removal to a pattern/replacement (`${v/Q/\c}` → `c`, `${v/Q/\\c}` → `\c`,
/// `${v/Q/\\\c}` → `\c`). While the pre-pass collapsed `\\`, those three
/// sources all reached it as the same `\c`, so the shIR could not distinguish
/// them and no renderer could be correct for all three.
fn unescape_interpolation_content(content: &str) -> String {
    let mut out = String::with_capacity(content.len());
    let mut chars = content.chars().peekable();
    // `${`...`}` nesting depth. INSIDE an expansion the `\"` pair is NOT
    // collapsed: the operand's quote-escape count is part of the raw shIR
    // contract (§5.7 of docs/backend-universal-contract.md) —
    // `"${v/Q/\"}"` (bash replaces with `"`) must stay distinguishable
    // from `"${v/Q/"}"` (bash exits 2) and from the bare `${v/Q/"}`
    // (bash removes the quotes). Collapsing all three to operand `"` was
    // a raw-shIR collision: one contract, two different shells.
    let mut expansion_depth: usize = 0;
    while let Some(c) = chars.next() {
        if c != '\\' {
            if c == '$' && chars.peek() == Some(&'{') {
                out.push('$');
                out.push(chars.next().unwrap());
                expansion_depth += 1;
                continue;
            }
            if expansion_depth > 0 {
                match c {
                    '{' => expansion_depth += 1,
                    '}' => expansion_depth = expansion_depth.saturating_sub(1),
                    _ => {}
                }
            }
            out.push(c);
            continue;
        }
        match chars.peek().copied() {
            // `\"` — the quote is a literal of the content and cannot close
            // (or reopen) anything. OUTSIDE `${...}` it collapses to `"`;
            // INSIDE it stays `\"` so the operand keeps the source's escape
            // count (the pattern consumers strip one level, per §5.7).
            Some('"') if expansion_depth > 0 => {
                chars.next();
                out.push('\\');
                out.push('"');
            }
            Some('"') => {
                chars.next();
                out.push('"');
            }
            // A backslash-newline line continuation disappears entirely.
            Some('\n') => {
                chars.next();
            }
            // CRLF continuation; a lone CR is ordinary text.
            Some('\r') => {
                let mut look = chars.clone();
                look.next();
                if look.peek() == Some(&'\n') {
                    chars.next();
                    chars.next();
                } else {
                    out.push('\\');
                }
            }
            // EVERYTHING else — including `\$`, `\`` and a doubled `\\` —
            // is handed to the scanner, which turns each of them into the
            // right literal. Keeping the pair whole is what stops the
            // leftover backslash from eating the following character.
            Some(other) => {
                chars.next();
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

/// The VALUE of a `:-` / `-` / `:=` / `=` / `:+` / `+` / `:?` / `?` operand
/// is an ordinary WORD, so its backslashes follow the word rule of the
/// enclosing context:
///
/// * inside double quotes only `\"` and `\\` lose the backslash and `\X` for
///   any other X keeps it — `"${u:-\c}"` and `"${u:-\\c}"` both print `\c`,
///   and `"${u:-\$c}"` prints the literal `$c` (measured);
/// * in a bare word every `\X` loses the backslash — `${u:-\c}` prints `c`
///   and `${u:-\\c}` prints `\c` (measured).
fn unescape_value_operand(s: &str, in_dqs: bool) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            // A backslash-newline continuation disappears entirely.
            Some('\n') => {}
            Some(d) => {
                if in_dqs {
                    if !matches!(d, '"' | '\\') {
                        out.push('\\');
                    }
                    out.push(d);
                } else if d == '"' || d == '\'' {
                    // A BARE word: the quote CHARACTERS are removed, their
                    // content is literal (bash `${u:-"x"}` prints `x`,
                    // measured). Without this the shIR kept operand `"x"`
                    // — the same bytes the valid DQS `"${u:-\"x\"}"`
                    // legitimately carries — one contract, two shells.
                } else {
                    out.push(d);
                }
            }
            None => out.push('\\'),
        }
    }
    out
}

/// Apply [`unescape_value_operand`] to a freshly parsed expansion's VALUE
/// operands. Called through the wrappers on the two `${...}` parsers below, so
/// no consumer of the AST can see the raw value text.
///
/// The PATTERN operands (`/`, `//`, `#`, `##`, `%`, `%%`) are deliberately left
/// exactly as they were sliced out of the source. bash removes one level of
/// backslash escaping from them (`"${v/Q/\c}"` replaces with `c`, `"${v/Q/\\c}"`
/// with `\c`), but that removal belongs to the code that knows it is building a
/// PATTERN, not here: a pattern's translation has to tell an escaped
/// metacharacter from a live one — `${v/\*/x}` replaces a literal `*` while
/// `${v/*/x}` replaces everything up to the first separator — and once the
/// removal has run, `\*` and `*` are the same text. `glob_to_regex` /
/// `repl_for_regex` in the renderer apply the removal where the distinction is
/// still available.
///
/// Measured against bash for `\c`, `\\c`, `\\\c`, `\\\\c`, `\Q`, `\\Q`, `\ `,
/// `\$` in every pattern operator, quoted and bare.
fn unescape_expansion_operands(pe: &mut crate::ast::ParameterExpansion, in_dqs: bool) {
    use crate::ast::ParameterExpansionOperator as Op;
    match &mut pe.operator {
        Op::DefaultValue(v)
        | Op::DefaultValueNonEmpty(v)
        | Op::AssignDefault(v)
        | Op::AssignDefaultNonEmpty(v)
        | Op::UseAlternative(v, _)
        | Op::ErrorIfUnset(v) => {
            *v = unescape_value_operand(v, in_dqs);
        }
        _ => {}
    }
}

/// Same, for a `Word` that came straight out of the source.
fn unescape_word_operands(mut w: crate::ast::Word, in_dqs: bool) -> crate::ast::Word {
    match &mut w {
        crate::ast::Word::ParameterExpansion(pe, _) => unescape_expansion_operands(pe, in_dqs),
        crate::ast::Word::StringInterpolation(si, _) => {
            for part in si.parts.iter_mut() {
                if let crate::ast::StringPart::ParameterExpansion(pe) = part {
                    unescape_expansion_operands(pe, in_dqs);
                }
            }
        }
        _ => {}
    }
    w
}

/// A raw (unescaped) `"` inside `${...}` of a DOUBLE-QUOTED string is a
/// bash quote TOGGLE that spans the expansion. bash lexes the whole WORD
/// with quote toggling and then removes the toggled quotes, so:
///
/// * `"${u:-"x"}"` is ONE word whose net operand is `x` (bash prints
///   `x`) — an even number of raw quotes, stripped here;
/// * `"${v/Q/"}"` leaves the word unterminated (the `}` lands outside the
///   expansion) and bash exits 2 — an odd number, a parse error.
///
/// `\"` (odd backslash parity) is the ESCAPED form and is left whole —
/// the operand's escape count is part of the raw shIR contract (§5.7).
/// Accepting raw and escaped quotes as the same operand was a raw-shIR
/// collision: `"${v/\"/Z}"` (replaces a literal `"`) and `"${v/"/Z}"`
/// (bash exit 2) emitted byte-identical shIR.
fn strip_toggle_dquotes(s: &str) -> Result<String, ParserError> {
    let b = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut raw = 0usize;
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'\\' => {
                // An escape pair: the escaped char cannot be a raw quote.
                if i + 1 < b.len() {
                    out.push('\\');
                    out.push(b[i + 1] as char);
                    i += 2;
                } else {
                    out.push('\\');
                    i += 1;
                }
            }
            b'"' => {
                raw += 1;
                i += 1;
            }
            _ => {
                let ch = s[i..].chars().next().unwrap_or('?');
                out.push(ch);
                i += ch.len_utf8();
            }
        }
    }
    if raw % 2 == 1 {
        return Err(ParserError::InvalidSyntax(
            "unterminated quote inside `${...}` in a double-quoted string".to_string(),
        ));
    }
    Ok(out)
}

/// Scan a double-quoted string's content into interpolation parts:
/// literal text, `$var` / `${...}` / `$((...))` / `$(...)` / backtick
/// substitutions. Shared by the lexer-driven `parse_string_interpolation`
/// and the LongOption-quoted-value path
/// (`parse_string_interpolation_from_literal` — `--x="${X}"` must keep
/// the expansion as a part, not flatten it into the literal; the corpus
/// test parse-longoption-with-dollar.sh documents this).
fn scan_interpolation_parts(content: &str) -> Result<Vec<StringPart>, ParserError> {
    use crate::ast::{Command, SimpleCommand, StringPart};
    use std::collections::BTreeMap;

    // Parse the string content to extract literal parts and variable references
    let mut parts = Vec::new();
    let mut current_literal = String::new();
    let mut i = 0;

    while i < content.len() {
        let _ch = content.chars().nth(i).unwrap_or('?');
        if content[i..].starts_with("\\\\") {
            // A literal backslash. The pre-pass leaves `\\` alone on purpose
            // (see `unescape_interpolation_content`); consuming the pair HERE
            // rather than there is what keeps the pair's meaning local, so
            // whatever follows it is still scanned normally: "a\\$b" is a
            // literal backslash followed by the expansion of `$b`, and
            // "a\\`x`" is a literal backslash followed by a command
            // substitution.
            //
            // This arm has to stay FIRST among the backslash arms. In the old
            // pre-collapsed form `\\`` meant "an escaped backtick
            // substitution", and it was read as exactly that, so
            // "a\\`echo hi\\`b" ran `echo hi` where bash prints a backslash
            // followed by the substitution's output (measured).
            current_literal.push('\\');
            i += 2;
        } else if content[i..].starts_with("\\`") {
            // We found a single-escaped backtick command substitution
            // First, add any accumulated literal text
            if !current_literal.is_empty() {
                parts.push(StringPart::Literal(current_literal.clone()));
                current_literal.clear();
            }

            // Find the closing escaped backtick
            i += 2; // skip the \`
            let cmd_start = i;
            while i < content.len() && !content[i..].starts_with("\\`") {
                let ch = content[i..].chars().next().unwrap_or('?');
                i += ch.len_utf8();
            }

            if i < content.len() {
                // We found a complete escaped command substitution
                let cmd_content = &content[cmd_start..i];
                i += 2; // skip the closing \`

                // Parse the command content as a pipeline (to handle pipes)
                if let Ok(cmd) = crate::parser::commands::parse_pipeline_from_text(cmd_content) {
                    parts.push(StringPart::CommandSubstitution(Box::new(cmd)));
                } else {
                    // Fall back to treating it as a literal
                    parts.push(StringPart::Literal(format!("\\`{}\\`", cmd_content)));
                }
            } else {
                // Unmatched single-escaped backtick (a DQS `\\`` with no
                // closing pair): bash consumes the backslash — the result
                // is a literal backtick, NOT `\\`` (echo-with-escaped-
                // backtick.sh + -and-quotes.sh print `Invalid
                // configuration `...`). In a backtick-cmdsub context a
                // MATCHED `\\`...\\`` pair is a nested substitution (the
                // branch above); an unmatched one is a literal backtick
                // in every context.
                parts.push(StringPart::Literal("`".to_string()));
                i = cmd_start;
            }
        } else if content[i..].starts_with("`") {
            // We found a backtick command substitution
            // First, add any accumulated literal text
            if !current_literal.is_empty() {
                parts.push(StringPart::Literal(current_literal.clone()));
                current_literal.clear();
            }

            // Find the closing backtick
            i += 1; // skip the opening `
            let cmd_start = i;
            while i < content.len() && content[i..].chars().next() != Some('`') {
                let ch = content[i..].chars().next().unwrap_or('?');
                i += ch.len_utf8();
            }

            if i < content.len() {
                // We found a complete command substitution
                let cmd_content = &content[cmd_start..i];
                i += 1; // skip the closing `

                // Parse the command content using the full parser to handle pipelines
                let sub_lexer = Lexer::new(cmd_content);
                let mut sub_parser = Parser::new_with_lexer(sub_lexer);
                match sub_parser.parse() {
                    Ok(commands) => {
                        eprintln!(
                            "DEBUG: String interpolation parsed command '{}' as {} commands",
                            cmd_content,
                            commands.len()
                        );
                        if commands.len() == 1 {
                            parts.push(StringPart::CommandSubstitution(Box::new(
                                commands[0].clone(),
                            )));
                        } else if commands.is_empty() {
                            // If no commands parsed, treat as a simple command with the text as argument
                            let placeholder_cmd = Command::Simple(SimpleCommand {
                                name: Word::Literal("echo".to_string(), None),
                                args: vec![Word::Literal(cmd_content.to_string(), None)],
                                redirects: Vec::new(),
                                env_vars: BTreeMap::new(),
                                stdout_used: true,
                                stderr_used: true,
                            });
                            parts.push(StringPart::CommandSubstitution(Box::new(placeholder_cmd)));
                        } else {
                            // If multiple commands, use the first one
                            parts.push(StringPart::CommandSubstitution(Box::new(
                                commands[0].clone(),
                            )));
                        }
                    }
                    Err(e) => {
                        eprintln!(
                            "DEBUG: String interpolation failed to parse command '{}': {:?}",
                            cmd_content, e
                        );
                        // Fall back to treating it as a literal
                        parts.push(StringPart::Literal(format!("`{}`", cmd_content)));
                    }
                }
            } else {
                // Unmatched backtick, treat as literal
                parts.push(StringPart::Literal("`".to_string()));
                i = cmd_start;
            }
        } else if i + 1 < content.len() && content[i..].starts_with("\\$") {
            // Escaped dollar sign \$ -> literal $
            current_literal.push('$');
            i += 2;
        } else if content[i..].starts_with("$") {
            // We found a variable reference (or a literal $ that's not a variable)
            // First, add any accumulated literal text
            if !current_literal.is_empty() {
                parts.push(StringPart::Literal(current_literal.clone()));
                current_literal.clear();
            }

            if i + 2 < content.len() && content[i..].starts_with("$((") {
                // `$(( ... ))` arithmetic expansion — find the matching
                // `))` (paren-balanced) and emit an Arithmetic part; before
                // the `$(` branch, or `(1+2)` would parse as a subshell
                // command (`echo "x=$((1+2))"` → running `1+2` as a command).
                let mut j = i + 3;
                let mut depth = 2usize;
                while j < content.len() && depth > 0 {
                    if content.as_bytes()[j] == b'(' {
                        depth += 1;
                    } else if content.as_bytes()[j] == b')' {
                        depth -= 1;
                    }
                    j += 1;
                }
                if depth == 0 {
                    parts.push(StringPart::Arithmetic(ArithmeticExpression {
                        expression: content[i + 3..j - 2].trim().to_string(),
                        tokens: vec![],
                    }));
                    i = j;
                    continue;
                }
                // unbalanced — fall through to the literal `$` handling
            }
            if i + 1 < content.len() && content[i + 1..].starts_with('(') {
                // Command substitution $(...)
                i += 2; // skip $ and (
                let cmd_start = i;
                let mut paren_count = 1;
                // Track single-quote depth inside $(): a ' inside $() starts
                // a single-quoted string where ( ) and $ are literal.
                // Also handle backslash escapes.
                let mut sq_depth = false;
                // Track double-quote depth inside $(): a " inside $() is a
                // double-quoted string where ' is literal and must NOT toggle
                // sq_depth.
                let mut dq_depth = 0i32;
                while i < content.len() && paren_count > 0 {
                    // Check for backslash escape first; skip the escaped char.
                    if content[i..].starts_with('\\') {
                        i += 2;
                        continue;
                    }
                    match content[i..].chars().next() {
                        Some('"') if dq_depth == 0 && !sq_depth => {
                            // Toggle double-quote depth. A `"` inside a
                            // single-quoted string within $() is LITERAL
                            // (bash: `awk '{ print $1 }' | sed 's/"//g'`
                            // inside a DQS) — it must not toggle dq_depth,
                            // or the closing `'` would be misread and the
                            // `)` would never close the substitution
                            // (parse-gaps: multiple-awk-in-dqs.sh).
                            dq_depth = 1;
                        }
                        Some('"') if !sq_depth => {
                            dq_depth = 0;
                        }
                        Some('\'') if dq_depth == 0 => {
                            // Toggle single-quote depth, but only when NOT
                            // inside a double-quoted string within $().
                            sq_depth = !sq_depth;
                        }
                        Some('(') if !sq_depth => paren_count += 1,
                        Some(')') if !sq_depth => paren_count -= 1,
                        _ => {}
                    }
                    let ch = content[i..].chars().next().unwrap_or('?');
                    i += ch.len_utf8();
                }
                if paren_count == 0 {
                    let cmd_content = &content[cmd_start..i - 1];
                    // Multi-command `$(cmd1\ncmd2)` bodies: the pipeline
                    // parser silently drops everything after the first
                    // pipeline (parse-dollar-paren-pipe.sh). Try the full
                    // parser FIRST only when the pipeline parse did not
                    // consume the whole text — a `$(( expr ))` mis-read
                    // (`$( ( expr ) )`) must keep the pipeline-parsed padded
                    // command shape the lowering recovers as arithmetic
                    // (parse-paren-close.sh).
                    match crate::parser::commands::parse_pipeline_from_text_with_rest(cmd_content) {
                        Ok((cmd, true)) => {
                            parts.push(StringPart::CommandSubstitution(Box::new(cmd)));
                        }
                        Ok((_, false)) | Err(_) => {
                            if let Ok(cmds) =
                                crate::parser::commands::parse_commands_from_text(cmd_content)
                            {
                                if cmds.is_empty() {
                                    parts.push(StringPart::Literal(format!("$({})", cmd_content)));
                                } else if cmds.len() == 1 {
                                    parts.push(StringPart::CommandSubstitution(Box::new(
                                        cmds.into_iter().next().unwrap(),
                                    )));
                                } else {
                                    let block = crate::ast::Block { commands: cmds };
                                    parts.push(StringPart::CommandSubstitution(Box::new(
                                        crate::ast::Command::Block(block),
                                    )));
                                }
                            } else {
                                parts.push(StringPart::Literal(format!("$({})", cmd_content)));
                            }
                        }
                    }
                } else {
                    current_literal.push_str("$(");
                    i = cmd_start;
                }
            } else if i + 1 < content.len() && content[i + 1..].starts_with('{') {
                // This is a parameter expansion ${...}
                i += 2; // skip $ and {
                let expansion_start = i;

                // Find the closing brace
                let mut brace_count = 1;
                while i < content.len() && brace_count > 0 {
                    match content[i..].chars().next() {
                        Some('{') => brace_count += 1,
                        Some('}') => brace_count -= 1,
                        _ => {}
                    }
                    let ch = content[i..].chars().next().unwrap_or('?');
                    i += ch.len_utf8();
                }

                if brace_count == 0 {
                    // We found a complete parameter expansion
                    let expansion_content = &content[expansion_start..i - 1]; // -1 to exclude the closing }

                    // A raw `"` toggles the quoting across the expansion:
                    // stripped when balanced, a parse error (bash exit 2)
                    // when not (see strip_toggle_dquotes).
                    let expansion_content = strip_toggle_dquotes(expansion_content)?;
                    let expansion_content = expansion_content.as_str();

                    // Parse the parameter expansion content
                    if let Ok(expansion_word) = parse_parameter_expansion_content(expansion_content)
                    {
                        parts.push(StringPart::ParameterExpansion(expansion_word));
                    } else {
                        // Fall back to treating it as a literal
                        parts.push(StringPart::Literal(format!("${{{}}}", expansion_content)));
                    }
                } else {
                    // Unmatched braces: bash rejects unterminated `${`
                    // at parse time (exit 2) — a real syntax error, not a
                    // literal (parse-parameter-expansion-eof.sh: the old
                    // literal fallback silently executed the broken word,
                    // bash=2 vs estree=0). The CLI's parse-error fallback
                    // reproduces bash's verdict.
                    return Err(ParserError::InvalidSyntax(
                        "unterminated `${` in double-quoted string".to_string(),
                    ));
                }
            } else {
                // Simple variable reference like $var or a literal $ followed by a non-variable char
                // Skip the $ for inspection, but if it's not a valid variable start we'll treat it as literal
                i += 1; // skip the $

                // If there's no following character, treat the $ as a literal
                if i >= content.len() {
                    current_literal.push('$');
                    break;
                }

                let next_char = content[i..].chars().next().unwrap();
                if next_char == '#'
                    || next_char == '@'
                    || next_char == '*'
                    || next_char == '?'
                    || next_char == '-'
                    || next_char == '!'
                    || next_char == '$'
                {
                    // Special shell variable
                    parts.push(StringPart::Variable(next_char.to_string()));
                    i += 1;
                } else if next_char.is_alphanumeric() || next_char == '_' {
                    // Regular variable name
                    let var_start = i;
                    while i < content.len() {
                        let nc = content[i..].chars().next();
                        if let Some(c) = nc {
                            if c.is_alphanumeric() || c == '_' {
                                let ch = content[i..].chars().next().unwrap_or('?');
                                i += ch.len_utf8();
                            } else {
                                break;
                            }
                        } else {
                            break;
                        }
                    }
                    let var_name = &content[var_start..i];
                    if !var_name.is_empty() {
                        parts.push(StringPart::Variable(var_name.to_string()));
                    }
                } else {
                    // Not a recognized variable start; treat the $ as a literal and
                    // leave the following character to be processed in the next loop iteration.
                    current_literal.push('$');
                }
            }
        } else if content[i..].starts_with("$") {
            // Found a $ inside a literal-style string. This could be a variable or a literal $.
            // Treat it similarly to parse_string_interpolation: preserve $ when it's not a valid variable start.
            if !current_literal.is_empty() {
                parts.push(StringPart::Literal(current_literal.clone()));
                current_literal.clear();
            }

            if i + 2 < content.len() && content[i..].starts_with("$((") {
                // `$(( ... ))` arithmetic expansion — find the matching
                // `))` (paren-balanced) and emit an Arithmetic part; before
                // the `$(` branch, or `(1+2)` would parse as a subshell
                // command (`echo "x=$((1+2))"` → running `1+2` as a command).
                let mut j = i + 3;
                let mut depth = 2usize;
                while j < content.len() && depth > 0 {
                    if content.as_bytes()[j] == b'(' {
                        depth += 1;
                    } else if content.as_bytes()[j] == b')' {
                        depth -= 1;
                    }
                    j += 1;
                }
                if depth == 0 {
                    parts.push(StringPart::Arithmetic(ArithmeticExpression {
                        expression: content[i + 3..j - 2].trim().to_string(),
                        tokens: vec![],
                    }));
                    i = j;
                    continue;
                }
                // unbalanced — fall through to the literal `$` handling
            }
            if i + 1 < content.len() && content[i + 1..].starts_with('(') {
                // Command substitution $(...)
                i += 2; // skip $ and (
                let cmd_start = i;
                let mut paren_count = 1;
                while i < content.len() && paren_count > 0 {
                    match content[i..].chars().next() {
                        Some('(') => paren_count += 1,
                        Some(')') => paren_count -= 1,
                        _ => {}
                    }
                    let ch = content[i..].chars().next().unwrap_or('?');
                    i += ch.len_utf8();
                }
                if paren_count == 0 {
                    let cmd_content = &content[cmd_start..i - 1];
                    if crate::debug::is_debug_enabled() {
                        eprintln!("DEBUG parse_string_interpolation: found $(...), cmd_content len={}, first 80: {:?}", cmd_content.len(), &cmd_content[..cmd_content.len().min(80)]);
                    }
                    if let Ok(cmds) = crate::parser::commands::parse_commands_from_text(cmd_content)
                    {
                        if crate::debug::is_debug_enabled() {
                            eprintln!("DEBUG parse_string_interpolation: parse_commands_from_text OK, {} commands", cmds.len());
                        }
                        if cmds.is_empty() {
                            parts.push(StringPart::Literal(format!("$({})", cmd_content)));
                        } else if cmds.len() == 1 {
                            parts.push(StringPart::CommandSubstitution(Box::new(
                                cmds.into_iter().next().unwrap(),
                            )));
                        } else {
                            let block = crate::ast::Block { commands: cmds };
                            parts.push(StringPart::CommandSubstitution(Box::new(
                                crate::ast::Command::Block(block),
                            )));
                        }
                    } else {
                        if crate::debug::is_debug_enabled() {
                            eprintln!("DEBUG parse_string_interpolation: parse_commands_from_text FAILED, trying pipeline");
                        }
                        // Fallback: try the old pipeline-based parser
                        if let Ok(cmd) =
                            crate::parser::commands::parse_pipeline_from_text(cmd_content)
                        {
                            if crate::debug::is_debug_enabled() {
                                eprintln!("DEBUG parse_string_interpolation: pipeline parser OK");
                            }
                            parts.push(StringPart::CommandSubstitution(Box::new(cmd)));
                        } else {
                            if crate::debug::is_debug_enabled() {
                                eprintln!("DEBUG parse_string_interpolation: both parsers failed, using literal");
                            }
                            parts.push(StringPart::Literal(format!("$({})", cmd_content)));
                        }
                    }
                } else {
                    current_literal.push_str("$(");
                    i = cmd_start;
                }
            } else if i + 1 < content.len() && content[i + 1..].starts_with('{') {
                i += 2; // skip $ and {
                let expansion_start = i;
                let mut brace_count = 1;
                while i < content.len() && brace_count > 0 {
                    match content[i..].chars().next() {
                        Some('{') => brace_count += 1,
                        Some('}') => brace_count -= 1,
                        _ => {}
                    }
                    let ch = content[i..].chars().next().unwrap_or('?');
                    i += ch.len_utf8();
                }

                if brace_count == 0 {
                    let expansion_content = &content[expansion_start..i - 1];
                    // Same rule as the identical arm in
                    // parse_string_interpolation: a raw `"` toggles the
                    // quoting across the expansion — stripped when
                    // balanced, bash's exit 2 when not (see
                    // strip_toggle_dquotes).
                    let expansion_content = strip_toggle_dquotes(expansion_content)?;
                    let expansion_content = expansion_content.as_str();
                    if let Ok(expansion_word) = parse_parameter_expansion_content(expansion_content)
                    {
                        parts.push(StringPart::ParameterExpansion(expansion_word));
                    } else {
                        parts.push(StringPart::Literal(format!("${{{}}}", expansion_content)));
                    }
                } else {
                    // Unmatched braces: bash rejects unterminated `${`
                    // at parse time (exit 2) — a real syntax error, not a
                    // literal (see the identical arm in
                    // parse_string_interpolation).
                    return Err(ParserError::InvalidSyntax(
                        "unterminated `${` in double-quoted string".to_string(),
                    ));
                }
            } else {
                // Simple $var or special var or literal $
                i += 1; // skip $
                if i >= content.len() {
                    current_literal.push('$');
                    break;
                }

                let next_char = content[i..].chars().next().unwrap();
                if next_char == '#'
                    || next_char == '@'
                    || next_char == '*'
                    || next_char == '?'
                    || next_char == '-'
                    || next_char == '!'
                    || next_char == '$'
                {
                    parts.push(StringPart::Variable(next_char.to_string()));
                    let ch = content[i..].chars().next().unwrap_or('?');
                    i += ch.len_utf8();
                } else if next_char.is_alphanumeric() || next_char == '_' {
                    let var_start = i;
                    while i < content.len() {
                        let nc = content[i..].chars().next();
                        if let Some(c) = nc {
                            if c.is_alphanumeric() || c == '_' {
                                let ch = content[i..].chars().next().unwrap_or('?');
                                i += ch.len_utf8();
                            } else {
                                break;
                            }
                        } else {
                            break;
                        }
                    }
                    let var_name = &content[var_start..i];
                    if !var_name.is_empty() {
                        parts.push(StringPart::Variable(var_name.to_string()));
                    }
                } else {
                    // Not a variable - keep the $ as a literal and continue
                    current_literal.push('$');
                }
            }
        } else {
            // Add to current literal
            let ch = content[i..].chars().next().unwrap();
            current_literal.push(ch);
            i += ch.len_utf8();
        }
    }

    // Add any remaining literal text
    if !current_literal.is_empty() {
        parts.push(StringPart::Literal(current_literal));
    }

    // If we have no parts, this shouldn't happen, but handle it gracefully
    if parts.is_empty() {
        parts.push(StringPart::Literal(content.to_string()));
    }

    Ok(parts)
}

/// Parse a literal string as string interpolation — the LongOption lexer
/// path (`--x="${X}"` merges the quoted value into the option text as raw
/// text) and the Perl generator's echo/arg handling re-parse a quoted
/// value that may hold expansions. The FULL scanner runs here (not just
/// backticks): `--x="${X}"` must produce a ParameterExpansion part or the
/// generated code prints `\${X}` literally (parse-longoption-with-dollar.sh). to handle escaped backticks
pub fn parse_string_interpolation_from_literal(
    literal: &str,
) -> Result<StringInterpolation, ParserError> {
    // Remove outer quotes if present
    let content = if (literal.starts_with('"') && literal.ends_with('"'))
        || (literal.starts_with('\'') && literal.ends_with('\''))
    {
        &literal[1..literal.len() - 1]
    } else {
        literal
    };

    let content = unescape_interpolation_content(content);

    let parts = scan_interpolation_parts(&content)?;

    Ok(StringInterpolation { parts })
}

/// zsh `${(flags)...}` parameter-expansion flag prefix (core request
/// zsh-sh-go-20260815-000728): `(flag)` / `(flag:sep:)` / `(flag.sep.)`
/// immediately after `${` — the tree-sitter-zsh `flag` node (flag_name
/// = `[a-zA-Z@-]+`). Real bash rejects `${(...` ("bad substitution"),
/// so recognizing the prefix cannot collide with any bash shape.
/// Returns (flag-text, optional separator, the remainder after `)`).
fn split_zsh_flag_prefix(content: &str) -> Option<(String, Option<String>, &str)> {
    let rest = content.strip_prefix('(')?;
    let close = rest.find(')')?;
    let flag_text = &rest[..close];
    if flag_text.is_empty() {
        return None;
    }
    let name_len = flag_text
        .bytes()
        .take_while(|b| b.is_ascii_alphabetic() || matches!(b, b'@' | b'-'))
        .count();
    if name_len == 0 {
        return None;
    }
    let name = &flag_text[..name_len];
    let tail = &flag_text[name_len..];
    let sep = if tail.is_empty() {
        None
    } else if let Some(sep_text) = tail.strip_prefix(':') {
        // `(flag:sep:)`
        let end = sep_text.find(':')?;
        Some(sep_text[..end].to_string())
    } else if let Some(sep_text) = tail.strip_prefix('.') {
        // `(flag.sep.)`
        let end = sep_text.find('.')?;
        Some(sep_text[..end].to_string())
    } else {
        return None;
    };
    Some((name.to_string(), sep, &rest[close + 1..]))
}

/// Is `s` a plain variable name (or a zsh special-param single char)?
/// The zsh-flag contract only carries the plain-name form.
fn is_plain_zsh_var_name(s: &str) -> bool {
    let mut chars = s.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphabetic() || c == '_' => {
            chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
        }
        Some(c) => matches!(c, '@' | '*' | '#' | '?' | '$' | '!' | '-') && chars.next().is_none(),
        None => false,
    }
}

/// `${arr[(i)pat]}` — a zsh subscript SEARCH flag inside the brackets:
/// key of the form `(flag)pattern` (the tree-sitter-zsh `flag` node in
/// subscript position). Returns (flag-text, pattern).
fn split_zsh_subscript_flag(key: &str) -> Option<(String, String)> {
    let rest = key.strip_prefix('(')?;
    let close = rest.find(')')?;
    let flag_text = &rest[..close];
    if flag_text.is_empty()
        || !flag_text
            .bytes()
            .all(|b| b.is_ascii_alphabetic() || matches!(b, b'@' | b'-'))
    {
        return None;
    }
    Some((flag_text.to_string(), rest[close + 1..].to_string()))
}

/// Split a `${...}` BODY into the parameter name it names and the text that
/// follows it. Bash parses the NAME first — a plain identifier, a positional
/// number, or one of `@ * # ? $ ! -` — and only then the OPERATOR, so every
/// character after the name belongs to the operator's operand/pattern.
///
/// The operator chains below instead scan the WHOLE body for operator
/// characters, and that is what broke `${v##*[![:space:]]}`: the `:` of the
/// POSIX class was read as a `${v:offset:length}` slice separator, so the
/// body became `v##*[![` + `space` + `]]` and every backend emitted a
/// substring call on a variable literally named `v##*[![`.
///
/// A `[...]` subscript is deliberately NOT consumed here: `${arr[@]#pat}`
/// already has its own (element-wise) path, and this helper must not change
/// it. `None` when the body has no name prefix at all.
fn split_parameter_name(body: &str) -> Option<(&str, &str)> {
    let b = body.as_bytes();
    let first = *b.first()?;
    let mut i = 0;
    if matches!(first, b'@' | b'*' | b'#' | b'?' | b'$' | b'!' | b'-') {
        i = 1;
    } else {
        while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
            i += 1;
        }
        if i == 0 {
            return None;
        }
    }
    Some((&body[..i], &body[i..]))
}

/// The four pattern-trim operators, recognised by NAME-FIRST parsing: a `:`,
/// `[`, `]`, `!`, `*`, `?` or POSIX class inside the PATTERN is ordinary
/// pattern text, never an operator.
///
/// Returns `(name, op, pattern)` for `${v#pat}` / `${v##pat}` / `${v%pat}` /
/// `${v%%pat}`; `None` for every other body (slices, defaults, substitutions,
/// lengths, subscripts …), which keep their existing paths.
fn split_trim_operator(body: &str) -> Option<(&str, &'static str, &str)> {
    let (name, rest) = split_parameter_name(body)?;
    for op in ["##", "%%", "#", "%"] {
        if let Some(pattern) = rest.strip_prefix(op) {
            return Some((name, op, pattern));
        }
    }
    None
}

/// Build the trim expansion for a `split_trim_operator` result. `##*/` and
/// `%/*` keep the dedicated Basename/Dirname operators the heuristic chains
/// assign them; everything else is the general trim.
fn trim_expansion(body: &str) -> Option<ParameterExpansion> {
    let (name, op, pattern) = split_trim_operator(body)?;
    let operator = match (op, pattern) {
        ("##", "*/") => ParameterExpansionOperator::Basename,
        ("%", "/*") => ParameterExpansionOperator::Dirname,
        ("##", p) => ParameterExpansionOperator::RemoveLongestPrefix(p.to_string()),
        ("%%", p) => ParameterExpansionOperator::RemoveLongestSuffix(p.to_string()),
        ("#", p) => ParameterExpansionOperator::RemoveShortestPrefix(p.to_string()),
        ("%", p) => ParameterExpansionOperator::RemoveShortestSuffix(p.to_string()),
        _ => return None,
    };
    Some(ParameterExpansion {
        variable: name.to_string(),
        operator,
        is_mutable: true,
    })
}

/// Recognise a `:`-prefixed operator (`:-`, `:=`, `:+`, `:?`) at the FIRST
/// colon of the body only. Bash takes the variable name as the maximal
/// plain-name prefix, so a colon later in the text belongs to the operand:
/// `${s:1:-1}` is a substring whose length is `-1`, NOT `${s:1:-1}` with
/// default `1`. Splitting on the first `:-` anywhere conflated the two and
/// discarded the sign of the length (zig-20261021-param-lowering-gaps §2).
///
/// Returns `(name, op, operand)`; `None` when the first colon does not
/// introduce one of the four operators (a substring/array slice instead).
fn split_colon_operator(content: &str) -> Option<(&str, &'static str, &str)> {
    let cp = content.find(':')?;
    let rest = &content[cp + 1..];
    let op = match rest.as_bytes().first().copied()? {
        b'-' => ":-",
        b'=' => ":=",
        b'+' => ":+",
        b'?' => ":?",
        _ => return None,
    };
    Some((&content[..cp], op, &rest[1..]))
}

/// Build the [`ParameterExpansion`] for a `split_colon_operator` result.
/// `:+` maps to [`ParameterExpansionOperator::UseAlternative`] with the
/// non-empty test — folding it into `:-` (as the parser used to) makes the
/// A1 unable to distinguish `${x:+y}` from `${x:-y}` in every backend.
fn colon_operator_expansion(var: &str, op: &str, operand: &str) -> ParameterExpansion {
    let operator = match op {
        ":=" => ParameterExpansionOperator::AssignDefaultNonEmpty(operand.to_string()),
        ":+" => ParameterExpansionOperator::UseAlternative(operand.to_string(), true),
        ":?" => ParameterExpansionOperator::ErrorIfUnset(operand.to_string()),
        _ => ParameterExpansionOperator::DefaultValueNonEmpty(operand.to_string()),
    };
    ParameterExpansion {
        variable: var.to_string(),
        operator,
        is_mutable: true,
    }
}

pub fn parse_parameter_expansion_content(content: &str) -> Result<ParameterExpansion, ParserError> {
    let mut pe = parse_parameter_expansion_content_inner(content)?;
    // A double-quoted `${...}`: the VALUE operand follows the double-quote
    // rule, the pattern operands the pattern rule (see the helpers above).
    unescape_expansion_operands(&mut pe, true);
    Ok(pe)
}

/// The parser proper; `parse_parameter_expansion_content` wraps it to apply
/// the operand backslash rules. Do not call this directly from new code.
fn parse_parameter_expansion_content_inner(
    content: &str,
) -> Result<ParameterExpansion, ParserError> {
    // Parse parameter expansion content like "arr[1]", "map[foo]", "#arr[@]", etc.

    // zsh `${(flags)...}` flag prefix (core request
    // zsh-sh-go-20260815-000728): `${(f)x}`, `${(s:,:)x}`,
    // `${(j:,:)arr}`, `${(U)x}`, `${(t)x}`. Real bash rejects `${(...`
    // as a bad substitution, so no bash shape can collide with the
    // prefix. Only the plain-name form carries the flag contract
    // (`param("", name, flags[, sep])`); a flag combined with a bash
    // operator (`${(U)x:-d}`) falls through to the legacy opaque shape
    // (flag absorbed into the name) exactly like today.
    if let Some((zflags, zsep, zrest)) = split_zsh_flag_prefix(content) {
        if is_plain_zsh_var_name(zrest) {
            return Ok(ParameterExpansion {
                variable: zrest.to_string(),
                operator: ParameterExpansionOperator::ZshFlags(zflags, zsep),
                is_mutable: true,
            });
        }
    }

    // PATTERN TRIMS FIRST — same rule as the unquoted parser: the operator
    // is found by parsing the NAME, so a `:` inside the pattern is pattern
    // text (`${v##*[![:space:]]}` must not become a `${v::len}` slice).
    if let Some(pe) = trim_expansion(content) {
        return Ok(pe);
    }

    // Check for array length: #arr[@]
    if content.starts_with('#') && content.contains('[') && content.contains(']') {
        if let Some(bracket_start) = content.find('[') {
            if let Some(_bracket_end) = content.rfind(']') {
                // Keep the # prefix in the variable name so the generator can detect it
                let array_name = &content[..bracket_start]; // Keep # prefix
                return Ok(ParameterExpansion {
                    variable: array_name.to_string(),
                    operator: ParameterExpansionOperator::ArraySlice("@".to_string(), None),
                    is_mutable: true,
                });
            }
        }
    }

    // Check for map keys: !map[@]
    if content.starts_with('!') && content.contains('[') && content.contains(']') {
        if let Some(bracket_start) = content.find('[') {
            if let Some(bracket_end) = content.rfind(']') {
                let map_name = &content[1..bracket_start]; // Remove ! prefix
                                                           // This should return a Word::MapKeys, but we're in a ParameterExpansion context
                                                           // so we mark it with a special operator that the generator can recognize
                                                           //
                                                           // A SLICE after the subscript (`${!p*[@]:0:3}`) used to be
                                                           // swallowed here: the operator was hard-coded to `[@]`
                                                           // with no bounds, so the renderer never saw the `:0:3`
                                                           // and could not report bash's "bad substitution" for the
                                                           // `*` spelling. Carry the bounds through (a trailing `:`
                                                           // on a legal `${!p[@]:0:2}` keeps them too).
                let trailing = &content[bracket_end + 1..];
                if let Some(spec) = trailing.strip_prefix(':') {
                    let (off, len) = match spec.find(':') {
                        Some(colon) => (&spec[..colon], Some(spec[colon + 1..].to_string())),
                        None => (spec, None),
                    };
                    return Ok(ParameterExpansion {
                        variable: format!("!{}", map_name),
                        operator: ParameterExpansionOperator::ArraySlice(
                            off.to_string(),
                            len,
                        ),
                        is_mutable: true,
                    });
                }
                return Ok(ParameterExpansion {
                    variable: format!("!{}", map_name), // Keep the ! prefix to indicate map keys
                    operator: ParameterExpansionOperator::ArraySlice("@".to_string(), None),
                    is_mutable: true,
                });
            }
        }
    }

    // Check for substring syntax ${var::length} BEFORE :-
    // because ::-2 would match :-2 incorrectly.
    if content.contains("::") {
        let colon_pos = content.find("::").unwrap();
        let var_name = &content[..colon_pos];
        let rest = &content[colon_pos + 2..];
        return Ok(ParameterExpansion {
            variable: var_name.to_string(),
            operator: ParameterExpansionOperator::ArraySlice(
                "0".to_string(),
                Some(rest.to_string()),
            ),
            is_mutable: true,
        });
    }

    // Check for parameter expansion operators with colon prefix BEFORE array access.
    // Only the FIRST colon can introduce one (`${s:1:-1}` is a slice: the
    // `-1` is the length, not a `:-` default).
    if let Some((var, op, operand)) = split_colon_operator(content) {
        return Ok(colon_operator_expansion(var, op, operand));
    }

    // Check for ${var:offset} or ${var:offset:length} - substring/array-slice
    // Single colon NOT followed by - = + ? : (those are handled above).
    // Must come AFTER the [...] check because patterns like ${arr[@]:offset} have
    // brackets and should be handled by the array-access branch first.
    // We only reach here for simple variable names (no brackets) like ${@:3} or ${var:offset}.

    // Check for operators that use `//` and `/` BEFORE checking for array access,
    // because patterns like ${var//[^a-z]/_} contain brackets that look like array access.
    // Must check these before the array-access branch.

    // Check for // pattern substitution: ${var//pattern/replacement}
    if content.contains("//") {
        let parts: Vec<&str> = content.splitn(2, "//").collect();
        if parts.len() == 2 {
            let pattern_replacement = parts[1];
            if let Some(slash_pos) = pattern_replacement.find('/') {
                let pattern = &pattern_replacement[..slash_pos];
                let replacement = &pattern_replacement[slash_pos + 1..];
                return Ok(ParameterExpansion {
                    variable: parts[0].to_string(),
                    operator: ParameterExpansionOperator::SubstituteAll(
                        pattern.to_string(),
                        replacement.to_string(),
                    ),
                    is_mutable: true,
                });
            }
        }
    }
    // Single / pattern substitution: ${var/pattern/replacement} (first
    // occurrence only — SubstituteFirst).
    if content.contains('/') {
        let parts: Vec<&str> = content.splitn(3, '/').collect();
        if parts.len() == 3 {
            return Ok(ParameterExpansion {
                variable: parts[0].to_string(),
                operator: ParameterExpansionOperator::SubstituteFirst(
                    parts[1].to_string(),
                    parts[2].to_string(),
                ),
                is_mutable: true,
            });
        }
    }

    // Check for array/map access: arr[1], map[foo]
    // IMPORTANT: This check must come AFTER the // and / substitution checks above,
    // because a regex character class like [a-z] inside a substitution pattern
    // would otherwise be misinterpreted as array access.
    if content.contains('[') && content.contains(']') {
        // Guard: if the part BEFORE the `[` contains pattern-removal or
        // substitution operators (`${x##*[/\\]}` — a bracket CLASS inside
        // the pattern, not a subscript), fall through to the operator
        // checks below (mirrors the parse_variable_expansion copy).
        let pattern_op_before_bracket = content.find('[').map_or(false, |bs| {
            content[..bs].contains('#') || content[..bs].contains('%') || content[..bs].contains('/')
        });
        if !pattern_op_before_bracket {
        if let Some(bracket_start) = content.find('[') {
            if let Some(bracket_end) = content.rfind(']') {
                let var_name = &content[..bracket_start];
                let key = &content[bracket_start + 1..bracket_end];

                // Special case: if key is "@", this is array iteration — and
                // `[*]` when a slice follows, mirroring the bracket branch above
                // (`${arr[*]:off:len}` is bash's element slice too; the offset
                // and length used to be dropped and the WHOLE array returned).
                // Without a ':' the `*` subscript keeps its ordinary path.
                if key == "@"
                    || (key == "*" && content[bracket_end + 1..].starts_with(':'))
                {
                    // Check if there is a slice specification after the bracket: @]:offset:length
                    let rest = &content[bracket_end + 1..];
                    if rest.starts_with(':') {
                        // The `[*]` face rides in the name (see the bracket
                        // branch above): the renderer reads IFS[0] for `[*]`
                        // and a space for `[@]`, and a slice arm that does not
                        // know the face must default to the `[@]` one.
                        let face_name = if key == "*" {
                            format!("{var_name}[*]")
                        } else {
                            var_name.to_string()
                        };
                        let slice_spec = &rest[1..]; // skip ':'
                        if let Some(colon_pos) = slice_spec.find(':') {
                            let offset = &slice_spec[..colon_pos];
                            let length = &slice_spec[colon_pos + 1..];
                            return Ok(ParameterExpansion {
                                variable: face_name,
                                operator: ParameterExpansionOperator::ArraySlice(
                                    offset.to_string(),
                                    Some(length.to_string()),
                                ),
                                is_mutable: true,
                            });
                        } else {
                            // offset without length
                            return Ok(ParameterExpansion {
                                variable: face_name,
                                operator: ParameterExpansionOperator::ArraySlice(
                                    slice_spec.to_string(),
                                    None,
                                ),
                                is_mutable: true,
                            });
                        }
                    }
                    return Ok(ParameterExpansion {
                        variable: var_name.to_string(),
                        operator: ParameterExpansionOperator::ArraySlice("@".to_string(), None),
                        is_mutable: true,
                    });
                }

                // Check if there is an operator after the bracket
                let rest = &content[bracket_end + 1..];

                // Handle operators on array elements (rest contains the operator + pattern)
                if rest.starts_with("##") {
                    let pattern = &rest[2..];
                    return Ok(ParameterExpansion {
                        variable: format!("{}[{}]", var_name, key),
                        operator: ParameterExpansionOperator::RemoveLongestPrefix(
                            pattern.to_string(),
                        ),
                        is_mutable: true,
                    });
                } else if rest.starts_with('#') {
                    let pattern = &rest[1..];
                    return Ok(ParameterExpansion {
                        variable: format!("{}[{}]", var_name, key),
                        operator: ParameterExpansionOperator::RemoveShortestPrefix(
                            pattern.to_string(),
                        ),
                        is_mutable: true,
                    });
                } else if rest.starts_with("%%") {
                    let pattern = &rest[2..];
                    return Ok(ParameterExpansion {
                        variable: format!("{}[{}]", var_name, key),
                        operator: ParameterExpansionOperator::RemoveLongestSuffix(
                            pattern.to_string(),
                        ),
                        is_mutable: true,
                    });
                } else if rest.starts_with('%') {
                    let pattern = &rest[1..];
                    return Ok(ParameterExpansion {
                        variable: format!("{}[{}]", var_name, key),
                        operator: ParameterExpansionOperator::RemoveShortestSuffix(
                            pattern.to_string(),
                        ),
                        is_mutable: true,
                    });
                } else if rest == "^^" {
                    return Ok(ParameterExpansion {
                        variable: format!("{}[{}]", var_name, key),
                        operator: ParameterExpansionOperator::UppercaseAll,
                        is_mutable: true,
                    });
                } else if rest == ",," {
                    return Ok(ParameterExpansion {
                        variable: format!("{}[{}]", var_name, key),
                        operator: ParameterExpansionOperator::LowercaseAll,
                        is_mutable: true,
                    });
                } else if rest == "^" {
                    return Ok(ParameterExpansion {
                        variable: format!("{}[{}]", var_name, key),
                        operator: ParameterExpansionOperator::UppercaseFirst,
                        is_mutable: true,
                    });
                } else if rest == "," {
                    return Ok(ParameterExpansion {
                        variable: format!("{}[{}]", var_name, key),
                        operator: ParameterExpansionOperator::LowercaseFirst,
                        is_mutable: true,
                    });
                } else if rest.starts_with('/') {
                    // This is ${arr[1]/pattern/replacement} - substitution on an array element
                    // We'll handle this later - for now, just treat as array access
                } else if !rest.is_empty() && !rest.starts_with(':') {
                    // Trailing junk after `]` (e.g. `${arr[1]>2}`, `${arr[1]foo}`):
                    // bash rejects the whole expansion as a "bad substitution"
                    // (skips the command, status 1). A `:` continuation is a
                    // valid element slice — falls through below (pre-existing
                    // behavior).
                    return Ok(ParameterExpansion {
                        variable: content.to_string(),
                        operator: ParameterExpansionOperator::BadSubstitution,
                        is_mutable: true,
                    });
                }

                // This is array/map access - we'll handle this in the generator
                // (but FIRST check the zsh subscript SEARCH flags —
                // `${arr[(i)pat]}` / `[(I)]` / `[(k)]` / `[(r)]`: the flag
                // stays in the subscript text here and is split into the
                // param args at lowering, `param("", "arr", "i", "pat")`).
                if let Some((sflag, spat)) = split_zsh_subscript_flag(key) {
                    return Ok(ParameterExpansion {
                        variable: var_name.to_string(),
                        operator: ParameterExpansionOperator::ZshFlags(sflag, Some(spat)),
                        is_mutable: true,
                    });
                }
                return Ok(ParameterExpansion {
                    variable: format!("{}[{}]", var_name, key),
                    operator: ParameterExpansionOperator::None,
                    is_mutable: true,
                });
            }
        }
        }
    }

    // Check for ${var:offset} or ${var:offset:length} - substring/array-slice
    // Single colon NOT followed by - = + ? : (those are handled above).
    // Must come AFTER the [...] check because patterns like ${arr[@]:offset} have
    // brackets and should be handled by the array-access branch first.
    // We only reach here for simple variable names (no brackets) like ${@:3} or ${var:offset}.
    // Also guard against operator patterns like ${var%%pattern} where the pattern
    // contains ':' by checking that no operator characters precede the colon.
    if content.contains(':')
        && !content.contains('[')
        && !content.contains(']')
        && !content.contains("::")
        && !content.contains('%')
        && !content.contains('#')
        && !content.contains('/')
        && !content.contains('^')
        && !content.contains(',')
    {
        let colon_pos = content.find(':').unwrap();
        // Only treat as ArraySlice if the colon is at a position that could be
        // after a variable name (not after an operator).
        if colon_pos > 0 {
            let var_name = &content[..colon_pos];
            let rest = &content[colon_pos + 1..];
            if let Some(second_colon) = rest.find(':') {
                let offset = &rest[..second_colon];
                let length = &rest[second_colon + 1..];
                return Ok(ParameterExpansion {
                    variable: var_name.to_string(),
                    operator: ParameterExpansionOperator::ArraySlice(
                        offset.to_string(),
                        Some(length.to_string()),
                    ),
                    is_mutable: true,
                });
            } else {
                return Ok(ParameterExpansion {
                    variable: var_name.to_string(),
                    operator: ParameterExpansionOperator::ArraySlice(rest.to_string(), None),
                    is_mutable: true,
                });
            }
        }
    }

    // Check for parameter expansion operators (except // and / which are checked above)
    // Check longer patterns first to avoid partial matches
    if content.ends_with("^^") {
        let base_var = content.trim_end_matches("^^");
        Ok(ParameterExpansion {
            variable: base_var.to_string(),
            operator: ParameterExpansionOperator::UppercaseAll,
            is_mutable: true,
        })
    } else if content.ends_with(",,") {
        let base_var = content.trim_end_matches(",,");
        Ok(ParameterExpansion {
            variable: base_var.to_string(),
            operator: ParameterExpansionOperator::LowercaseAll,
            is_mutable: true,
        })
    } else if content.ends_with("^") && !content.ends_with("^^") {
        let base_var = content.trim_end_matches("^");
        Ok(ParameterExpansion {
            variable: base_var.to_string(),
            operator: ParameterExpansionOperator::UppercaseFirst,
            is_mutable: true,
        })
    } else if content.ends_with(",") && !content.ends_with(",,") {
        let base_var = content.trim_end_matches(",");
        Ok(ParameterExpansion {
            variable: base_var.to_string(),
            operator: ParameterExpansionOperator::LowercaseFirst,
            is_mutable: true,
        })
    } else if content.ends_with("##*/") {
        let base_var = content.trim_end_matches("##*/");
        Ok(ParameterExpansion {
            variable: base_var.to_string(),
            operator: ParameterExpansionOperator::Basename,
            is_mutable: true,
        })
    } else if content.ends_with("%/*") && !content.ends_with("%%/*") {
        let base_var = content.trim_end_matches("%/*");
        Ok(ParameterExpansion {
            variable: base_var.to_string(),
            operator: ParameterExpansionOperator::Dirname,
            is_mutable: true,
        })
    } else if content.contains("##") && !content.ends_with("##*/") {
        let parts: Vec<&str> = content.split("##").collect();
        if parts.len() == 2 {
            Ok(ParameterExpansion {
                variable: parts[0].to_string(),
                operator: ParameterExpansionOperator::RemoveLongestPrefix(parts[1].to_string()),
                is_mutable: true,
            })
        } else {
            Ok(ParameterExpansion {
                variable: content.to_string(),
                operator: ParameterExpansionOperator::None,
                is_mutable: true,
            })
        }
    } else if content.contains("%%") && !(content.ends_with("%/*") && !content.ends_with("%%/*")) {
        let parts: Vec<&str> = content.split("%%").collect();
        if parts.len() == 2 {
            Ok(ParameterExpansion {
                variable: parts[0].to_string(),
                operator: ParameterExpansionOperator::RemoveLongestSuffix(parts[1].to_string()),
                is_mutable: true,
            })
        } else {
            Ok(ParameterExpansion {
                variable: content.to_string(),
                operator: ParameterExpansionOperator::None,
                is_mutable: true,
            })
        }
    } else if content.contains("#") && !content.starts_with('#') && !content.contains("##") {
        let parts: Vec<&str> = content.split("#").collect();
        if parts.len() == 2 {
            Ok(ParameterExpansion {
                variable: parts[0].to_string(),
                operator: ParameterExpansionOperator::RemoveShortestPrefix(parts[1].to_string()),
                is_mutable: true,
            })
        } else {
            Ok(ParameterExpansion {
                variable: content.to_string(),
                operator: ParameterExpansionOperator::None,
                is_mutable: true,
            })
        }
    } else if content.contains("%")
        && !content.contains("%%")
        && !(content.ends_with("%/*") && !content.ends_with("%%/*"))
    {
        let parts: Vec<&str> = content.split("%").collect();
        if parts.len() == 2 {
            Ok(ParameterExpansion {
                variable: parts[0].to_string(),
                operator: ParameterExpansionOperator::RemoveShortestSuffix(parts[1].to_string()),
                is_mutable: true,
            })
        } else {
            Ok(ParameterExpansion {
                variable: content.to_string(),
                operator: ParameterExpansionOperator::None,
                is_mutable: true,
            })
        }
    } else if let Some((var, op, operand)) = split_colon_operator(content) {
        Ok(colon_operator_expansion(var, op, operand))
    } else if content.contains('+')
        && !content.contains('%')
        && !content.contains('#')
        && !content.contains('/')
        && !content.contains('!')
        && !content.contains(':')
    {
        // ${var+word} — the ALTERNATE word when var is SET (bare `+`;
        // set-but-empty counts, which is strictly weaker than `:+`).
        // Without this arm the operator stayed GLUED to the name, so the
        // A1 carried `param("", "E+d")` and every backend read a variable
        // literally named `E+d`: the Perl renderer emitted `(${E+d})`,
        // which does not compile under `use strict`, and the ESTree read
        // an empty store entry. `ast_words` already distinguishes `+`
        // from `:+` via UseAlternative's `need_nonempty`, so only the
        // parser was missing.
        let parts: Vec<&str> = content.splitn(2, '+').collect();
        if parts.len() == 2 && !parts[0].is_empty() {
            Ok(ParameterExpansion {
                variable: parts[0].to_string(),
                operator: ParameterExpansionOperator::UseAlternative(parts[1].to_string(), false),
                is_mutable: true,
            })
        } else {
            Ok(ParameterExpansion {
                variable: content.to_string(),
                operator: ParameterExpansionOperator::None,
                is_mutable: true,
            })
        }
    } else if content.contains('-')
        && !content.contains('%')
        && !content.contains('#')
        && !content.contains('/')
        && !content.contains('!')
        && !content.contains(':')
    {
        // ${var-default} - use default if var is unset (not if empty)
        let parts: Vec<&str> = content.splitn(2, '-').collect();
        if parts.len() == 2 && !parts[0].is_empty() {
            Ok(ParameterExpansion {
                variable: parts[0].to_string(),
                operator: ParameterExpansionOperator::DefaultValue(parts[1].to_string()),
                is_mutable: true,
            })
        } else {
            Ok(ParameterExpansion {
                variable: content.to_string(),
                operator: ParameterExpansionOperator::None,
                is_mutable: true,
            })
        }
    } else if content.contains("=-") {
        // ${var=-default} - assign default if var is unset
        let parts: Vec<&str> = content.splitn(2, "=-").collect();
        if parts.len() == 2
            && !parts[0].is_empty()
            && !parts[0].contains('%')
            && !parts[0].contains('#')
        {
            Ok(ParameterExpansion {
                variable: parts[0].to_string(),
                operator: ParameterExpansionOperator::AssignDefault(parts[1].to_string()),
                is_mutable: true,
            })
        } else {
            Ok(ParameterExpansion {
                variable: content.to_string(),
                operator: ParameterExpansionOperator::None,
                is_mutable: true,
            })
        }
    } else if let Some(eq_pos) = content.find('=') {
        // `${var=default}` — assign the default only when var is UNSET.
        // The QUOTED path was missing this branch entirely, so the whole
        // `v=default` text became the variable NAME and the renderer
        // emitted the shell syntax verbatim (`(${v=VD})`, a Perl compile
        // error). `${var:=default}` is the colon twin, handled above.
        if eq_pos > 0 {
            let var_name = &content[..eq_pos];
            let default_val = &content[eq_pos + 1..];
            Ok(ParameterExpansion {
                variable: var_name.to_string(),
                operator: ParameterExpansionOperator::AssignDefault(default_val.to_string()),
                is_mutable: true,
            })
        } else {
            Ok(ParameterExpansion {
                variable: content.to_string(),
                operator: ParameterExpansionOperator::None,
                is_mutable: true,
            })
        }
    } else if let Some(quest_pos) = content.find('?') {
        // ${var?error} - error if var is UNSET (the `?` without a colon;
        // `:?` is handled above). Must come AFTER the -/=- branches so
        // `${var-?}` / `${var=-?}` stay default-value forms. Patterns with
        // `?` (${var%?}, ${var#?}, ${var/pat?/rep}) are handled by their
        // own branches above.
        if quest_pos > 0 {
            let var_name = &content[..quest_pos];
            let error_msg = &content[quest_pos + 1..];
            Ok(ParameterExpansion {
                variable: var_name.to_string(),
                operator: ParameterExpansionOperator::ErrorIfUnset(error_msg.to_string()),
                is_mutable: true,
            })
        } else {
            // `${?}` — the `$?` special var in braces
            Ok(ParameterExpansion {
                variable: content.to_string(),
                operator: ParameterExpansionOperator::None,
                is_mutable: true,
            })
        }
    } else {
        // Simple variable reference
        Ok(ParameterExpansion {
            variable: content.to_string(),
            operator: ParameterExpansionOperator::None,
            is_mutable: true,
        })
    }
}

fn parse_ansic_quoted_string(lexer: &mut Lexer) -> Result<Word, ParserError> {
    // Get the raw token text (e.g., "$'line1\nline2\tTabbed'")
    let raw_text = lexer.get_raw_token_text()?;

    // Extract the content between $' and ' (remove the $' prefix and ' suffix)
    if raw_text.len() < 3 || !raw_text.starts_with("$'") || !raw_text.ends_with("'") {
        return Err(ParserError::InvalidSyntax(
            "Invalid ANSI-C quoted string format".to_string(),
        ));
    }

    let content = &raw_text[2..raw_text.len() - 1]; // Remove $' and '

    // Process escape sequences
    let mut result = String::new();
    let mut chars = content.chars().peekable();

    while let Some(ch) = chars.next() {
        if ch == '\\' {
            if let Some(next_ch) = chars.next() {
                match next_ch {
                    'a' => result.push('\x07'), // Bell
                    'b' => result.push('\x08'), // Backspace
                    'f' => result.push('\x0C'), // Form feed
                    'n' => result.push('\n'),   // Newline
                    'r' => result.push('\r'),   // Carriage return
                    't' => result.push('\t'),   // Tab
                    'v' => result.push('\x0B'), // Vertical tab
                    '\\' => result.push('\\'),  // Backslash
                    '\'' => result.push('\''),  // Single quote
                    '"' => result.push('"'),    // Double quote                    '?' => result.push('?'), // Question mark
                    // bash STRIPS NUL bytes out of a `$'…'` string
                    // (documented: "NUL characters are ignored"), so
                    // `$'\0'`/`$'\x00'` are the empty string. Emitting a
                    // literal NUL flipped realpath-cmdsub's
                    // `[[ "$stdout" == *$'\x00'* ]]` guard: bash's empty
                    // pattern `**` matches everything (od branch taken),
                    // while the NUL pattern matched nothing.
                    '0' => {}
                    'x' => {
                        // Hex escape: \xHH
                        let mut hex_chars = String::new();
                        for _ in 0..2 {
                            if let Some(hex_ch) = chars.next() {
                                if hex_ch.is_ascii_hexdigit() {
                                    hex_chars.push(hex_ch);
                                } else {
                                    return Err(ParserError::InvalidSyntax(format!(
                                        "Invalid hex escape: \\x{}",
                                        hex_ch
                                    )));
                                }
                            } else {
                                return Err(ParserError::InvalidSyntax(
                                    "Incomplete hex escape".to_string(),
                                ));
                            }
                        }
                        if let Ok(byte_val) = u8::from_str_radix(&hex_chars, 16) {
                            // NUL stripped, as above
                            if byte_val != 0 {
                                result.push(byte_val as char);
                            }
                        } else {
                            return Err(ParserError::InvalidSyntax(format!(
                                "Invalid hex value: {}",
                                hex_chars
                            )));
                        }
                    }
                    'u' => {
                        // Unicode escape: \uHHHH
                        let mut hex_chars = String::new();
                        for _ in 0..4 {
                            if let Some(hex_ch) = chars.next() {
                                if hex_ch.is_ascii_hexdigit() {
                                    hex_chars.push(hex_ch);
                                } else {
                                    return Err(ParserError::InvalidSyntax(format!(
                                        "Invalid unicode escape: \\u{}",
                                        hex_ch
                                    )));
                                }
                            } else {
                                return Err(ParserError::InvalidSyntax(
                                    "Incomplete unicode escape".to_string(),
                                ));
                            }
                        }
                        if let Ok(unicode_val) = u32::from_str_radix(&hex_chars, 16) {
                            if let Some(unicode_char) = char::from_u32(unicode_val) {
                                result.push(unicode_char);
                            } else {
                                return Err(ParserError::InvalidSyntax(format!(
                                    "Invalid unicode value: {}",
                                    unicode_val
                                )));
                            }
                        } else {
                            return Err(ParserError::InvalidSyntax(format!(
                                "Invalid unicode hex value: {}",
                                hex_chars
                            )));
                        }
                    }
                    'U' => {
                        // Extended unicode escape: \UHHHHHHHH
                        let mut hex_chars = String::new();
                        for _ in 0..8 {
                            if let Some(hex_ch) = chars.next() {
                                if hex_ch.is_ascii_hexdigit() {
                                    hex_chars.push(hex_ch);
                                } else {
                                    return Err(ParserError::InvalidSyntax(format!(
                                        "Invalid extended unicode escape: \\U{}",
                                        hex_ch
                                    )));
                                }
                            } else {
                                return Err(ParserError::InvalidSyntax(
                                    "Incomplete extended unicode escape".to_string(),
                                ));
                            }
                        }
                        if let Ok(unicode_val) = u32::from_str_radix(&hex_chars, 16) {
                            if let Some(unicode_char) = char::from_u32(unicode_val) {
                                result.push(unicode_char);
                            } else {
                                return Err(ParserError::InvalidSyntax(format!(
                                    "Invalid extended unicode value: {}",
                                    unicode_val
                                )));
                            }
                        } else {
                            return Err(ParserError::InvalidSyntax(format!(
                                "Invalid extended unicode hex value: {}",
                                hex_chars
                            )));
                        }
                    }
                    _ => {
                        // Unknown escape sequence, treat as literal
                        result.push('\\');
                        result.push(next_ch);
                    }
                }
            } else {
                // Backslash at end of string, treat as literal
                result.push('\\');
            }
        } else {
            result.push(ch);
        }
    }

    Ok(Word::Literal(result, None))
}

/// Read a numeric brace-range endpoint, allowing bash's SIGNED endpoints.
///
/// bash expands `{-3..3}`, `{3..-1}` and `{+1..3}` (and drops a leading
/// `+`). The lexer emits the sign as its own token, so a range endpoint has
/// to consume `Minus`/`Plus` before the number — but ONLY when a number
/// follows: `{a,-b}` has a literal `-b`, not an endpoint.
fn read_signed_number(lexer: &mut Lexer) -> Option<String> {
    let mut negative = false;
    if matches!(lexer.peek(), Some(Token::Minus) | Some(Token::Plus)) {
        if !matches!(
            lexer.peek_n(1),
            Some(Token::Number) | Some(Token::PaddedNumber)
        ) {
            return None;
        }
        negative = matches!(lexer.peek(), Some(Token::Minus));
        lexer.next(); // consume the sign
    }
    match lexer.peek() {
        Some(Token::Number) | Some(Token::PaddedNumber) => {
            let text = lexer.get_number_text().ok()?;
            Some(if negative { format!("-{text}") } else { text })
        }
        _ => None,
    }
}

/// After a numeric START inside a brace, either consume `..END[..STEP]` into
/// the running compound or accumulate START as literal text.
///
/// `{-3..3}` reaches this through the signed arm and `{1..5}` through the
/// Number arm; both must behave identically once START is in hand.
fn number_range_or_literal(
    lexer: &mut Lexer,
    acc: &mut Option<String>,
    compound: &mut Option<Vec<crate::ast::BraceItem>>,
    start: String,
) -> Result<(), ParserError> {
    use crate::ast::{BraceItem, BraceRange};
    if !matches!(lexer.peek(), Some(Token::Range)) {
        acc.get_or_insert_with(String::new).push_str(&start);
        return Ok(());
    }
    // The accumulated text belongs to the SAME alternative as the range.
    if let Some(text) = acc.take() {
        if !text.is_empty() {
            compound
                .get_or_insert_with(Vec::new)
                .push(BraceItem::Literal(text));
        }
    }
    lexer.next(); // consume '..'
    let Some(end) = read_signed_number(lexer) else {
        return Err(ParserError::InvalidSyntax(
            "Expected number after '..' in brace range".to_string(),
        ));
    };
    let mut step = None;
    if matches!(lexer.peek(), Some(Token::Range)) {
        lexer.next(); // consume second '..'
        let Some(text) = read_signed_number(lexer) else {
            return Err(ParserError::InvalidSyntax(
                "Expected number after second '..' in brace range".to_string(),
            ));
        };
        step = Some(text);
    }
    compound
        .get_or_insert_with(Vec::new)
        .push(BraceItem::Range(BraceRange {
            start,
            end,
            step,
            format: None,
        }));
    Ok(())
}

fn parse_brace_expansion(lexer: &mut Lexer) -> Result<Word, ParserError> {
    use crate::ast::{BraceExpansion, BraceItem, BraceRange};

    // Consume the opening brace
    if !matches!(lexer.peek(), Some(Token::BraceOpen)) {
        return Err(ParserError::InvalidSyntax(
            "Expected '{' for brace expansion".to_string(),
        ));
    }
    lexer.next(); // consume '{'

    let mut items: Vec<BraceItem> = Vec::new();

    // Accumulator for consecutive literal text between commas.
    // In a brace expansion like {file.txt,file.bak}, the items between commas
    // can consist of multiple tokens (Identifier, Dot, Identifier, etc.) that
    // should be merged into a single BraceItem::Literal.
    let mut acc: Option<String> = None;

    // Track whether the current comma-separated alternative is a compound
    // (has multiple parts: text + nested brace, or nested brace + text, etc.).
    // When acc has content and we encounter a non-literal item (BraceOpen or
    // Range), the literal text and the following expansion belong to the SAME
    // alternative, so they must be grouped into a BraceItem::Compound rather
    // than flushed as separate top-level items.
    let mut compound: Option<Vec<BraceItem>> = None;

    /// Move the accumulated literal text into the running compound (creating
    /// it if needed). Called when a non-literal item follows accumulated text
    /// in the same alternative — the text becomes a Literal part of the
    /// compound instead of a standalone item.
    fn acc_to_compound(
        compound: &mut Option<Vec<BraceItem>>,
        acc: &mut Option<String>,
    ) {
        if let Some(text) = acc.take() {
            if !text.is_empty() {
                compound.get_or_insert_with(Vec::new).push(BraceItem::Literal(text));
            }
        }
    }

    /// Flush the current alternative: either a Compound (if parts were
    /// collected) or a bare Literal (if only acc text remains).
    fn flush_current(
        items: &mut Vec<BraceItem>,
        compound: &mut Option<Vec<BraceItem>>,
        acc: &mut Option<String>,
    ) {
        acc_to_compound(compound, acc);
        if let Some(parts) = compound.take() {
            if parts.len() == 1 {
                items.push(parts.into_iter().next().unwrap());
            } else {
                items.push(BraceItem::Compound(parts));
            }
        } else if let Some(text) = acc.take() {
            if !text.is_empty() {
                items.push(BraceItem::Literal(text));
            }
        }
    }

    // Parse the content inside braces
    loop {
        match lexer.peek() {
            Some(Token::BraceClose) => {
                flush_current(&mut items, &mut compound, &mut acc);
                lexer.next(); // consume '}'
                break;
            }
            Some(Token::Number) | Some(Token::Float) | Some(Token::PaddedNumber) => {
                let start = lexer.get_number_text()?;
                number_range_or_literal(lexer, &mut acc, &mut compound, start)?;
            }
            // A SIGNED endpoint starts a range: `{-3..3}` (bash expands it).
            // The guard keeps a literal `-`/`+` in an alternative (`{a,-b}`)
            // out of this arm.
            Some(Token::Minus) | Some(Token::Plus)
                if matches!(
                    lexer.peek_n(1),
                    Some(Token::Number) | Some(Token::PaddedNumber)
                ) =>
            {
                let start = read_signed_number(lexer).expect("guard checked the number");
                number_range_or_literal(lexer, &mut acc, &mut compound, start)?;
            }
            Some(Token::Identifier) => {
                let text = lexer.get_identifier_text()?;

                // Check if this is a range (look for ..)
                if matches!(lexer.peek(), Some(Token::Range)) {
                    acc_to_compound(&mut compound, &mut acc);
                    lexer.next(); // consume '..'

                    if let Some(Token::Identifier) = lexer.peek() {
                        let end = lexer.get_identifier_text()?;

                        // Check if there's a step value (another ..)
                        if matches!(lexer.peek(), Some(Token::Range)) {
                            lexer.next(); // consume second '..'

                            if let Some(Token::Number) | Some(Token::PaddedNumber) = lexer.peek() {
                                let step = lexer.get_number_text()?;
                                compound.get_or_insert_with(Vec::new).push(BraceItem::Range(BraceRange {
                                    start: text,
                                    end,
                                    step: Some(step),
                                    format: None,
                                }));
                                continue;
                            } else {
                                return Err(ParserError::InvalidSyntax(
                                    "Expected number after second '..' in identifier brace range"
                                        .to_string(),
                                ));
                            }
                        } else {
                            compound.get_or_insert_with(Vec::new).push(BraceItem::Range(BraceRange {
                                start: text,
                                end,
                                step: None,
                                format: None,
                            }));
                            continue;
                        }
                    } else {
                        return Err(ParserError::InvalidSyntax(
                            "Expected identifier after '..' in brace range".to_string(),
                        ));
                    }
                } else {
                    // Literal identifier — accumulate into current text
                    acc.get_or_insert_with(String::new).push_str(&text);
                }
            }
            Some(Token::BraceOpen) => {
                // A nested brace following accumulated text (or another
                // expansion) in the same alternative must be part of a
                // Compound, not a separate top-level item.
                acc_to_compound(&mut compound, &mut acc);
                let nested = parse_brace_expansion(lexer)?;
                if let Word::BraceExpansion(be, _) = nested {
                    compound.get_or_insert_with(Vec::new).push(BraceItem::Nested(Box::new(be)));
                } else {
                    return Err(ParserError::InvalidSyntax(
                        "Expected brace expansion from nested brace".to_string(),
                    ));
                }
            }
            Some(Token::Comma) => {
                // Comma terminates the current alternative (compound or literal).
                flush_current(&mut items, &mut compound, &mut acc);
                lexer.next(); // consume ','
            }
            Some(
                Token::Slash
                | Token::Dot
                | Token::Colon
                | Token::Minus
                | Token::Plus
                | Token::Star
                | Token::At
                | Token::Bang
                | Token::Percent
                | Token::Caret
                | Token::Tilde
                | Token::Escape
                | Token::EscapedDoubleQuote
                | Token::EscapedSingleQuote
                | Token::HexNumber
                | Token::Semicolon
                | Token::NonZero
                | Token::Size
                | Token::File
                | Token::Directory
                | Token::Readable
                | Token::PipeFile
                | Token::TestBracket
                | Token::TestBracketClose,
            ) => {
                let text = lexer.get_current_text().unwrap_or_default();
                lexer.next();
                // Accumulate into current text instead of creating a separate item
                acc.get_or_insert_with(String::new).push_str(&text);
            }
            None => {
                flush_current(&mut items, &mut compound, &mut acc);
                break;
            }
            _ => {
                // Instead of erroring, treat unexpected tokens as literal text.
                if let Some(text) = lexer.get_current_text() {
                    acc.get_or_insert_with(String::new).push_str(&text);
                    lexer.next();
                } else {
                    flush_current(&mut items, &mut compound, &mut acc);
                    break;
                }
            }
        }
    }

    // Flush any remaining accumulated text / compound
    flush_current(&mut items, &mut compound, &mut acc);

    // bash: a RANGE is only expanded when it is the ENTIRE brace content
    // (`{1..5}` → 1..5). A brace with a top-level comma (`{1..3,7..9}`)
    // expands as ALTERNATION OF LITERALS — each part stays the literal
    // text `1..3` / `7..9` (bash prints "1..3 7..9", never 1 2 3 7 8 9).
    if items.len() > 1 {
        items = items
            .into_iter()
            .map(|it| match it {
                BraceItem::Range(r) => {
                    let mut text = format!("{}..{}", r.start, r.end);
                    if let Some(st) = r.step {
                        text.push_str(&format!("..{st}"));
                    }
                    BraceItem::Literal(text)
                }
                other => other,
            })
            .collect();
    }

    Ok(Word::BraceExpansion(
        BraceExpansion {
            prefix: None,
            items,
            suffix: None,
        },
        None,
    ))
}

fn parse_arithmetic_expression(lexer: &mut Lexer) -> Result<Word, ParserError> {
    // Parse arithmetic expressions like $((i + 1))
    // First, consume the opening $(( or $(
    match lexer.peek() {
        Some(Token::Arithmetic) | Some(Token::ArithmeticEval) => {
            lexer.next(); // consume $(( or $(
        }
        _ => {
            return Err(ParserError::InvalidSyntax(
                "Expected arithmetic expression start".to_string(),
            ));
        }
    }

    // Capture the content until we find the closing ))
    // Track actual parenthesis depth: $(( or (( contributes 2 opening parens,
    // and each ArithmeticEvalClose ("))") contributes 2 closing parens.
    // Regular ParenOpen/ParenClose tokens adjust depth by 1.
    let mut expression_parts = Vec::new();
    let mut paren_depth = 2; // $(( or (( contributes 2 opening parens

    loop {
        match lexer.peek() {
            Some(Token::ArithmeticEvalClose) => {
                // This is the closing )) for $((...)) or ((...))
                // ArithmeticEvalClose represents TWO closing parens.
                // Only push `)` that close inner (expression) parens,
                // not those that close the outer $(( or (( marker.
                // Inner parens keep depth >= 2 (the 2 from $((/(()).
                lexer.next();
                let inner_count = std::cmp::max(0, paren_depth - 2);
                paren_depth -= 2;
                for _ in 0..inner_count {
                    expression_parts.push(")".to_string());
                }
                if paren_depth <= 0 {
                    break;
                }
            }
            Some(Token::ParenOpen) => {
                // Regular opening parenthesis inside the expression
                if let Some(text) = lexer.get_current_text() {
                    expression_parts.push(text);
                }
                lexer.next();
                paren_depth += 1;
            }
            Some(Token::ParenClose) => {
                // Regular closing parenthesis inside the expression
                paren_depth -= 1;
                // Only push `)` if it closes an inner (expression) paren,
                // not if it closes the outer $(( or (( marker.
                // Inner parens keep depth >= 2 (the 2 from $((/本身就是 outer).
                if paren_depth >= 2 {
                    if let Some(text) = lexer.get_current_text() {
                        expression_parts.push(text);
                    }
                }
                lexer.next();
                if paren_depth <= 0 {
                    break;
                }
            }
            Some(Token::Arithmetic) | Some(Token::ArithmeticEval) => {
                // This is another opening $((...)) or nested ((...))
                lexer.next();
                paren_depth += 2;
                expression_parts.push("$((".to_string());
            }
            Some(Token::Identifier) => {
                expression_parts.push(lexer.get_identifier_text()?);
            }
            Some(Token::Number) => {
                expression_parts.push(lexer.get_number_text()?);
            }
            Some(Token::Plus) => {
                expression_parts.push("+".to_string());
                lexer.next();
            }
            Some(Token::Minus) => {
                expression_parts.push("-".to_string());
                lexer.next();
            }
            Some(Token::Star) => {
                expression_parts.push("*".to_string());
                lexer.next();
            }
            Some(Token::Percent) => {
                expression_parts.push("%".to_string());
                lexer.next();
            }
            Some(Token::Slash) => {
                expression_parts.push("/".to_string());
                lexer.next();
            }
            Some(Token::Space) | Some(Token::Tab) => {
                expression_parts.push(" ".to_string());
                lexer.next();
            }
            Some(Token::DollarParen) => {
                // Nested $(...) command substitution inside arithmetic
                paren_depth += 1;
                if let Some(text) = lexer.get_current_text() {
                    expression_parts.push(text);
                }
                lexer.next();
            }
            Some(Token::Dollar) => {
                // Handle variable references like $i, $1, $2, etc.
                lexer.next();
                match lexer.peek() {
                    Some(Token::Identifier) => {
                        let var_name = lexer.get_identifier_text()?;
                        expression_parts.push(format!("${}", var_name));
                    }
                    Some(Token::Number) => {
                        let num = lexer.get_number_text()?;
                        expression_parts.push(format!("${}", num));
                    }
                    _ => {
                        // For special $ vars ($?, $$, $!, $-, $#, $@, $*)
                        // these are already separate tokens (DollarQuestion,
                        // DollarDollar, etc.) and fall through to the catch-all
                        // below. But if we see a bare $ followed by something
                        // unexpected, report an error.
                        return Err(ParserError::InvalidSyntax(
                            "Expected identifier after $ in arithmetic expression".to_string(),
                        ));
                    }
                }
            }
            None => {
                return Err(ParserError::InvalidSyntax(
                    "Unexpected end of input in arithmetic expression".to_string(),
                ));
            }
            Some(Token::Comment) => {
                // A `#` inside an arithmetic expression is the base-notation operator
                // (e.g. 10#$x), not a comment start.  The logos lexer, however, tokenises
                // `#...` as a Comment.  Use scan_arithmetic_comment to extract the content
                // before the closing `))` and inject the `))` and any following text
                // (e.g. `; then`) as new tokens.  The normal ArithmeticEvalClose case
                // below will handle the `))`.
                let captured = lexer.scan_arithmetic_comment();
                expression_parts.push(captured);
            }
            _ => {
                // For any other token, just consume it and add its text
                if let Some(text) = lexer.get_current_text() {
                    expression_parts.push(text);
                    lexer.next();
                } else {
                    break;
                }
            }
        }
    }

    let expression = expression_parts.join("");

    // Return as an Arithmetic Word variant
    Ok(Word::Arithmetic(
        ArithmeticExpression {
            expression,
            tokens: Vec::new(), // We don't need to store individual tokens for now
        },
        None,
    ))
}

fn parse_arithmetic_bracket(lexer: &mut Lexer) -> Result<Word, ParserError> {
    // Parse $[...] arithmetic expressions (deprecated but supported in bash)
    // Consume the opening $[
    lexer.next(); // consume $[

    let mut expression_parts = Vec::new();
    let mut bracket_depth = 1; // we just consumed $[

    loop {
        match lexer.peek() {
            Some(Token::TestBracket) => {
                // Opening [ inside expression (nested array subscript?)
                bracket_depth += 1;
                expression_parts.push("[".to_string());
                lexer.next();
            }
            Some(Token::TestBracketClose) => {
                lexer.next();
                bracket_depth -= 1;
                if bracket_depth <= 0 {
                    break;
                }
                expression_parts.push("]".to_string());
            }
            Some(Token::DollarBrace) => {
                // ${...} variable expansion inside arithmetic
                if let Some(text) = lexer.get_current_text() {
                    expression_parts.push(text);
                }
                lexer.next();
                // Parse until the matching }
                loop {
                    match lexer.peek() {
                        Some(Token::BraceClose) => {
                            expression_parts.push("}".to_string());
                            lexer.next();
                            break;
                        }
                        Some(_) => {
                            if let Some(text) = lexer.get_current_text() {
                                expression_parts.push(text);
                            }
                            lexer.next();
                        }
                        None => {
                            return Err(ParserError::InvalidSyntax(
                                "Unclosed ${} inside arithmetic bracket".to_string(),
                            ));
                        }
                    }
                }
            }
            None => {
                return Err(ParserError::InvalidSyntax(
                    "Unexpected end of input in arithmetic bracket expression".to_string(),
                ));
            }
            _ => {
                // Any other token: consume and add its text
                if let Some(text) = lexer.get_current_text() {
                    expression_parts.push(text);
                }
                lexer.next();
            }
        }
    }

    let expression = expression_parts.join("");

    Ok(Word::Arithmetic(
        ArithmeticExpression {
            expression,
            tokens: Vec::new(),
        },
        None,
    ))
}

fn parse_braced_variable_name(lexer: &mut Lexer) -> Result<String, ParserError> {
    // Parse the content inside ${...} until we find the closing }
    let mut content = String::new();
    let mut brace_depth = 1; // We're already inside one level of braces

    while brace_depth > 0 {
        if let Some((start, end)) = lexer.get_span() {
            let token = lexer.peek();

            match token {
                Some(Token::BraceOpen) => {
                    brace_depth += 1;
                    let text = lexer.get_text(start, end);
                    content.push_str(&text);
                    lexer.next();
                }
                Some(
                    Token::DollarBrace
                    | Token::DollarBraceHash
                    | Token::DollarBraceBang
                    | Token::DollarBraceStar
                    | Token::DollarBraceAt
                    | Token::DollarBraceHashStar
                    | Token::DollarBraceHashAt
                    | Token::DollarBraceBangStar
                    | Token::DollarBraceBangAt,
                ) => {
                    // Nested ${...} — increment depth so the matching } doesn't
                    // close our outer brace prematurely.
                    brace_depth += 1;
                    let text = lexer.get_text(start, end);
                    content.push_str(&text);
                    lexer.next();
                }
                Some(Token::BraceClose) => {
                    brace_depth -= 1;
                    if brace_depth == 0 {
                        // Don't consume the closing } yet, let the caller handle it
                        break;
                    } else {
                        let text = lexer.get_text(start, end);
                        content.push_str(&text);
                        lexer.next();
                    }
                }
                Some(Token::Comment) => {
                    // A `#` inside ${...} is a parameter expansion operator (${var#pattern},
                    // ${var##pattern}), not a comment start.  The logos lexer, however,
                    // tokenises `#...` as a Comment.
                    //
                    // Use the lexer's handle_comment_with_brace which finds the first `}`
                    // inside the comment text, returns everything before it, and re-lexes
                    // any text after `}` so that subsequent tokens (e.g. `in`) are not lost.
                    let text = lexer.get_text(start, end);
                    if text.contains('}') {
                        let before = lexer.handle_comment_with_brace(brace_depth)?;
                        content.push_str(&before);
                        brace_depth -= 1;
                        if brace_depth == 0 {
                            break;
                        }
                        // handle_comment_with_brace removed the Comment token and injected
                        // re-lexed tokens.  Do NOT call lexer.next() — current already
                        // points at the first injected token.
                    } else {
                        // No `}` means this # is just part of a variable name or pattern
                        // (e.g. ${#var} for length).  Consume the comment as literal text.
                        content.push_str(&text);
                        lexer.next();
                    }
                }
                _ => {
                    let text = lexer.get_text(start, end);
                    content.push_str(&text);
                    lexer.next();
                }
            }
        } else {
            break;
        }
    }

    Ok(content)
}

fn parse_parameter_expansion(_lexer: &mut Lexer) -> Result<Word, ParserError> {
    // TODO: Implement parameter expansion parsing
    Err(ParserError::InvalidSyntax(
        "Parameter expansion not yet implemented".to_string(),
    ))
}

fn parse_array_slicing(_lexer: &mut Lexer, _array_name: String) -> Result<Word, ParserError> {
    // TODO: Implement array slicing parsing
    Err(ParserError::InvalidSyntax(
        "Array slicing not yet implemented".to_string(),
    ))
}

fn parse_backtick_command_substitution(lexer: &mut Lexer) -> Result<Word, ParserError> {
    // Parse backtick command substitution
    let backtick_text = lexer.get_raw_token_text()?;
    // Remove the surrounding backticks
    let command_text = &backtick_text[1..backtick_text.len() - 1];

    // Check if the command contains command substitutions (like $(pwd)), pipelines (like |), or logical operators (like && or ||)
    if command_text.contains("$(")
        || command_text.contains("|")
        || command_text.contains("&&")
        || command_text.contains("||")
    {
        // Use the full parser for commands with command substitutions, pipelines, or logical operators
        let sub_lexer = Lexer::new(command_text);
        let mut sub_parser = Parser::new_with_lexer(sub_lexer);
        match sub_parser.parse() {
            Ok(commands) => {
                if commands.len() == 1 {
                    Ok(Word::CommandSubstitution(
                        Box::new(commands[0].clone()),
                        None,
                    ))
                } else if commands.is_empty() {
                    // If no commands parsed, treat as a simple command with the text as argument
                    let placeholder_cmd = Command::Simple(SimpleCommand {
                        name: Word::Literal("echo".to_string(), None),
                        args: vec![Word::Literal(command_text.to_string(), None)],
                        redirects: Vec::new(),
                        env_vars: BTreeMap::new(),
                        stdout_used: true,
                        stderr_used: true,
                    });
                    Ok(Word::CommandSubstitution(Box::new(placeholder_cmd), None))
                } else {
                    // If multiple commands, use the first one
                    Ok(Word::CommandSubstitution(
                        Box::new(commands[0].clone()),
                        None,
                    ))
                }
            }
            Err(_) => {
                // Fall back to using the simple command parser
                match crate::parser::commands::parse_pipeline_from_text(command_text) {
                    Ok(command) => Ok(Word::CommandSubstitution(Box::new(command), None)),
                    Err(_) => {
                        // Fall back to treating it as a literal
                        Ok(Word::Literal(format!("`{}`", command_text), None))
                    }
                }
            }
        }
    } else {
        // Use the simple command parser for commands without command substitutions
        match crate::parser::commands::parse_pipeline_from_text(command_text) {
            Ok(command) => Ok(Word::CommandSubstitution(Box::new(command), None)),
            Err(_) => {
                // Fall back to treating it as a literal
                Ok(Word::Literal(format!("`{}`", command_text), None))
            }
        }
    }
}

// Helper function to parse a simple command from text
fn parse_simple_command_from_text(text: &str) -> Result<Command, ParserError> {
    use crate::lexer::{Lexer, Token};

    // Create a lexer for the command text
    let mut lexer = Lexer::new(text);
    let mut args = Vec::new();
    let mut redirects = Vec::new();
    let mut current_arg = String::new();
    let mut in_quotes = false;
    let mut quote_char = '\0';

    // Process tokens and group them into arguments or redirections
    while let Some(token) = lexer.peek() {
        match token {
            Token::Space => {
                lexer.next(); // consume the space
                if in_quotes {
                    current_arg.push(' ');
                } else if !current_arg.is_empty() {
                    args.push(current_arg.clone());
                    current_arg.clear();
                }
            }
            Token::Comment => break, // Stop at comments
            Token::RedirectIn
            | Token::RedirectOut
            | Token::RedirectAppend
            | Token::RedirectInErr
            | Token::RedirectOutErr
            | Token::RedirectInOut
            | Token::Heredoc
            | Token::HeredocTabs
            | Token::HereString => {
                // This is a redirection operator
                // First, add any current argument
                if !current_arg.is_empty() {
                    args.push(current_arg.clone());
                    current_arg.clear();
                }

                // Parse the redirection (don't consume the token here, let parse_redirect handle it)
                let redirect = parse_redirect(&mut lexer)?;
                redirects.push(redirect);
            }
            Token::Number => {
                // Check if this is a file descriptor redirection (number followed by redirect operator)
                if let Some(next_token) = lexer.peek_n(1) {
                    match next_token {
                        Token::RedirectIn
                        | Token::RedirectOut
                        | Token::RedirectAppend
                        | Token::RedirectInErr
                        | Token::RedirectOutErr
                        | Token::RedirectInOut
                        | Token::Heredoc
                        | Token::HeredocTabs
                        | Token::HereString => {
                            // This is a file descriptor redirection
                            // First, add any current argument
                            if !current_arg.is_empty() {
                                args.push(current_arg.clone());
                                current_arg.clear();
                            }

                            // Parse the redirection (don't consume the number token here, let parse_redirect handle it)
                            let redirect = parse_redirect(&mut lexer)?;
                            redirects.push(redirect);
                        }
                        _ => {
                            // This is just a regular number argument
                            lexer.next(); // consume the number
                            if let Some((_, start, end)) = lexer.tokens.get(lexer.current - 1) {
                                let token_text = &text[*start..*end];
                                current_arg.push_str(token_text);
                            }
                        }
                    }
                } else {
                    // No next token, treat as regular number argument
                    lexer.next(); // consume the number
                    if let Some((_, start, end)) = lexer.tokens.get(lexer.current - 1) {
                        let token_text = &text[*start..*end];
                        current_arg.push_str(token_text);
                    }
                }
            }
            Token::Identifier => {
                // Handle identifier as literal
                lexer.next();
                if let Some((_, start, end)) = lexer.tokens.get(lexer.current - 1) {
                    let token_text = &text[*start..*end];
                    current_arg.push_str(token_text);
                }
            }
            Token::Plus => {
                // Handle plus character as literal
                lexer.next();
                if let Some((_, start, end)) = lexer.tokens.get(lexer.current - 1) {
                    let token_text = &text[*start..*end];
                    current_arg.push_str(token_text);
                }
            }
            Token::Minus => {
                // Handle minus character as literal
                lexer.next();
                if let Some((_, start, end)) = lexer.tokens.get(lexer.current - 1) {
                    let token_text = &text[*start..*end];
                    current_arg.push_str(token_text);
                }
            }
            Token::Percent => {
                // Handle percent character as literal
                lexer.next();
                if let Some((_, start, end)) = lexer.tokens.get(lexer.current - 1) {
                    let token_text = &text[*start..*end];
                    current_arg.push_str(token_text);
                }
            }
            Token::DollarParen => {
                // Handle $(...) command substitution
                let command_text = lexer.capture_parenthetical_text()?;
                // For now, just add as literal - this is a limitation of parse_simple_command_from_text
                // The proper fix would require changing the return type to handle command substitutions
                args.push(format!("$({})", command_text));
            }
            _ => {
                // Consume the token
                lexer.next();
                // Get the token text from the current position
                if let Some((_, start, end)) = lexer.tokens.get(lexer.current - 1) {
                    let token_text = &text[*start..*end];

                    // Handle quoted strings
                    if (token_text.starts_with('"') || token_text.starts_with('\'')) && !in_quotes {
                        quote_char = token_text.chars().next().unwrap();
                        if token_text.ends_with(quote_char) && token_text.len() > 1 {
                            // Complete quoted string in one token
                            current_arg.push_str(&token_text[1..token_text.len() - 1]);
                        } else {
                            // Start of quoted string
                            in_quotes = true;
                            current_arg.push_str(&token_text[1..]);
                        }
                    } else if in_quotes && token_text.ends_with(quote_char) {
                        // End of quoted string
                        current_arg.push_str(&token_text[..token_text.len() - 1]);
                        in_quotes = false;
                    } else {
                        // Regular token - add to current argument
                        current_arg.push_str(token_text);
                    }
                }
            }
        }
    }

    // Add the last argument if it exists
    if !current_arg.is_empty() {
        args.push(current_arg);
    }

    if args.is_empty() {
        return Err(ParserError::InvalidSyntax(
            "Empty command in backticks".to_string(),
        ));
    }

    // First argument is the command name
    let name = Word::Literal(args[0].clone(), None);

    // Remaining arguments
    let mut word_args = Vec::new();
    for arg in &args[1..] {
        word_args.push(Word::Literal(arg.clone(), None));
    }

    let cmd = Command::Simple(SimpleCommand {
        name,
        args: word_args,
        redirects,
        env_vars: BTreeMap::new(),
        stdout_used: true,
        stderr_used: true,
    });

    Ok(cmd)
}


#[cfg(test)]
mod backslash_operand_tests {
    use super::*;
    use crate::ast::{ParameterExpansionOperator as Op, StringPart};

    fn params(body: &str) -> crate::ast::ParameterExpansion {
        parse_parameter_expansion_content(body).expect("parses")
    }

    /// THE reason the raw contract has to keep the source's backslashes: bash
    /// removes exactly one level from a pattern/replacement, so these four
    /// sources are FOUR different expansions. Before the double-quote pre-pass
    /// stopped collapsing `\\`, all of them reached the operand as the same
    /// `\c`, and no renderer could be right for more than one.
    #[test]
    fn a_pattern_operand_keeps_the_sources_backslash_count() {
        for (body, want_pat, want_rep) in [
            (r"v/Q/\c", "Q", r"\c"),
            (r"v/Q/\\c", "Q", r"\\c"),
            (r"v/Q/\\\c", "Q", r"\\\c"),
            (r"v/Q/\\\\c", "Q", r"\\\\c"),
            (r"v/\Q/Z", r"\Q", "Z"),
            (r"v/\\Q/Z", r"\\Q", "Z"),
            (r"v/Q/\$c", "Q", r"\$c"),
            (r"v/Q/\\$c", "Q", r"\\$c"),
        ] {
            match params(body).operator {
                Op::SubstituteFirst(p, r) => {
                    assert_eq!(p, want_pat, "pattern of {body}");
                    assert_eq!(r, want_rep, "replacement of {body}");
                }
                other => panic!("{body}: expected a / substitution, got {other:?}"),
            }
        }
        // The prefix/suffix operators take the same treatment.
        match params(r"v#\Q").operator {
            Op::RemoveShortestPrefix(p) => assert_eq!(p, r"\Q"),
            other => panic!("expected a # removal, got {other:?}"),
        }
        match params(r"v##*[/\\]").operator {
            Op::RemoveLongestPrefix(p) => assert_eq!(p, r"*[/\\]"),
            other => panic!("expected a ## removal, got {other:?}"),
        }
    }

    /// A `:-`-family VALUE is an ordinary word, so it follows the quoting
    /// context: inside double quotes `\c` keeps its backslash, in a bare word
    /// it loses it (measured against bash, both directions).
    #[test]
    fn a_default_value_follows_the_quoting_context() {
        let dqs = |body: &str| match params(body).operator {
            Op::DefaultValueNonEmpty(v) => v,
            other => panic!("expected a :- default, got {other:?}"),
        };
        assert_eq!(dqs(r"u:-\c"), r"\c", "double-quoted `\\c` keeps it");
        assert_eq!(dqs(r"u:-\\c"), r"\c", "double-quoted `\\\\c` collapses");
        assert_eq!(dqs(r"u:-\\\c"), r"\\c");
        assert_eq!(dqs(r"u:-\$c"), r"\$c", "the escape survives for `$`");
        assert_eq!(dqs(r"u:-\ "), r"\ ");
        assert_eq!(dqs(r"u:-\ "), r"\ ");

        let bare = |s: &str| match parse_variable_expansion(&mut Lexer::new(s))
            .expect("parses")
        {
            crate::ast::Word::ParameterExpansion(pe, _) => match pe.operator {
                Op::DefaultValueNonEmpty(v) => v,
                other => panic!("expected a :- default, got {other:?}"),
            },
            other => panic!("expected a parameter expansion, got {other:?}"),
        };
        assert_eq!(bare(r"${u:-\c}"), "c", "unquoted `\\c` loses it");
        assert_eq!(bare(r"${u:-\\c}"), r"\c", "unquoted `\\\\c` collapses");
        assert_eq!(bare(r"${u:-\\\c}"), r"\c");
    }

    /// `"a\\$b"` is a literal backslash followed by the expansion of `$b`
    /// (bash prints `a\` when `b` is unset). The pre-pass used to collapse
    /// `\\` first, so the scanner then read the leftover `\$` as an escaped
    /// dollar and printed the literal `a$b`.
    #[test]
    fn a_doubled_backslash_does_not_escape_the_dollar_after_it() {
        let parts = scan_interpolation_parts(&unescape_interpolation_content(r"a\\$b")).unwrap();
        assert_eq!(
            parts,
            vec![
                StringPart::Literal(r"a\".to_string()),
                StringPart::Variable("b".to_string()),
            ]
        );
    }

    /// `"a\\`echo hi\\`b"` is a literal backslash followed by a command
    /// substitution (bash prints `a\` + the substitution's output + `b`). The
    /// old collapsed form `\\`` meant "escaped backtick substitution" and was
    /// read as one, so the backslash vanished into a cmdsub delimiter.
    #[test]
    fn a_doubled_backslash_before_a_backtick_is_a_literal_backslash() {
        let content = unescape_interpolation_content(r"a\\`echo hi\\`b");
        let parts = scan_interpolation_parts(&content).unwrap();
        assert_eq!(parts.len(), 3, "literal, substitution, literal: {parts:?}");
        assert_eq!(parts[0], StringPart::Literal(r"a\".to_string()));
        assert!(matches!(parts[1], StringPart::CommandSubstitution(_)));
        assert_eq!(parts[2], StringPart::Literal("b".to_string()));
    }

    /// A raw `"` inside `${...}` of a double-quoted string is a quote
    /// TOGGLE that spans the expansion: balanced → the toggled quotes are
    /// removed (`"${u:-"x"}"` is ONE word with net operand `x`, bash
    /// prints `x`), unbalanced → bash exits 2 (`"${v/Q/"}"`), and `\"`
    /// is the escaped, valid form kept whole. All three used to collapse
    /// to one operand, so the raw shIR could not tell a working shell
    /// from a broken one.
    #[test]
    fn a_raw_dquote_toggles_or_errors_never_collides() {
        // balanced: the toggled quotes are removed
        assert_eq!(strip_toggle_dquotes(r#"u:-"x""#).unwrap(), "u:-x");
        // unbalanced: bash's exit 2 is a parse error, not an operand
        assert!(strip_toggle_dquotes(r#"v/Q/""#).is_err());
        assert!(strip_toggle_dquotes(r#"v/Q/a"b"#).is_err());
        // the escaped form is kept whole (the operand's escape count is
        // the raw-shIR contract)
        assert_eq!(strip_toggle_dquotes(r#"v/Q/\""#).unwrap(), r#"v/Q/\""#);
        assert_eq!(strip_toggle_dquotes(r#"v/Q/a\"b"#).unwrap(), r#"v/Q/a\"b"#);
        // `\\` is an escaped backslash, so the `"` after it is RAW
        assert!(strip_toggle_dquotes(r#"v/Q/a\\""#).is_err());

        // scan level: the balanced toggle parses to the NET operand
        let parts =
            scan_interpolation_parts(&unescape_interpolation_content(r#"${u:-"x"}"#)).unwrap();
        assert_eq!(parts.len(), 1, "{parts:?}");
        match &parts[0] {
            StringPart::ParameterExpansion(pe) => match &pe.operator {
                Op::DefaultValueNonEmpty(v) => assert_eq!(v, "x"),
                other => panic!("expected a :- default, got {other:?}"),
            },
            other => panic!("expected a parameter expansion, got {other:?}"),
        }
        // the unbalanced one is the parse error bash has
        assert!(scan_interpolation_parts(&unescape_interpolation_content(r#"${v/Q/"}"#)).is_err());
        // the escaped quote keeps its escape and is NOT an error
        let parts =
            scan_interpolation_parts(&unescape_interpolation_content(r#"${v/Q/\"}"#)).unwrap();
        match &parts[0] {
            StringPart::ParameterExpansion(pe) => match &pe.operator {
                Op::SubstituteFirst(_, r) => assert_eq!(r, r#"\""#),
                other => panic!("expected a / substitution, got {other:?}"),
            },
            other => panic!("expected a parameter expansion, got {other:?}"),
        }
    }
}

/// Regression pins for the two colon-operator information losses filed as
/// `zig-20261021-param-lowering-gaps`.
#[cfg(test)]
mod colon_operator_tests {
    use super::*;
    use crate::ast::ParameterExpansionOperator as Op;

    fn params(body: &str) -> ParameterExpansion {
        parse_parameter_expansion_content(body).expect("parses")
    }

    /// `${x:+y}` is the ALTERNATE-VALUE operator: y only when x is SET and
    /// NON-EMPTY. It used to parse as `DefaultValue` (`:-`), so the A1
    /// could not distinguish it from `${x:-y}` and every backend printed
    /// the fallback for an empty-but-set x.
    #[test]
    fn colon_plus_is_use_alternative_not_default() {
        match params("x:+y").operator {
            Op::UseAlternative(v, need_nonempty) => {
                assert_eq!(v, "y");
                assert!(need_nonempty, "`:+` requires the non-empty test");
            }
            other => panic!("expected UseAlternative, got {other:?}"),
        }
        // `:-` is the NON-EMPTY twin of the bare `-` (DefaultValue): a
        // set-but-empty x takes the default, so the two stay distinct.
        match params("x:-y").operator {
            Op::DefaultValueNonEmpty(v) => assert_eq!(v, "y"),
            other => panic!("expected DefaultValueNonEmpty, got {other:?}"),
        }
    }

    /// The four pattern-trim forms are found by parsing the NAME, so a
    /// `:`, `[`, `]`, `!`, `*` or POSIX class inside the PATTERN is pattern
    /// text. The colon-slice heuristic used to fire first and split
    /// `${v##*[![:space:]]}` into `v##*[![` + `space` + `]]`, i.e. a
    /// `${v:offset:length}` slice of a variable that does not exist.
    #[test]
    fn trim_patterns_keep_colons_brackets_and_classes() {
        for (body, name, op, pat) in [
            ("v##*[![:space:]]", "v", "##", "*[![:space:]]"),
            ("v%%[[:space:]]*", "v", "%%", "[[:space:]]*"),
            ("v#*[!space]", "v", "#", "*[!space]"),
            ("v%[[:space:]]*", "v", "%", "[[:space:]]*"),
            ("s%%:*", "s", "%%", ":*"),
            ("s##*:", "s", "##", "*:"),
            ("s#*:", "s", "#", "*:"),
            ("s%:*", "s", "%", ":*"),
            ("w##*.", "w", "##", "*."),
            ("w%%.*", "w", "%%", ".*"),
        ] {
            let pe = params(body);
            assert_eq!(pe.variable, name, "${body}: wrong name");
            let got = match pe.operator {
                Op::RemoveLongestPrefix(p) => ("##", p),
                Op::RemoveShortestPrefix(p) => ("#", p),
                Op::RemoveLongestSuffix(p) => ("%%", p),
                Op::RemoveShortestSuffix(p) => ("%", p),
                other => panic!("${{{body}}}: expected a trim, got {other:?}"),
            };
            assert_eq!(got, (op, pat.to_string()), "${{{body}}}");
        }
        // The dedicated path idioms keep their ops ...
        match params("v##*/").operator {
            Op::Basename => {}
            other => panic!("expected Basename, got {other:?}"),
        }
        match params("v%/*").operator {
            Op::Dirname => {}
            other => panic!("expected Dirname, got {other:?}"),
        }
        // ... and the slice / value forms are untouched by the trim rule.
        match params("v:1:2").operator {
            Op::ArraySlice(off, len) => {
                assert_eq!(off, "1");
                assert_eq!(len.as_deref(), Some("2"));
            }
            other => panic!("expected a slice, got {other:?}"),
        }
        match params("v:1").operator {
            Op::ArraySlice(off, len) => {
                assert_eq!(off, "1");
                assert_eq!(len, None);
            }
            other => panic!("expected a slice, got {other:?}"),
        }
        match params("v:-d").operator {
            Op::DefaultValueNonEmpty(d) => assert_eq!(d, "d"),
            other => panic!("expected DefaultValueNonEmpty, got {other:?}"),
        }
        match params("v:+a").operator {
            Op::UseAlternative(w, true) => assert_eq!(w, "a"),
            other => panic!("expected `:+`, got {other:?}"),
        }
        // `${#v}` is a length, not a trim of a variable called `#`.
        assert_eq!(params("#v").variable, "#v");
    }

    /// Only the FIRST colon can introduce a `:` operator. In `${s:1:-1}`
    /// the first colon starts a SLICE and the `-1` is the LENGTH; splitting
    /// on the `:-` substring produced variable "s:1" with default "1" and
    /// discarded the sign.
    #[test]
    fn negative_slice_length_is_not_a_colon_dash_operator() {
        match params("s:1:-1").operator {
            Op::ArraySlice(off, len) => {
                assert_eq!(off, "1");
                assert_eq!(len.as_deref(), Some("-1"));
            }
            other => panic!("expected an ArraySlice, got {other:?}"),
        }
        // `${x::-2}` (empty offset) stays the working slice form.
        match params("x::-2").operator {
            Op::ArraySlice(off, len) => {
                assert_eq!(off, "0");
                assert_eq!(len.as_deref(), Some("-2"));
            }
            other => panic!("expected an ArraySlice, got {other:?}"),
        }
        // A genuine `:-` whose default contains a colon still splits at the
        // FIRST colon only.
        match params("x:-a:b").operator {
            Op::DefaultValueNonEmpty(v) => assert_eq!(v, "a:b"),
            other => panic!("expected DefaultValueNonEmpty, got {other:?}"),
        }
    }

    /// `${x+w}` — the bare `+` operator was never split out of the name, so
    /// the A1 carried `param("", "E+d")` and every backend read a variable
    /// literally named `E+d` (the Perl renderer emitted `(${E+d})`, which
    /// does not compile under `use strict`). It is UseAlternative with the
    /// SET test — `need_nonempty == false`, unlike `:+`.
    #[test]
    fn bare_plus_is_the_set_test_not_a_name_suffix() {
        let pe = params("E+d");
        assert_eq!(pe.variable, "E", "the operator must not stay in the name");
        match pe.operator {
            Op::UseAlternative(w, need_nonempty) => {
                assert_eq!(w, "d");
                assert!(
                    !need_nonempty,
                    "bare `+` accepts set-but-empty, so no non-empty test"
                );
            }
            other => panic!("expected UseAlternative, got {other:?}"),
        }
        // An EMPTY alternate word is still the operator (`${v+}`).
        match params("v+").operator {
            Op::UseAlternative(w, false) => assert_eq!(w, ""),
            other => panic!("expected UseAlternative(\"\", false), got {other:?}"),
        }
        // `:+` stays the distinct non-empty form (the control).
        match params("E:+d").operator {
            Op::UseAlternative(w, true) => assert_eq!(w, "d"),
            other => panic!("expected UseAlternative(_, true), got {other:?}"),
        }
    }
}

/// Regression pins for the `$$` distinguishability case the AST gate tracks
/// (`harness/check_ast.pl`: `ast_dollardollar_arg_boundary` /
/// `ast_dollardollar_word_internal`, and the behaviour cases
/// `beh_dollardollar_spaced_pid` / `beh_dollardollar_internal`).
///
/// THE PROPERTY: `echo x $$` and `echo x$$` are DIFFERENT commands — bash
/// prints `x 1234` and `x1234`. The difference is decided by the word-boundary
/// rule alone (whitespace = boundary, byte-adjacency = one word), and the
/// model of that rule with both mechanisms proved is
/// `proofs/verus/word_boundary.rs` (14 obligations). These tests are the tie
/// from the model to the live parser: the same counts, on the real AST.
///
/// The boundary was once decided by neither mechanism — `$$` was cut off the
/// end of whatever word it was written in, so both sources arrived as
/// `[Literal("x"), Variable("$")]` and the renderers had no way to print the
/// right thing for both. These pin the fixed shape, so a regression there is a
/// red test rather than a wrong program.
#[cfg(test)]
mod word_boundary_tests {
    use crate::ast::{Command, StringPart, Word};
    use crate::parser::commands::Parser;

    fn args(src: &str) -> Vec<Word> {
        match Parser::new(src).parse().expect("parses") {
            mut cmds => {
                assert_eq!(cmds.len(), 1, "{src}: one command");
                match cmds.remove(0) {
                    Command::Simple(sc) => sc.args,
                    other => panic!("{src}: expected a simple command, got {other:?}"),
                }
            }
        }
    }

    /// The pid expansion is `Variable("$")` as a PART of the word, in both
    /// shapes — the difference is where the word ends.
    fn pid_parts(w: &Word) -> Option<Vec<StringPart>> {
        match w {
            Word::StringInterpolation(interp, _) => Some(interp.parts.clone()),
            _ => None,
        }
    }

    /// THE case: one word vs two, and the two argument vectors differ.
    #[test]
    fn glued_and_spaced_pid_are_different_commands() {
        let spaced = args("echo x $$");
        assert_eq!(spaced.len(), 2, "`echo x $$` is two args: {spaced:?}");
        assert_eq!(spaced[0], Word::Literal("x".to_string(), None));
        assert!(
            matches!(&spaced[1], Word::Variable(name, _, _) if name == "$"),
            "the second arg is the PID expansion, got {:?}",
            spaced[1]
        );

        let glued = args("echo x$$");
        assert_eq!(glued.len(), 1, "`echo x$$` is ONE arg: {glued:?}");
        let parts = pid_parts(&glued[0]).expect("the glued word is an interpolation");
        assert_eq!(
            parts,
            vec![
                StringPart::Literal("x".to_string()),
                StringPart::Variable("$".to_string()),
            ],
            "the pid stays inside the word, after the literal"
        );

        // The claim the AST gate makes, stated as the parser's own output: the
        // two sources cannot share an argument list.
        assert_ne!(
            spaced.len(),
            glued.len(),
            "`x $$` and `x$$` must not be indistinguishable"
        );
        let text = |v: &[Word]| v.iter().map(|w| w.to_string()).collect::<Vec<_>>().join(" ");
        assert_ne!(text(&spaced), text(&glued), "nor may they print the same");
    }

    /// The boundary is whitespace, not one literal space byte: any run of
    /// blanks separates the pid just as `$$`-glued keeps it.
    #[test]
    fn any_whitespace_separates_the_pid() {
        for src in ["echo x  $$", "echo x\t$$", "echo x\t  $$"] {
            let a = args(src);
            assert_eq!(a.len(), 2, "{src} is two args: {a:?}");
            assert!(matches!(&a[1], Word::Variable(name, _, _) if name == "$"));
        }
        // …and no whitespace at all is the fused form.
        for src in ["echo x$$", "echo x$$/suffix"] {
            let a = args(src);
            assert_eq!(a.len(), 1, "{src} is ONE arg: {a:?}");
            assert!(pid_parts(&a[0]).is_some(), "{src} is an interpolation: {a:?}");
        }
    }

    /// The same rule governs a redirect TARGET: `/tmp/t.$$` is one word whose
    /// tail is the pid, so no `Variable("$")` may escape into the args.
    #[test]
    fn a_pid_stays_inside_a_redirect_target() {
        let cmds = Parser::new("echo hi > /tmp/t.$$").parse().expect("parses");
        assert_eq!(cmds.len(), 1);
        let (args, redirects) = match &cmds[0] {
            Command::Redirect(rc) => {
                let Command::Simple(sc) = rc.command.as_ref() else {
                    panic!("expected a simple command inside the redirect: {:?}", cmds[0]);
                };
                (&sc.args, &rc.redirects)
            }
            Command::Simple(sc) => (&sc.args, &sc.redirects),
            other => panic!("expected a redirect, got {other:?}"),
        };
        assert_eq!(args.len(), 1, "only `hi` is an argument: {args:?}");
        assert!(
            !args.iter().any(|w| matches!(w, Word::Variable(name, _, _) if name == "$")),
            "the pid did not leak out of the target: {args:?}"
        );
        assert_eq!(redirects.len(), 1, "{redirects:?}");
        let parts = pid_parts(&redirects[0].target)
            .expect("the target is an interpolation, not a bare `$` arg");
        assert_eq!(
            parts,
            vec![
                StringPart::Literal("/tmp/t.".to_string()),
                StringPart::Variable("$".to_string()),
            ],
            "the pid is the tail of the target"
        );
    }
}

// ─── Adjacent brace expansion: bash expands the RAW WORD TEXT ────────────
//
// bash brace-expands a word's text before parameter expansion, so the pieces
// of `${x}{1..2}` are one word each: `${x}1` and `${x}2`. `$x{1,2}` even
// names `$x1` and `$x2`. The AST cannot hold "one word whose prefix is a
// variable and whose tail is a brace list" (`BraceExpansion.prefix/suffix`
// are static text), so a word that mixes a brace with any other piece is
// rewritten here, on the token stream, as the N ordinary adjacent words the
// text expands to — each piece then parses exactly as if the user had typed
// it. Standalone braces are left alone, so `for i in {1..1000000}` keeps its
// range form and the 1024-item guard.

/// Tokens that end a shell word (so they break a "word run").
fn ends_shell_word(t: &Token) -> bool {
    use Token::*;
    matches!(
        t,
        Space
            | Tab
            | Newline
            | CarriageReturn
            | Comment
            | Semicolon
            | DoubleSemicolon
            | Pipe
            | Or
            | And
            | Background
            | ParenOpen
            | ParenClose
            | RedirectOut
            | RedirectAppend
            | RedirectIn
            | RedirectInOut
            | RedirectOutErr
            | RedirectInErr
            | RedirectOutClobber
            | RedirectAll
            | RedirectAllAppend
            | Heredoc
            | HeredocTabs
            | HereString
    )
}

fn adjacent(a: &(Token, usize, usize), b: &(Token, usize, usize)) -> bool {
    a.2 == b.1
}

/// Builtins whose `name=value` arguments ARE brace-expanded by bash (unlike a
/// real assignment word, which is not).
fn takes_assignment_args(t: &Token) -> bool {
    use Token::*;
    matches!(t, Export | Readonly | Declare | Typeset | Local)
}

/// The first token of the command that contains `word_start`, when it can be
/// found by walking back over spaces — used to tell a real assignment word
/// (`v=${x}{1..2}`, never brace-expanded) from an `export`/`declare` argument.
fn command_head(lexer: &Lexer, word_start: usize) -> Option<Token> {
    let mut i = word_start;
    while i > 0
        && matches!(
            lexer.tokens[i - 1].0,
            Token::Space | Token::Tab | Token::Comment | Token::CarriageReturn
        )
    {
        i -= 1;
    }
    if i == 0 {
        return None;
    }
    Some(lexer.tokens[i - 1].0.clone())
}

/// What a single `{...}` group in a mixed word means.
enum BraceTextAlts {
    /// The words it expands to.
    Expand(Vec<String>),
    /// bash keeps it verbatim (`{a1..c3}`, `{aa..cc}`): the group is literal
    /// text inside the word, so the splice quotes it to stop the parser
    /// treating it as a brace expansion.
    Literal,
    /// Cannot be decided here (unparsable, or a range too large to
    /// materialise): leave the word to the existing paths.
    Bail,
}

fn brace_text_alternatives(text: &str) -> BraceTextAlts {
    let mut sub = Lexer::new(text);
    let parsed = match parse_brace_expansion(&mut sub) {
        Ok(w) => w,
        Err(_) => return BraceTextAlts::Bail,
    };
    let Word::BraceExpansion(be, _) = parsed else {
        return BraceTextAlts::Bail;
    };
    // Never materialise a giant range: leave it to the range-aware paths.
    fn too_big(items: &[crate::ast::BraceItem]) -> bool {
        use crate::ast::BraceItem;
        items.iter().any(|it| match it {
            BraceItem::Range(r) => {
                let n = |s: &str| s.parse::<i64>().ok();
                match (n(&r.start), n(&r.end)) {
                    (Some(a), Some(b)) => {
                        let step = r.step.as_deref().and_then(n).unwrap_or(1).abs().max(1);
                        (b - a).abs() / step > 4096
                    }
                    _ => false,
                }
            }
            BraceItem::Compound(parts) => too_big(parts),
            BraceItem::Nested(inner) => too_big(&inner.items),
            _ => false,
        })
    }
    if too_big(&be.items) {
        return BraceTextAlts::Bail;
    }
    let groups = serde_json::Value::Array(vec![crate::shir::brace_items_json(&be.items)]);
    let out = crate::shir::brace_expand("", &groups, &serde_json::Value::Array(vec![]), "");
    match out.as_slice() {
        [] => BraceTextAlts::Bail,
        [one] if one == text => BraceTextAlts::Literal,
        _ => BraceTextAlts::Expand(out),
    }
}

/// Find the next shell word that mixes a brace with other pieces.
/// Returns `(word_start, word_end, brace_start, brace_end)` token indexes,
/// half-open for the word and inclusive for the brace, plus whether the word
/// is a real assignment (`v=...`), whose braces bash never expands.
fn find_mixed_brace(
    lexer: &Lexer,
    min_offset: usize,
) -> Option<(usize, usize, usize, usize, bool)> {
    let toks = &lexer.tokens;
    // `[[ ... ]]` is a conditional expression: bash does NO brace expansion
    // inside it (`[[ $s =~ ^[a-z]{1,3}$ ]]` is a regex quantifier), so the
    // splice must stay out of the whole construct.
    let mut in_test = vec![false; toks.len()];
    let mut depth = 0i32;
    for (k, tok) in toks.iter().enumerate() {
        match tok.0 {
            Token::TestBracket => {
                depth += 1;
                in_test[k] = true;
            }
            Token::TestBracketClose => {
                in_test[k] = true;
                depth -= 1;
            }
            _ => in_test[k] = depth > 0,
        }
    }
    let mut i = 0;
    while i < toks.len() && toks[i].1 < min_offset {
        i += 1;
    }
    while i < toks.len() {
        if in_test[i] {
            i += 1;
            continue;
        }
        if !matches!(toks[i].0, Token::BraceOpen)
            || (i > 0 && matches!(toks[i - 1].0, Token::Dollar | Token::DollarBrace))
        {
            i += 1;
            continue;
        }
        // Matching close brace.
        let mut depth = 0i32;
        let mut close = None;
        for (j, tok) in toks.iter().enumerate().skip(i) {
            match tok.0 {
                Token::BraceOpen => depth += 1,
                Token::BraceClose => {
                    depth -= 1;
                    if depth == 0 {
                        close = Some(j);
                        break;
                    }
                }
                _ => {}
            }
        }
        let Some(be) = close else {
            i += 1;
            continue;
        };
        // Only a comma list or a range is a brace expansion at all.
        let mut d = 0i32;
        let mut expandable = false;
        for tok in &toks[i..=be] {
            match tok.0 {
                Token::BraceOpen => d += 1,
                Token::BraceClose => d -= 1,
                Token::Comma | Token::Range if d == 1 => expandable = true,
                _ => {}
            }
        }
        if !expandable {
            i = be + 1;
            continue;
        }
        // The whole shell word the brace sits in.
        let mut ws = i;
        while ws > 0 && adjacent(&toks[ws - 1], &toks[ws]) && !ends_shell_word(&toks[ws - 1].0) {
            ws -= 1;
        }
        let mut we = be + 1;
        while we < toks.len() && adjacent(&toks[we - 1], &toks[we]) && !ends_shell_word(&toks[we].0) {
            we += 1;
        }
        // Mixed: something besides the brace in the same word.
        if ws < i || we > be + 1 {
            // A real assignment word keeps its braces (`v=${x}{1..2}` is the
            // literal `VAR{1..2}`), but `export v=...` arguments expand.
            let has_assign = toks[ws..we].iter().any(|t| t.0 == Token::Assign);
            let literal_only = has_assign
                && !command_head(lexer, ws)
                    .as_ref()
                    .is_some_and(takes_assignment_args);
            return Some((ws, we, i, be, literal_only));
        }
        i = be + 1;
    }
    None
}

/// Rewrite every variable-adjacent (or otherwise mixed) brace word as the
/// words bash's textual expansion produces. Idempotent: a source with no such
/// word is untouched.
///
/// The rewrite happens on the SOURCE TEXT and the lexer is rebuilt, because
/// the parser reads token payloads (`${x}` names, quotes) back out of
/// `lexer.input` by span — remapped token offsets over the old text would
/// point at the wrong characters. A splice replaces one word with N words
/// separated by spaces and never adds a newline, so line numbers (and the
/// `stmt_lines` markup they feed) are unchanged.
pub fn splice_adjacent_brace_words(lexer: &mut Lexer) {
    if lexer.current != 0 {
        return;
    }
    let mut skip_before = 0usize;
    for _ in 0..512 {
        let Some((ws, we, bs, be, literal_only)) = find_mixed_brace(lexer, skip_before) else {
            return;
        };
        let toks = &lexer.tokens;
        let (word_off, brace_off, tail_off) = (toks[ws].1, toks[bs].1, toks[we - 1].2);
        let brace_end_off = toks[be].2;
        let original = lexer.input[word_off..tail_off].to_string();
        let prefix = lexer.input[word_off..brace_off].to_string();
        let brace_text = lexer.input[brace_off..brace_end_off].to_string();
        let suffix = lexer.input[brace_end_off..tail_off].to_string();
        let alts = if literal_only {
            BraceTextAlts::Literal
        } else {
            brace_text_alternatives(&brace_text)
        };
        let replacement = match alts {
            BraceTextAlts::Expand(a) => a
                .iter()
                .map(|alt| format!("{prefix}{alt}{suffix}"))
                .collect::<Vec<_>>()
                .join(" "),
            // A literal group is quoted so the parser sees plain text; the
            // surrounding pieces still expand (`${x}'{a1..c3}'` is
            // `VAR{a1..c3}`, exactly bash's word).
            BraceTextAlts::Literal => {
                if brace_text.contains('\'') {
                    skip_before = brace_end_off;
                    continue;
                }
                format!("{prefix}'{brace_text}'{suffix}")
            }
            BraceTextAlts::Bail => {
                skip_before = brace_end_off;
                continue;
            }
        };
        if replacement == original {
            skip_before = brace_end_off;
            continue;
        }
        let mut input = String::with_capacity(lexer.input.len() + replacement.len());
        input.push_str(&lexer.input[..word_off]);
        input.push_str(&replacement);
        input.push_str(&lexer.input[tail_off..]);
        *lexer = Lexer::new(&input);
        // Re-scan from the start: the replacement itself may still hold a
        // brace adjacent to text (each round removes one).
        skip_before = 0;
    }
}
