use crate::ast::*;
use crate::lexer::{Lexer, Token};
use crate::parser::commands::Parser;
use crate::parser::errors::ParserError;
use crate::parser::utilities::ParserUtilities;
use crate::parser::words::parse_word;
use std::collections::BTreeMap;

// Add the missing parse_word_list function
fn parse_word_list(parser: &mut Parser) -> Result<Vec<Word>, ParserError> {
    let mut words = Vec::new();

    loop {
        // Skip whitespace and comments
        parser.lexer.skip_whitespace_and_comments();

        // Check for end of list
        if parser.lexer.is_eof()
            || matches!(
                parser.lexer.peek(),
                Some(
                    Token::Semicolon
                        | Token::Newline
                        | Token::CarriageReturn
                        | Token::Do
                        | Token::Done
                        | Token::ParenClose
                        | Token::BraceClose
                )
            )
        {
            break;
        }

        // Parse the next word
        let word = parse_word(&mut parser.lexer)?;
        words.push(word);

        // Skip whitespace after the word
        parser.lexer.skip_whitespace_and_comments();
    }

    Ok(words)
}

pub fn parse_if_statement(parser: &mut Parser) -> Result<Command, ParserError> {
    parser.lexer.consume(Token::If)?;

    // Skip whitespace
    parser.lexer.skip_whitespace_and_comments();

    // Parse condition using parse_command which handles [[ ]], (( )), &&, || and pipelines
    let condition = Box::new(parser.parse_command()?);

    // Consume optional separator (semicolon or newline) after condition
    match parser.lexer.peek() {
        Some(Token::Semicolon) | Some(Token::Newline) => {
            parser.lexer.next();
        }
        _ => {}
    }

    // Skip whitespace/newlines before then
    while matches!(
        parser.lexer.peek(),
        Some(Token::Space | Token::Tab | Token::Comment | Token::Newline)
    ) {
        parser.lexer.next();
    }

    parser.lexer.consume(Token::Then)?;
    // Allow newline/whitespace after 'then'
    while matches!(
        parser.lexer.peek(),
        Some(Token::Space | Token::Tab | Token::Comment | Token::Newline)
    ) {
        parser.lexer.next();
    }

    // Parse one or more commands in the then-branch until Else, Elif, or Fi
    let mut then_cmds = Vec::new();
    loop {
        match parser.lexer.peek() {
            Some(Token::Else) | Some(Token::Elif) | Some(Token::Fi) | None => break,
            Some(Token::DoubleSemicolon) => {
                parser.lexer.next();
            }
            _ => {
                let cmd = parser.parse_command()?;
                then_cmds.push(cmd);
                // Skip separators between commands
                while matches!(
                    parser.lexer.peek(),
                    Some(
                        Token::Space
                            | Token::Tab
                            | Token::Comment
                            | Token::Newline
                            | Token::Semicolon
                            | Token::DoubleSemicolon
                            | Token::CarriageReturn
                    )
                ) {
                    parser.lexer.next();
                }
            }
        }
    }
    let then_branch = Box::new(Command::Block(Block {
        commands: then_cmds,
    }));

    // Skip whitespace/newlines before checking for separator
    while matches!(
        parser.lexer.peek(),
        Some(Token::Space | Token::Tab | Token::Comment | Token::Newline)
    ) {
        parser.lexer.next();
    }

    // Consume optional separator (semicolon or newline) after then branch
    match parser.lexer.peek() {
        Some(Token::Semicolon) | Some(Token::Newline) => {
            parser.lexer.next();
            while matches!(
                parser.lexer.peek(),
                Some(Token::Space | Token::Tab | Token::Comment | Token::Newline)
            ) {
                parser.lexer.next();
            }
        }
        _ => {}
    }

    let else_branch = if let Some(Token::Else) = parser.lexer.peek() {
        parser.lexer.next();
        // Allow newline/whitespace after 'else'
        while matches!(
            parser.lexer.peek(),
            Some(Token::Space | Token::Tab | Token::Comment | Token::Newline)
        ) {
            parser.lexer.next();
        }
        let mut else_cmds = Vec::new();
        loop {
            match parser.lexer.peek() {
                Some(Token::Fi) | None => break,
                _ => {
                    let cmd = parser.parse_command()?;
                    else_cmds.push(cmd);
                    while matches!(
                        parser.lexer.peek(),
                        Some(
                            Token::Space
                                | Token::Tab
                                | Token::Comment
                                | Token::Newline
                                | Token::Semicolon
                                | Token::DoubleSemicolon
                                | Token::CarriageReturn
                        )
                    ) {
                        parser.lexer.next();
                    }
                }
            }
        }
        Some(Box::new(Command::Block(Block {
            commands: else_cmds,
        })))
    } else if let Some(Token::Elif) = parser.lexer.peek() {
        // Handle multiple elif statements by building a nested if-else structure
        let mut elif_branches = Vec::new();

        // Parse all elif statements
        while let Some(Token::Elif) = parser.lexer.peek() {
            parser.lexer.next();
            // Allow newline/whitespace after 'elif'
            while matches!(
                parser.lexer.peek(),
                Some(Token::Space | Token::Tab | Token::Comment | Token::Newline)
            ) {
                parser.lexer.next();
            }

            // Parse the elif condition using parse_command (handles [[ ]], (( )), &&, ||)
            let elif_condition = Box::new(parser.parse_command()?);

            // Consume optional separator (semicolon or newline) after condition
            match parser.lexer.peek() {
                Some(Token::Semicolon) | Some(Token::Newline) => {
                    parser.lexer.next();
                }
                _ => {}
            }

            // Skip whitespace/newlines before then
            while matches!(
                parser.lexer.peek(),
                Some(Token::Space | Token::Tab | Token::Comment | Token::Newline)
            ) {
                parser.lexer.next();
            }

            parser.lexer.consume(Token::Then)?;
            // Allow newline/whitespace after 'then'
            while matches!(
                parser.lexer.peek(),
                Some(Token::Space | Token::Tab | Token::Comment | Token::Newline)
            ) {
                parser.lexer.next();
            }

            // Parse one or more commands in the elif then-branch until Else, Elif, or Fi
            let mut elif_then_cmds = Vec::new();
            loop {
                match parser.lexer.peek() {
                    Some(Token::Else) | Some(Token::Elif) | Some(Token::Fi) | None => break,
                    _ => {
                        let cmd = parser.parse_command()?;
                        elif_then_cmds.push(cmd);
                        // Skip separators between commands
                        while matches!(
                            parser.lexer.peek(),
                            Some(
                                Token::Space
                                    | Token::Tab
                                    | Token::Comment
                                    | Token::Newline
                                    | Token::Semicolon
                                    | Token::DoubleSemicolon
                                    | Token::CarriageReturn
                            )
                        ) {
                            parser.lexer.next();
                        }
                    }
                }
            }
            let elif_then_branch = Box::new(Command::Block(Block {
                commands: elif_then_cmds,
            }));

            elif_branches.push((elif_condition, elif_then_branch));
        }

        // Now check for else statement
        let final_else_branch = if let Some(Token::Else) = parser.lexer.peek() {
            parser.lexer.next();
            // Allow newline/whitespace after 'else'
            while matches!(
                parser.lexer.peek(),
                Some(Token::Space | Token::Tab | Token::Comment | Token::Newline)
            ) {
                parser.lexer.next();
            }
            let mut else_cmds = Vec::new();
            loop {
                match parser.lexer.peek() {
                    Some(Token::Fi) | None => break,
                    _ => {
                        let cmd = parser.parse_command()?;
                        else_cmds.push(cmd);
                        while matches!(
                            parser.lexer.peek(),
                            Some(
                                Token::Space
                                    | Token::Tab
                                    | Token::Comment
                                    | Token::Newline
                                    | Token::Semicolon
                                    | Token::DoubleSemicolon
                                    | Token::CarriageReturn
                            )
                        ) {
                            parser.lexer.next();
                        }
                    }
                }
            }
            Some(Box::new(Command::Block(Block {
                commands: else_cmds,
            })))
        } else {
            None
        };

        // Build nested if-else structure
        let mut current_else_branch = final_else_branch;

        // Build from the last elif to the first
        for (condition, then_branch) in elif_branches.into_iter().rev() {
            current_else_branch = Some(Box::new(Command::If(IfStatement {
                condition,
                then_branch,
                else_branch: current_else_branch,
            })));
        }

        current_else_branch
    } else {
        None
    };

    // Skip whitespace/newlines before fi
    while matches!(
        parser.lexer.peek(),
        Some(Token::Space | Token::Tab | Token::Comment | Token::Newline)
    ) {
        parser.lexer.next();
    }

    parser.lexer.consume(Token::Fi)?;

    Ok(Command::If(IfStatement {
        condition,
        then_branch,
        else_branch,
    }))
}

pub fn parse_case_statement(parser: &mut Parser) -> Result<Command, ParserError> {
    parser.lexer.consume(Token::Case)?;

    // Skip whitespace after 'case'
    parser.lexer.skip_whitespace_and_comments();

    // Parse the word to match against — can be a complex expression
    // like `$1-\`uname -s\`` which is lexed as multiple tokens.
    // Collect all parts until we see the `in` keyword.
    let mut word_parts: Vec<Word> = Vec::new();
    loop {
        parser.lexer.skip_whitespace_and_comments();
        if matches!(parser.lexer.peek(), Some(Token::In)) {
            break;
        }
        let part = parse_word(&mut parser.lexer)?;
        word_parts.push(part);
    }
    let word = if word_parts.is_empty() {
        Word::literal(String::new())
    } else if word_parts.len() == 1 {
        word_parts.remove(0)
    } else {
        // Combine multiple parts into a string interpolation
        let mut parts = Vec::new();
        for w in word_parts {
            match w {
                Word::Literal(s, _) => parts.push(StringPart::Literal(s)),
                Word::Variable(v, _, _) => parts.push(StringPart::Variable(v)),
                Word::CommandSubstitution(cmd, _) => {
                    parts.push(StringPart::CommandSubstitution(cmd))
                }
                Word::StringInterpolation(interp, _) => parts.extend(interp.parts),
                Word::ParameterExpansion(pe, _) => {
                    parts.push(StringPart::ParameterExpansion(pe));
                }
                other => parts.push(StringPart::Literal(other.to_string())),
            }
        }
        Word::StringInterpolation(StringInterpolation { parts }, None)
    };

    // Consume 'in'
    parser.lexer.consume(Token::In)?;

    // Skip whitespace after 'in'
    parser.lexer.skip_whitespace_and_comments();

    let mut cases = Vec::new();

    // Parse case clauses until 'esac'
    loop {
        // Skip whitespace/newlines
        parser.lexer.skip_whitespace_and_comments();

        match parser.lexer.peek() {
            Some(Token::Esac) => break,
            None => return Err(ParserError::UnexpectedEOF),
            _ => {
                let mut patterns = Vec::new();
                let mut current_pattern = String::new();
                let mut nested_parens = 0usize;

                loop {
                    match parser.lexer.peek() {
                        Some(Token::ParenClose) if nested_parens == 0 => {
                            if !current_pattern.trim().is_empty() {
                                patterns.push(Word::literal(current_pattern.trim().to_string()));
                            }
                            parser.lexer.next();
                            break;
                        }
                        Some(Token::Pipe) if nested_parens == 0 => {
                            patterns.push(Word::literal(current_pattern.trim().to_string()));
                            current_pattern.clear();
                            parser.lexer.next();
                            while matches!(parser.lexer.peek(), Some(Token::Space | Token::Tab)) {
                                parser.lexer.next();
                            }
                        }
                        Some(Token::ParenOpen)
                            if nested_parens == 0 && current_pattern.trim().is_empty() =>
                        {
                            // In bash, case patterns can be surrounded by optional parentheses.
                            // When '(' appears at the start of a pattern with no preceding content,
                            // it is just a wrapper delimiter, not part of the pattern or nesting.
                            parser.lexer.next();
                        }
                        Some(Token::ParenOpen) => {
                            nested_parens += 1;
                            current_pattern.push('(');
                            parser.lexer.next();
                        }
                        Some(Token::ParenClose) => {
                            nested_parens = nested_parens.saturating_sub(1);
                            current_pattern.push(')');
                            parser.lexer.next();
                        }
                        Some(Token::Space) | Some(Token::Tab) => {
                            current_pattern.push(' ');
                            parser.lexer.next();
                        }
                        Some(Token::DollarParen) => {
                            // $(...) inside a case pattern — capture the full
                            // $() text including the matched close paren, so
                            // the inner ) does NOT confuse the nesting tracking.
                            current_pattern.push_str("$(");
                            let captured = parser.lexer.capture_parenthetical_text()?;
                            current_pattern.push_str(&captured);
                            current_pattern.push(')');
                        }
                        Some(Token::Escape) => {
                            // `\'` in a case pattern: backslash escapes the
                            // following single-quote, making it a literal char.
                            // The lexer splits this into Escape + SingleQuotedString.
                            // Handle it as a pair: take the backslash and only the
                            // opening single-quote, then re-inject the rest of the
                            // SingleQuotedString for re-tokenization.
                            // Similarly, `\#` is an escaped hash (literal) in a
                            // case pattern; the lexer produces Escape + Comment,
                            // so we extract just '#' and re-inject the tail.
                            current_pattern.push('\\');
                            parser.lexer.next();
                            if matches!(parser.lexer.peek(), Some(Token::SingleQuotedString)) {
                                // Get the byte span of the SingleQuotedString token
                                let (sq_start, sq_end) =
                                    parser.lexer.get_span().ok_or_else(|| {
                                        ParserError::InvalidSyntax(
                                            "Missing span for SingleQuotedString after Escape"
                                                .to_string(),
                                        )
                                    })?;
                                let _sq_text = parser.lexer.get_raw_token_text()?;
                                // sq_text = '...' (with surrounding quotes)
                                // First char is the escaped quote
                                current_pattern.push('\'');
                                // Everything from sq_start+1 (after the opening ')
                                // to sq_end needs to be re-tokenized.
                                let after_start = sq_start + 1;
                                let after_text = &parser.lexer.input[after_start..sq_end];
                                if !after_text.is_empty() {
                                    use logos::Logos;
                                    let mut inner_lex = Token::lexer(after_text);
                                    let mut inject: Vec<(Token, usize, usize)> = Vec::new();
                                    while let Some(tok_result) = inner_lex.next() {
                                        if let Ok(t) = tok_result {
                                            let span = inner_lex.span();
                                            inject.push((
                                                t,
                                                after_start + span.start,
                                                after_start + span.end,
                                            ));
                                        }
                                    }
                                    let insert_at = parser.lexer.current;
                                    for (j, t) in inject.iter().enumerate() {
                                        parser.lexer.tokens.insert(insert_at + j, t.clone());
                                    }
                                }
                            } else if !matches!(parser.lexer.peek(), Some(Token::Comment)) && parser.lexer.peek().is_some() {
                                // Generic escaped character (e.g. `\(`, `\)`): push the
                                // following token's text and consume it.
                                if let Some(txt) = parser.lexer.get_raw_token_text().ok() {
                                    current_pattern.push_str(&txt);
                                }
                            } else if matches!(parser.lexer.peek(), Some(Token::Comment)) {
                                // `\#` in a case pattern — eat the '#' as a literal
                                // and re-inject the rest of the comment line.
                                current_pattern.push('#');
                                let (cm_start, cm_end) =
                                    parser.lexer.get_span().ok_or_else(|| {
                                        ParserError::InvalidSyntax(
                                            "Missing span for Comment after Escape".to_string(),
                                        )
                                    })?;
                                // Skip the '#' character
                                let after_start = cm_start + 1;
                                if after_start < cm_end {
                                    use logos::Logos;
                                    let after_text = &parser.lexer.input[after_start..cm_end];
                                    let mut inner_lex = Token::lexer(after_text);
                                    let mut inject: Vec<(Token, usize, usize)> = Vec::new();
                                    while let Some(tok_result) = inner_lex.next() {
                                        if let Ok(t) = tok_result {
                                            let span = inner_lex.span();
                                            inject.push((
                                                t,
                                                after_start + span.start,
                                                after_start + span.end,
                                            ));
                                        }
                                    }
                                    let insert_at = parser.lexer.current;
                                    for (j, t) in inject.iter().enumerate() {
                                        parser.lexer.tokens.insert(insert_at + j, t.clone());
                                    }
                                }
                            }
                        }
                        Some(_) => {
                            current_pattern.push_str(&parser.lexer.get_raw_token_text()?);
                        }
                        None => {
                            return Err(ParserError::InvalidSyntax(
                                "Expected ')' after case pattern".to_string(),
                            ))
                        }
                    }
                }

                // Skip whitespace after pattern
                parser.lexer.skip_whitespace_and_comments();

                // Parse body commands until ';;'
                let mut body = Vec::new();
                loop {
                    match parser.lexer.peek() {
                        Some(Token::DoubleSemicolon) => break,
                        Some(Token::Esac) => break,
                        None => return Err(ParserError::UnexpectedEOF),
                        _ => {
                            let cmd = parser.parse_command()?;
                            body.push(cmd);
                            // Skip separators between commands
                            while matches!(
                                parser.lexer.peek(),
                                Some(
                                    Token::Space
                                        | Token::Tab
                                        | Token::Comment
                                        | Token::Newline
                                        | Token::Semicolon
                                        | Token::CarriageReturn
                                )
                            ) {
                                parser.lexer.next();
                            }
                        }
                    }
                }

                // Consume ';;' if present
                if matches!(parser.lexer.peek(), Some(Token::DoubleSemicolon)) {
                    parser.lexer.next();
                }

                cases.push(CaseClause { patterns, body });
            }
        }
    }

    // Consume 'esac'
    parser.lexer.consume(Token::Esac)?;

    Ok(Command::Case(CaseStatement { word, cases }))
}

pub fn parse_while_loop(parser: &mut Parser) -> Result<Command, ParserError> {
    parser.lexer.consume(Token::While)?;
    // Skip whitespace after 'while'
    parser.lexer.skip_whitespace_and_comments();

    // Parse condition: a list of one or more commands terminated by `do`.
    // (This matches bash semantics where `while list1; do list2; done`
    //  and `list1` can be a sequence of pipelines separated by newlines.)
    let mut condition_commands = Vec::new();
    loop {
        // Skip whitespace/newlines before each condition command
        while matches!(
            parser.lexer.peek(),
            Some(
                Token::Space | Token::Tab | Token::Comment | Token::Newline | Token::CarriageReturn
            )
        ) {
            parser.lexer.next();
        }
        match parser.lexer.peek() {
            Some(Token::Do) => break,
            Some(Token::Done) => break,
            None => return Err(ParserError::UnexpectedEOF),
            _ => {
                let cmd = parser.parse_command()?;
                condition_commands.push(cmd);
                // Consume separator (semicolon or newline) after the command
                match parser.lexer.peek() {
                    Some(Token::Semicolon) | Some(Token::Newline) | Some(Token::CarriageReturn) => {
                        parser.lexer.next();
                    }
                    _ => {}
                }
            }
        }
    }

    let condition = if condition_commands.is_empty() {
        // Empty condition is equivalent to "true" (infinite loop)
        Box::new(Command::Simple(SimpleCommand {
            name: Word::Literal("true".to_string(), None),
            args: vec![],
            redirects: vec![],
            env_vars: BTreeMap::new(),
            stdout_used: true,
            stderr_used: true,
        }))
    } else if condition_commands.len() == 1 {
        Box::new(condition_commands.remove(0))
    } else {
        // Multiple commands in the condition — wrap in a Block so the
        // generator can execute each and check the last one's exit status.
        Box::new(Command::Block(Block {
            commands: condition_commands,
        }))
    };

    // Skip whitespace before 'do'
    while matches!(
        parser.lexer.peek(),
        Some(Token::Space | Token::Tab | Token::Comment | Token::Newline | Token::CarriageReturn)
    ) {
        parser.lexer.next();
    }

    // Expect 'do'
    parser.lexer.consume(Token::Do)?;

    // Allow newline/whitespace after 'do'
    while matches!(
        parser.lexer.peek(),
        Some(Token::Space | Token::Tab | Token::Comment | Token::Newline | Token::CarriageReturn)
    ) {
        parser.lexer.next();
    }

    // Parse body commands into a Block
    let mut body_commands = Vec::new();

    // Parse commands in body until 'done'
    loop {
        // Skip separators
        while matches!(
            parser.lexer.peek(),
            Some(
                Token::Space
                    | Token::Tab
                    | Token::Comment
                    | Token::Newline
                    | Token::CarriageReturn
                    | Token::Semicolon
            )
        ) {
            parser.lexer.next();
        }
        match parser.lexer.peek() {
            Some(Token::Done) | None => break,
            _ => {
                // Parse and add command to body
                let pre_pos = parser.lexer.current_position();
                let command = parser.parse_command()?;
                body_commands.push(command);
                if parser.lexer.current_position() == pre_pos {
                    if parser.lexer.next().is_none() {
                        break;
                    }
                }
            }
        }
    }

    // Allow optional separator after body before 'done'
    loop {
        match parser.lexer.peek() {
            Some(Token::Space)
            | Some(Token::Tab)
            | Some(Token::Comment)
            | Some(Token::Newline | Token::CarriageReturn) => {
                parser.lexer.next();
                continue;
            }
            Some(Token::Semicolon) => {
                parser.lexer.next();
                // consume any following whitespace/newlines as well
                continue;
            }
            _ => {}
        }
        break;
    }

    parser.lexer.consume(Token::Done)?;

    let body = Block {
        commands: body_commands,
    };
    Ok(Command::While(WhileLoop {
        condition,
        body,
        is_until: false,
    }))
}

pub fn parse_until_loop(parser: &mut Parser) -> Result<Command, ParserError> {
    parser.lexer.consume(Token::Until)?;
    parser.lexer.skip_whitespace_and_comments();

    // Parse condition: a list of one or more commands terminated by `do`.
    let mut condition_commands = Vec::new();
    loop {
        while matches!(
            parser.lexer.peek(),
            Some(
                Token::Space | Token::Tab | Token::Comment | Token::Newline | Token::CarriageReturn
            )
        ) {
            parser.lexer.next();
        }
        match parser.lexer.peek() {
            Some(Token::Do) => break,
            Some(Token::Done) => break,
            None => return Err(ParserError::UnexpectedEOF),
            _ => {
                let cmd = parser.parse_command()?;
                condition_commands.push(cmd);
                match parser.lexer.peek() {
                    Some(Token::Semicolon) | Some(Token::Newline) | Some(Token::CarriageReturn) => {
                        parser.lexer.next();
                    }
                    _ => {}
                }
            }
        }
    }

    let condition = if condition_commands.is_empty() {
        Box::new(Command::Simple(SimpleCommand {
            name: Word::Literal("false".to_string(), None),
            args: vec![],
            redirects: vec![],
            env_vars: BTreeMap::new(),
            stdout_used: true,
            stderr_used: true,
        }))
    } else if condition_commands.len() == 1 {
        Box::new(condition_commands.remove(0))
    } else {
        Box::new(Command::Block(Block {
            commands: condition_commands,
        }))
    };

    while matches!(
        parser.lexer.peek(),
        Some(Token::Space | Token::Tab | Token::Comment | Token::Newline | Token::CarriageReturn)
    ) {
        parser.lexer.next();
    }

    parser.lexer.consume(Token::Do)?;

    while matches!(
        parser.lexer.peek(),
        Some(Token::Space | Token::Tab | Token::Comment | Token::Newline | Token::CarriageReturn)
    ) {
        parser.lexer.next();
    }
    let mut body_commands = Vec::new();
    loop {
        while matches!(
            parser.lexer.peek(),
            Some(
                Token::Space
                    | Token::Tab
                    | Token::Comment
                    | Token::Newline
                    | Token::CarriageReturn
                    | Token::Semicolon
            )
        ) {
            parser.lexer.next();
        }
        match parser.lexer.peek() {
            Some(Token::Done) | None => break,
            _ => {
                let pre_pos = parser.lexer.current_position();
                let command = parser.parse_command()?;
                body_commands.push(command);
                if parser.lexer.current_position() == pre_pos {
                    if parser.lexer.next().is_none() {
                        break;
                    }
                }
            }
        }
    }
    loop {
        match parser.lexer.peek() {
            Some(Token::Space)
            | Some(Token::Tab)
            | Some(Token::Comment)
            | Some(Token::Newline | Token::CarriageReturn) => {
                parser.lexer.next();
                continue;
            }
            Some(Token::Semicolon) => {
                parser.lexer.next();
                continue;
            }
            _ => {}
        }
        break;
    }
    parser.lexer.consume(Token::Done)?;
    let body = Block {
        commands: body_commands,
    };
    Ok(Command::While(WhileLoop {
        condition,
        body,
        is_until: true,
    }))
}

pub fn parse_for_loop(parser: &mut Parser) -> Result<Command, ParserError> {
    parser.lexer.consume(Token::For)?;
    // Allow whitespace/comments after 'for'
    parser.lexer.skip_whitespace_and_comments();

    // Check for C-style for loop: for (( init; cond; incr )); do
    if let Some(Token::ArithmeticEval) = parser.lexer.peek() {
        // Consume (( and collect everything until matching ))
        parser.lexer.next(); // consume ((
        let mut arith_content = String::new();
        let mut depth = 2usize;
        loop {
            match parser.lexer.peek() {
                Some(Token::ArithmeticEvalClose) => {
                    parser.lexer.next();
                    depth -= 2;
                    if depth <= 0 {
                        break;
                    }
                    arith_content.push_str("))");
                }
                Some(Token::ParenOpen) => {
                    if let Some(text) = parser.lexer.get_current_text() {
                        arith_content.push_str(&text);
                    }
                    parser.lexer.next();
                    depth += 1;
                }
                Some(Token::ParenClose) => {
                    if let Some(text) = parser.lexer.get_current_text() {
                        arith_content.push_str(&text);
                    }
                    parser.lexer.next();
                    depth -= 1;
                    if depth <= 0 {
                        break;
                    }
                }
                Some(Token::ArithmeticEval) => {
                    parser.lexer.next();
                    depth += 2;
                    arith_content.push_str("((");
                }
                Some(Token::Arithmetic) => {
                    // Nested $((...)) — adds 2 to depth
                    parser.lexer.next();
                    depth += 2;
                    arith_content.push_str("$((");
                }
                Some(Token::DollarParen) => {
                    // Nested $(...) inside arithmetic — adds 1 to depth
                    if let Some(text) = parser.lexer.get_current_text() {
                        arith_content.push_str(&text);
                    }
                    parser.lexer.next();
                    depth += 1;
                }
                Some(Token::Comment) => {
                    // A `#` inside an arithmetic expression is the base-notation
                    // operator (e.g. 10#$x), not a comment start.
                    let captured = parser.lexer.scan_arithmetic_comment();
                    arith_content.push_str(&captured);
                }
                None => return Err(ParserError::UnexpectedEOF),
                _ => {
                    if let Some(text) = parser.lexer.get_current_text() {
                        arith_content.push_str(&text);
                    }
                    parser.lexer.next();
                }
            }
        }
        // Skip optional ; or newline before do
        while matches!(
            parser.lexer.peek(),
            Some(
                Token::Space
                    | Token::Tab
                    | Token::Comment
                    | Token::Newline
                    | Token::CarriageReturn
                    | Token::Semicolon
            )
        ) {
            parser.lexer.next();
        }
        parser.lexer.consume(Token::Do)?;
        while matches!(
            parser.lexer.peek(),
            Some(
                Token::Space | Token::Tab | Token::Comment | Token::Newline | Token::CarriageReturn
            )
        ) {
            parser.lexer.next();
        }
        let mut body_commands = Vec::new();
        loop {
            while matches!(
                parser.lexer.peek(),
                Some(
                    Token::Space
                        | Token::Tab
                        | Token::Comment
                        | Token::Newline
                        | Token::CarriageReturn
                        | Token::Semicolon
                )
            ) {
                parser.lexer.next();
            }
            if matches!(parser.lexer.peek(), Some(Token::Done) | None) {
                break;
            }
            let pre_pos = parser.lexer.current_position();
            let command = parser.parse_command()?;
            body_commands.push(command);
            if parser.lexer.current_position() == pre_pos {
                if parser.lexer.next().is_none() {
                    break;
                }
            }
        }
        while matches!(
            parser.lexer.peek(),
            Some(
                Token::Space
                    | Token::Tab
                    | Token::Comment
                    | Token::Newline
                    | Token::CarriageReturn
                    | Token::Semicolon
            )
        ) {
            parser.lexer.next();
        }
        parser.lexer.consume(Token::Done)?;
        // Emit as: for variable in <expanded from arith> ... (best-effort: use arithmetic command)
        // We use a special variable name to signal C-style for to the generator
        return Ok(Command::CStyleFor(CStyleForLoop {
            arith_content,
            body: Block {
                commands: body_commands,
            },
        }));
    }

    // Variable name (allow keywords like `case` to be used as variable names)
    let variable = match parser.lexer.peek() {
        Some(Token::Identifier) => parser.lexer.get_identifier_text()?,
        Some(Token::Case) => { parser.lexer.next(); "case".to_string() }
        Some(t) => {
            return Err(ParserError::UnexpectedToken {
                token: t.clone(),
                line: 1,
                col: 1,
            })
        }
        None => return Err(ParserError::UnexpectedEOF),
    };

    // Allow whitespace/comments after variable
    parser.lexer.skip_whitespace_and_comments();

    // Optional 'in' list
    let items = if let Some(Token::In) = parser.lexer.peek() {
        parser.lexer.next();
        // Allow whitespace/comments after 'in'
        parser.lexer.skip_whitespace_and_comments();
        let words = parse_word_list(parser)?;
        // Optional separator before 'do'
        while matches!(
            parser.lexer.peek(),
            Some(Token::Space | Token::Tab | Token::Comment | Token::CarriageReturn)
        ) {
            parser.lexer.next();
        }
        match parser.lexer.peek() {
            Some(Token::Semicolon) | Some(Token::Newline) | Some(Token::CarriageReturn) => {
                parser.lexer.next();
            }
            _ => {}
        }
        words
    } else {
        // No 'in' list; optional separator before 'do'
        while matches!(
            parser.lexer.peek(),
            Some(Token::Space | Token::Tab | Token::Comment | Token::CarriageReturn)
        ) {
            parser.lexer.next();
        }
        match parser.lexer.peek() {
            Some(Token::Semicolon) | Some(Token::Newline) | Some(Token::CarriageReturn) => {
                parser.lexer.next();
            }
            _ => {}
        }
        Vec::new()
    };

    // Allow whitespace/newlines/comments before 'do'
    while matches!(
        parser.lexer.peek(),
        Some(Token::Space | Token::Tab | Token::Comment | Token::Newline | Token::CarriageReturn)
    ) {
        parser.lexer.next();
    }
    parser.lexer.consume(Token::Do)?;

    // Parse body commands into a Block
    let mut body_commands = Vec::new();

    // Parse commands in body until 'done'
    loop {
        // Skip separators
        while matches!(
            parser.lexer.peek(),
            Some(
                Token::Space | Token::Tab | Token::Comment | Token::Newline | Token::CarriageReturn
            )
        ) {
            parser.lexer.next();
        }

        // Check for 'done' first
        if let Some(Token::Done) = parser.lexer.peek() {
            break;
        }

        // Check for semicolon - this should separate commands in the loop body
        if let Some(Token::Semicolon) = parser.lexer.peek() {
            parser.lexer.next(); // consume semicolon
                                 // Skip whitespace after semicolon
            parser.lexer.skip_whitespace_and_comments();

            // Check if the next token is 'done'
            if let Some(Token::Done) = parser.lexer.peek() {
                break;
            }

            // Continue parsing the next command in the loop body
            continue;
        }

        // Parse command in body
        let pre_pos = parser.lexer.current_position();
        let command = parser.parse_command()?;
        body_commands.push(command);
        if parser.lexer.current_position() == pre_pos {
            if parser.lexer.next().is_none() {
                break;
            }
        }
    }

    // Allow optional separator after body before 'done'
    loop {
        match parser.lexer.peek() {
            Some(Token::Space)
            | Some(Token::Tab)
            | Some(Token::Comment)
            | Some(Token::Newline | Token::CarriageReturn) => {
                parser.lexer.next();
                continue;
            }
            Some(Token::Semicolon) => {
                parser.lexer.next();
                // consume any following whitespace/newlines as well
                continue;
            }
            _ => {}
        }
        break;
    }

    parser.lexer.consume(Token::Done)?;

    // Skip whitespace after 'done' before checking for pipe
    parser.lexer.skip_whitespace_and_comments();

    // Check if there's a pipeline after the for loop
    let mut final_command = Command::For(ForLoop {
        variable,
        items,
        body: Block {
            commands: body_commands,
        },
    });

    // If there's a pipe after 'done', parse the pipeline
    if let Some(Token::Pipe) = parser.lexer.peek() {
        // For control flow, we don't need to capture source text
        let dummy_start = 0;
        final_command = parser.parse_pipeline_from_command(final_command, dummy_start)?;
    }

    Ok(final_command)
}

pub fn parse_function(parser: &mut Parser) -> Result<Command, ParserError> {
    parser.lexer.consume(Token::Function)?;
    // Allow whitespace between 'function' and name
    parser.lexer.skip_whitespace_and_comments();

    let name = match parser.lexer.peek() {
        Some(Token::Identifier) => parser.lexer.get_identifier_text()?,
        Some(t) => {
            let (line, col) = parser.lexer.offset_to_line_col(0);
            return Err(ParserError::UnexpectedToken {
                token: t.clone(),
                line,
                col,
            });
        }
        None => return Err(ParserError::UnexpectedEOF),
    };

    // Skip whitespace after name
    parser.lexer.skip_whitespace_and_comments();

    // Parse parameters if present: function name(param1, param2)
    let mut parameters = Vec::new();
    if let Some(Token::ParenOpen) = parser.lexer.peek() {
        // Consume opening parenthesis
        parser.lexer.next();

        // Parse parameters until closing parenthesis
        loop {
            parser.lexer.skip_whitespace_and_comments();

            match parser.lexer.peek() {
                Some(Token::ParenClose) => {
                    parser.lexer.next(); // consume closing parenthesis
                    break;
                }
                Some(Token::Identifier) => {
                    let param = parser.lexer.get_identifier_text()?;
                    parameters.push(param);

                    // Check for comma separator
                    parser.lexer.skip_whitespace_and_comments();
                    if let Some(Token::Comma) = parser.lexer.peek() {
                        parser.lexer.next(); // consume comma
                    } else if let Some(Token::ParenClose) = parser.lexer.peek() {
                        // No comma, must be last parameter
                        continue;
                    } else {
                        // Expect comma or closing parenthesis
                        let (line, col) = parser.lexer.offset_to_line_col(0);
                        return Err(ParserError::UnexpectedToken {
                            token: parser.lexer.peek().unwrap().clone(),
                            line,
                            col,
                        });
                    }
                }
                _ => {
                    let (line, col) = parser.lexer.offset_to_line_col(0);
                    return Err(ParserError::UnexpectedToken {
                        token: parser.lexer.peek().unwrap().clone(),
                        line,
                        col,
                    });
                }
            }
        }

        // Skip whitespace/newlines after parentheses
        while matches!(
            parser.lexer.peek(),
            Some(Token::Space | Token::Tab | Token::Comment | Token::Newline)
        ) {
            parser.lexer.next();
        }
    }

    // Brace-wrapped function body: { ... }
    let body = if let Some(Token::BraceOpen) = parser.lexer.peek() {
        // Consume '{'
        parser.lexer.next();
        // Allow whitespace/newlines
        while matches!(
            parser.lexer.peek(),
            Some(Token::Space | Token::Tab | Token::Comment | Token::Newline)
        ) {
            parser.lexer.next();
        }

        // Parse body commands into a Block
        let mut body_commands = Vec::new();

        // Parse first command
        body_commands.push(parser.parse_command()?);

        // Parse additional commands inside the block
        loop {
            // Skip separators
            while matches!(
                parser.lexer.peek(),
                Some(
                    Token::Space | Token::Tab | Token::Comment | Token::Newline | Token::Semicolon
                )
            ) {
                parser.lexer.next();
            }
            match parser.lexer.peek() {
                Some(Token::BraceClose) | None => break,
                _ => {
                    let pre_pos = parser.lexer.current_position();
                    let command = parser.parse_command()?;
                    body_commands.push(command);
                    if parser.lexer.current_position() == pre_pos {
                        if parser.lexer.next().is_none() {
                            break;
                        }
                    }
                }
            }
        }

        // Expect closing '}'
        parser.lexer.consume(Token::BraceClose)?;
        Block {
            commands: body_commands,
        }
    } else {
        // Fallback: parse next as a single command body
        let command = parser.parse_command()?;
        Block {
            commands: vec![command],
        }
    };

    Ok(Command::Function(Function {
        name,
        parameters,
        body,
    }))
}

pub fn parse_posix_function(parser: &mut Parser) -> Result<Command, ParserError> {
    // Get the function name
    let name = parser.lexer.get_identifier_text()?;

    // Allow whitespace between function name and parentheses
    parser.lexer.skip_whitespace_and_comments();

    // Consume the opening parenthesis
    parser.lexer.consume(Token::ParenOpen)?;

    // Parse parameters if present: name(param1, param2)
    let mut parameters = Vec::new();
    if let Some(Token::ParenClose) = parser.lexer.peek() {
        // No parameters, just consume closing parenthesis
        parser.lexer.next();
    } else {
        // Parse parameters until closing parenthesis
        loop {
            parser.lexer.skip_whitespace_and_comments();

            match parser.lexer.peek() {
                Some(Token::ParenClose) => {
                    parser.lexer.next(); // consume closing parenthesis
                    break;
                }
                Some(Token::Identifier) => {
                    let param = parser.lexer.get_identifier_text()?;
                    parameters.push(param);

                    // Check for comma separator
                    parser.lexer.skip_whitespace_and_comments();
                    if let Some(Token::Comma) = parser.lexer.peek() {
                        parser.lexer.next(); // consume comma
                    } else if let Some(Token::ParenClose) = parser.lexer.peek() {
                        // No comma, must be last parameter
                        continue;
                    } else {
                        // Expect comma or closing parenthesis
                        let (line, col) = parser.lexer.offset_to_line_col(0);
                        return Err(ParserError::UnexpectedToken {
                            token: parser.lexer.peek().unwrap().clone(),
                            line,
                            col,
                        });
                    }
                }
                _ => {
                    let (line, col) = parser.lexer.offset_to_line_col(0);
                    return Err(ParserError::UnexpectedToken {
                        token: parser.lexer.peek().unwrap().clone(),
                        line,
                        col,
                    });
                }
            }
        }
    }

    // Skip whitespace/newlines after parentheses
    while matches!(
        parser.lexer.peek(),
        Some(Token::Space | Token::Tab | Token::Comment | Token::Newline)
    ) {
        parser.lexer.next();
    }

    // Consume the opening brace
    parser.lexer.consume(Token::BraceOpen)?;

    // Allow whitespace/newlines after opening brace
    while matches!(
        parser.lexer.peek(),
        Some(Token::Space | Token::Tab | Token::Comment | Token::Newline)
    ) {
        parser.lexer.next();
    }

    // Parse the function body as a block of commands
    let mut body_commands = Vec::new();

    // Parse commands until we find the closing brace
    loop {
        // Skip separators (but NOT DoubleSemicolon -- that belongs to case statements)
        while matches!(
            parser.lexer.peek(),
            Some(Token::Space | Token::Tab | Token::Comment | Token::Newline | Token::Semicolon)
        ) {
            parser.lexer.next();
        }

        match parser.lexer.peek() {
            Some(Token::BraceClose) => {
                parser.lexer.next(); // consume the closing brace
                break;
            }
            None => {
                return Err(ParserError::UnexpectedEOF);
            }
            _ => {
                // Parse the next command
                let command = parser.parse_command()?;
                body_commands.push(command);
            }
        }
    }

    Ok(Command::Function(Function {
        name,
        parameters,
        body: Block {
            commands: body_commands,
        },
    }))
}

pub fn parse_block(parser: &mut Parser) -> Result<Command, ParserError> {
    // Parse a standalone block: { ... }

    // Consume the opening brace
    parser.lexer.consume(Token::BraceOpen)?;

    // Allow whitespace/newlines after opening brace
    while matches!(
        parser.lexer.peek(),
        Some(Token::Space | Token::Tab | Token::Comment | Token::Newline)
    ) {
        parser.lexer.next();
    }

    // Parse the block body as a list of commands
    let mut body_commands = Vec::new();

    // Parse commands until we find the closing brace
    loop {
        // Skip separators (but NOT DoubleSemicolon -- that belongs to case statements)
        while matches!(
            parser.lexer.peek(),
            Some(Token::Space | Token::Tab | Token::Comment | Token::Newline | Token::Semicolon)
        ) {
            parser.lexer.next();
        }

        match parser.lexer.peek() {
            Some(Token::BraceClose) => {
                parser.lexer.next(); // consume the closing brace
                break;
            }
            None => {
                return Err(ParserError::UnexpectedEOF);
            }
            _ => {
                // Parse the next command
                let command = parser.parse_command()?;
                body_commands.push(command);
            }
        }
    }

    Ok(Command::Block(Block {
        commands: body_commands,
    }))
}

#[allow(dead_code)]
pub fn parse_break_statement(parser: &mut Parser) -> Result<Command, ParserError> {
    parser.lexer.consume(Token::Break)?;

    // Optional argument (loop level)
    let mut level = None;
    // Use INLINE whitespace only (not newlines) so that a newline right after
    // `break` means no level argument.
    parser.lexer.skip_inline_whitespace_and_comments();

    if !parser.lexer.is_eof()
        && !matches!(
            parser.lexer.peek(),
            Some(
                Token::Newline
                    | Token::Semicolon
                    | Token::CarriageReturn
                    | Token::DoubleSemicolon
                    | Token::And
                    | Token::Or
                    | Token::Pipe
            )
        )
    {
        if let Some(Token::Number) = parser.lexer.peek() {
            let level_text = parser.lexer.get_number_text()?;
            level = Some(level_text);
        }
    }

    Ok(Command::Break(level))
}

pub fn parse_continue_statement(parser: &mut Parser) -> Result<Command, ParserError> {
    parser.lexer.consume(Token::Continue)?;

    // Optional argument (loop level)
    let mut level = None;
    // Use INLINE whitespace only (not newlines) so that a newline right after
    // `continue` means no level argument.
    parser.lexer.skip_inline_whitespace_and_comments();

    if !parser.lexer.is_eof()
        && !matches!(
            parser.lexer.peek(),
            Some(
                Token::Newline
                    | Token::Semicolon
                    | Token::CarriageReturn
                    | Token::DoubleSemicolon
                    | Token::And
                    | Token::Or
                    | Token::Pipe
            )
        )
    {
        if let Some(Token::Number) = parser.lexer.peek() {
            let level_text = parser.lexer.get_number_text()?;
            level = Some(level_text);
        }
    }

    Ok(Command::Continue(level))
}

pub fn parse_return_statement(parser: &mut Parser) -> Result<Command, ParserError> {
    parser.lexer.consume(Token::Return)?;

    // Optional return value
    let mut return_value = None;
    // Use INLINE whitespace only (not newlines) so that a newline right after
    // `return` means no return value.  Using skip_whitespace_and_comments would
    // eat the newline and cause the parser to consume the next token (e.g. `fi`
    // from `if ...; then return; fi`) as the return value.
    parser.lexer.skip_inline_whitespace_and_comments();

    if !parser.lexer.is_eof()
        && !matches!(
            parser.lexer.peek(),
            Some(
                Token::Newline
                    | Token::Semicolon
                    | Token::CarriageReturn
                    | Token::DoubleSemicolon
                    | Token::And
                    | Token::Or
                    | Token::Pipe
            )
        )
    {
        // Parse the return value as a word
        return_value = Some(parse_word(&mut parser.lexer)?);
    }

    Ok(Command::Return(return_value))
}

// Placeholder functions - these would need to be implemented based on the actual AST structures
fn parse_arithmetic_expression(parser: &mut Parser) -> Result<Word, ParserError> {
    // Handle arithmetic expressions like $((i + 1))
    // First, consume the opening $(( or $( token
    match parser.lexer.peek() {
        Some(Token::Arithmetic) | Some(Token::ArithmeticEval) => {
            parser.lexer.next(); // consume $(( or $(
        }
        _ => {
            return Err(ParserError::InvalidSyntax(
                "Expected arithmetic expression start".to_string(),
            ));
        }
    }

    let mut expression_parts = Vec::new();
    let mut paren_depth = 2; // (( or $(( contributes 2 opening parens

    loop {
        match parser.lexer.peek() {
            Some(Token::ArithmeticEvalClose) => {
                // ArithmeticEvalClose represents TWO closing parens
                parser.lexer.next();
                paren_depth -= 2;
                if paren_depth <= 0 {
                    break;
                }
                expression_parts.push("))".to_string());
            }
            Some(Token::ParenOpen) => {
                if let Some(text) = parser.lexer.get_current_text() {
                    expression_parts.push(text);
                }
                parser.lexer.next();
                paren_depth += 1;
            }
            Some(Token::ParenClose) => {
                if let Some(text) = parser.lexer.get_current_text() {
                    expression_parts.push(text);
                }
                parser.lexer.next();
                paren_depth -= 1;
                if paren_depth <= 0 {
                    break;
                }
            }
            Some(Token::Arithmetic) | Some(Token::ArithmeticEval) => {
                // Nested (( or $((
                if let Some(text) = parser.lexer.get_current_text() {
                    expression_parts.push(text);
                }
                parser.lexer.next();
                paren_depth += 2;
            }
            Some(Token::Identifier) => {
                // Variable reference like 'i'
                let var_name = parser.lexer.get_identifier_text()?;
                expression_parts.push(var_name);
                parser.lexer.next(); // consume the identifier token
            }
            Some(Token::Number) => {
                // Number like '1'
                let num = parser.lexer.get_number_text()?;
                expression_parts.push(num);
                parser.lexer.next(); // consume the number token
            }
            Some(Token::Plus) => {
                // Plus operator
                parser.lexer.next();
                expression_parts.push("+".to_string());
            }
            Some(Token::Minus) => {
                // Minus operator
                parser.lexer.next();
                expression_parts.push("-".to_string());
            }
            Some(Token::Star) => {
                // Multiplication operator
                parser.lexer.next();
                expression_parts.push("*".to_string());
            }
            Some(Token::Slash) => {
                // Division operator
                parser.lexer.next();
                expression_parts.push("/".to_string());
            }
            Some(Token::Space) | Some(Token::Tab) => {
                // Skip whitespace
                parser.lexer.next();
            }
            Some(Token::Dollar) => {
                // Handle variable references like $i
                parser.lexer.next();
                if let Some(Token::Identifier) = parser.lexer.peek() {
                    let var_name = parser.lexer.get_identifier_text()?;
                    expression_parts.push(format!("${}", var_name));
                } else {
                    return Err(ParserError::InvalidSyntax(
                        "Expected identifier after $ in arithmetic expression".to_string(),
                    ));
                }
            }
            None => {
                return Err(ParserError::UnexpectedEOF);
            }
            _ => {
                // For any other token, just consume it and add its text
                if let Some(text) = parser.lexer.get_current_text() {
                    expression_parts.push(text);
                    parser.lexer.next();
                } else {
                    break;
                }
            }
        }
    }

    let expression = expression_parts.join(" ");

    Ok(Word::arithmetic(ArithmeticExpression {
        expression,
        tokens: vec![], // TODO: Store actual tokens if needed
    }))
}

fn parse_pipeline(parser: &mut Parser) -> Result<Command, ParserError> {
    // For control flow constructs, we only need to parse a single command
    // This is used for test conditions in if statements, not for general pipelines
    parse_simple_command(parser)
}

pub fn parse_simple_command(parser: &mut Parser) -> Result<Command, ParserError> {
    // Skip whitespace and comments at the beginning
    parser.lexer.skip_whitespace_and_comments();

    // Check if this is a test expression first
    if matches!(parser.lexer.peek(), Some(Token::TestBracket)) {
        return parse_test_expression(&mut parser.lexer);
    }

    let mut args = Vec::new();
    let redirects = Vec::new();
    let env_vars = BTreeMap::new();

    // Parse the command name
    let name = match parser.lexer.peek() {
        Some(Token::Identifier) => {
            let name_text = parser.lexer.get_identifier_text()?;
            Word::literal(name_text)
        }
        Some(Token::Local) => {
            parser.lexer.next(); // consume the local token
            Word::literal("local".to_string())
        }
        _ => {
            return Err(ParserError::InvalidSyntax(
                "Expected command name".to_string(),
            ));
        }
    };

    // Parse arguments
    parser.lexer.skip_whitespace_and_comments();
    while let Some(token) = parser.lexer.peek() {
        match token {
            Token::Identifier => {
                // Check if this is a local command with an assignment
                if name.as_literal().unwrap_or("") == "local" {
                    // Parse as an assignment: local var=value
                    let var_name = parser.lexer.get_identifier_text()?;
                    // Check if the next token is an assignment operator
                    if matches!(
                        parser.lexer.peek(),
                        Some(
                            Token::Assign
                                | Token::PlusAssign
                                | Token::MinusAssign
                                | Token::StarAssign
                                | Token::SlashAssign
                                | Token::PercentAssign
                        )
                    ) {
                        // Consume the assignment operator
                        let assignment_op = parser.lexer.peek().cloned().unwrap();
                        match assignment_op {
                            Token::Assign
                            | Token::PlusAssign
                            | Token::MinusAssign
                            | Token::StarAssign
                            | Token::SlashAssign
                            | Token::PercentAssign => {
                                parser.lexer.next();
                            }
                            _ => {
                                return Err(ParserError::InvalidSyntax(
                                    "Expected assignment operator".to_string(),
                                ))
                            }
                        }

                        // Parse the value - handle various cases
                        let value_word = match parser.lexer.peek() {
                            Some(Token::Dollar) => {
                                parser.lexer.next(); // consume $
                                if let Some(Token::Number) = parser.lexer.peek() {
                                    let num = parser.lexer.get_number_text()?;
                                    parser.lexer.next(); // consume the number
                                    Word::Literal(format!("${}", num), None)
                                } else if let Some(Token::Identifier) = parser.lexer.peek() {
                                    let var_name = parser.lexer.get_identifier_text()?;
                                    parser.lexer.next(); // consume the identifier
                                    Word::Literal(format!("${}", var_name), None)
                                } else {
                                    return Err(ParserError::InvalidSyntax(
                                        "Expected number or identifier after $ in local assignment"
                                            .to_string(),
                                    ));
                                }
                            }
                            Some(Token::Identifier) => {
                                let var_name = parser.lexer.get_identifier_text()?;
                                parser.lexer.next(); // consume the identifier
                                Word::Literal(var_name, None)
                            }
                            Some(Token::Number) => {
                                let num = parser.lexer.get_number_text()?;
                                parser.lexer.next(); // consume the number
                                Word::Literal(num, None)
                            }
                            Some(Token::DoubleQuotedString) | Some(Token::SingleQuotedString) => {
                                let str_val = parser.lexer.get_string_text()?;
                                parser.lexer.next(); // consume the string
                                Word::Literal(str_val, None)
                            }
                            _ => {
                                // Fallback to parse_word for other cases
                                parse_word(&mut parser.lexer)?
                            }
                        };

                        // Create a word that represents the assignment
                        let assignment_word = Word::Literal(
                            format!("{}={}", var_name, value_word.as_literal().unwrap_or("")),
                            None,
                        );
                        args.push(assignment_word);
                    } else {
                        // Not an assignment, parse as a regular word
                        // Put the identifier back by creating a word from it
                        let word = Word::Literal(var_name, None);
                        args.push(word);
                    }
                } else {
                    let word = parse_word(&mut parser.lexer)?;
                    args.push(word);
                }
                // Skip whitespace after the word
                parser.lexer.skip_whitespace_and_comments();
            }
            Token::DoubleQuotedString
            | Token::SingleQuotedString
            | Token::Dollar
            | Token::DollarParen
            | Token::BacktickString
            | Token::File
            | Token::Directory
            | Token::Exists
            | Token::Readable
            | Token::Writable
            | Token::Executable
            | Token::Size
            | Token::Symlink => {
                let word = parse_word(&mut parser.lexer)?;
                args.push(word);
                // Skip whitespace after the word
                parser.lexer.skip_whitespace_and_comments();
            }
            _ => break,
        }
    }

    // For now, skip redirects as they're not needed for basic control flow parsing
    // TODO: Implement redirect parsing if needed

    Ok(Command::Simple(SimpleCommand {
        name,
        args,
        redirects,
        env_vars,
        stdout_used: true,
        stderr_used: true,
    }))
}

fn parse_command(parser: &mut Parser) -> Result<Command, ParserError> {
    // Skip whitespace and comments
    parser.lexer.skip_whitespace_and_comments();

    if parser.lexer.is_eof() {
        return Err(ParserError::UnexpectedEOF);
    }

    // Check if this is a test expression
    if matches!(parser.lexer.peek(), Some(Token::TestBracket)) {
        parse_test_expression(&mut parser.lexer)
    } else if matches!(parser.lexer.peek(), Some(Token::Identifier)) {
        // Check if this is a standalone variable assignment: identifier=value
        let mut pos = 1;
        while pos < 10
            && matches!(
                parser.lexer.peek_n(pos),
                Some(Token::Space | Token::Tab | Token::Comment | Token::Newline)
            )
        {
            pos += 1;
        }
        if matches!(
            parser.lexer.peek_n(pos),
            Some(
                Token::Assign
                    | Token::PlusAssign
                    | Token::MinusAssign
                    | Token::StarAssign
                    | Token::SlashAssign
                    | Token::PercentAssign
            )
        ) {
            parse_assignment(parser)
        } else {
            parse_simple_command(parser)
        }
    } else {
        parse_simple_command(parser)
    }
}

fn parse_test_expression(lexer: &mut Lexer) -> Result<Command, ParserError> {
    use crate::ast::{TestExpression, TestModifiers};

    // Consume the opening [
    if !matches!(lexer.peek(), Some(Token::TestBracket)) {
        return Err(ParserError::InvalidSyntax(
            "Expected '[' for test expression".to_string(),
        ));
    }
    lexer.next(); // consume '['

    // Capture the content between [ and ]
    let mut expression_parts = Vec::new();

    loop {
        match lexer.peek() {
            Some(Token::TestBracketClose) => {
                lexer.next(); // consume ']'
                break;
            }
            Some(Token::File) => {
                expression_parts.push("-f".to_string());
                lexer.next();
            }
            Some(Token::Directory) => {
                expression_parts.push("-d".to_string());
                lexer.next();
            }
            Some(Token::Exists) => {
                expression_parts.push("-e".to_string());
                lexer.next();
            }
            Some(Token::Readable) => {
                expression_parts.push("-r".to_string());
                lexer.next();
            }
            Some(Token::Writable) => {
                expression_parts.push("-w".to_string());
                lexer.next();
            }
            Some(Token::Executable) => {
                expression_parts.push("-x".to_string());
                lexer.next();
            }
            Some(Token::Size) => {
                expression_parts.push("-s".to_string());
                lexer.next();
            }
            Some(Token::Symlink) => {
                expression_parts.push("-L".to_string());
                lexer.next();
            }
            Some(Token::Identifier) => {
                expression_parts.push(lexer.get_identifier_text()?);
            }
            Some(Token::DoubleQuotedString) | Some(Token::SingleQuotedString) => {
                expression_parts.push(lexer.get_string_text()?);
            }
            Some(Token::Dollar) => {
                // Handle variable references like $i
                lexer.next(); // consume $
                if let Some(Token::Identifier) = lexer.peek() {
                    let var_name = lexer.get_identifier_text()?;
                    expression_parts.push(format!("${}", var_name));
                } else {
                    return Err(ParserError::InvalidSyntax(
                        "Expected identifier after $ in test expression".to_string(),
                    ));
                }
            }
            Some(Token::DollarHashSimple) => {
                // Handle $# (number of positional parameters)
                expression_parts.push("$#".to_string());
                lexer.next();
            }
            Some(Token::DollarAtSimple) => {
                // Handle $@ (all positional parameters)
                expression_parts.push("$@".to_string());
                lexer.next();
            }
            Some(Token::DollarStarSimple) => {
                // Handle $* (all positional parameters as single word)
                expression_parts.push("$*".to_string());
                lexer.next();
            }
            Some(Token::Number) => {
                expression_parts.push(lexer.get_number_text()?);
            }
            Some(Token::Lt) => {
                expression_parts.push("-lt".to_string());
                lexer.next();
            }
            Some(Token::Le) => {
                expression_parts.push("-le".to_string());
                lexer.next();
            }
            Some(Token::Gt) => {
                expression_parts.push("-gt".to_string());
                lexer.next();
            }
            Some(Token::Ge) => {
                expression_parts.push("-ge".to_string());
                lexer.next();
            }
            Some(Token::Eq) => {
                expression_parts.push("-eq".to_string());
                lexer.next();
            }
            Some(Token::Ne) => {
                expression_parts.push("-ne".to_string());
                lexer.next();
            }
            Some(Token::Equality) => {
                expression_parts.push("==".to_string());
                lexer.next();
            }
            Some(Token::Assign) => {
                expression_parts.push("=".to_string());
                lexer.next();
            }
            Some(Token::RegexMatch) => {
                expression_parts.push("=~".to_string());
                lexer.next();
            }
            Some(Token::Star) => {
                expression_parts.push("*".to_string());
                lexer.next();
            }
            Some(Token::Dot) => {
                expression_parts.push(".".to_string());
                lexer.next();
            }
            Some(Token::Bang) => {
                expression_parts.push("!".to_string());
                lexer.next();
            }
            Some(Token::ParenOpen) => {
                expression_parts.push("(".to_string());
                lexer.next();
            }
            Some(Token::ParenClose) => {
                expression_parts.push(")".to_string());
                lexer.next();
            }
            Some(Token::TestBracket) => {
                expression_parts.push("[".to_string());
                lexer.next();
                // Read content until TestBracketClose
                loop {
                    match lexer.peek() {
                        Some(Token::TestBracketClose) => {
                            expression_parts.push("]".to_string());
                            lexer.next();
                            break;
                        }
                        _ => {
                            if let Some(text) = lexer.get_current_text() {
                                expression_parts.push(text);
                            }
                            lexer.next();
                        }
                    }
                }
            }
            Some(Token::Caret) => {
                expression_parts.push("^".to_string());
                lexer.next();
            }
            Some(Token::Plus) => {
                expression_parts.push("+".to_string());
                lexer.next();
            }
            Some(Token::Escape)
            | Some(Token::EscapedDoubleQuote)
            | Some(Token::EscapedSingleQuote)
            | Some(Token::EscapedBacktick) => {
                expression_parts.push("\\".to_string());
                lexer.next();
            }
            Some(Token::Arithmetic) | Some(Token::ArithmeticEval) => {
                // Handle $(( expr )) or (( expr )) arithmetic inside test expression
                lexer.next(); // consume $(( or ((
                let mut arith = String::new();
                let mut depth = 2usize;
                loop {
                    match lexer.peek() {
                        Some(Token::ArithmeticEvalClose) => {
                            lexer.next();
                            depth -= 2;
                            if depth <= 0 {
                                break;
                            }
                            arith.push_str("))");
                        }
                        Some(Token::ParenOpen) => {
                            if let Some(text) = lexer.get_current_text() {
                                arith.push_str(&text);
                            }
                            lexer.next();
                            depth += 1;
                        }
                        Some(Token::ParenClose) => {
                            if let Some(text) = lexer.get_current_text() {
                                arith.push_str(&text);
                            }
                            lexer.next();
                            depth -= 1;
                            if depth <= 0 {
                                break;
                            }
                        }
                        Some(Token::Arithmetic) | Some(Token::ArithmeticEval) => {
                            lexer.next();
                            depth += 2;
                            arith.push_str("$((");
                        }
                        None => break,
                        _ => {
                            if let Some(text) = lexer.get_current_text() {
                                arith.push_str(&text);
                            }
                            lexer.next();
                        }
                    }
                }
                expression_parts.push(format!("$(({}))", arith));
            }
            Some(Token::Slash) => {
                expression_parts.push("/".to_string());
                lexer.next();
            }
            Some(Token::Space) | Some(Token::Tab) => {
                lexer.next(); // skip whitespace
            }
            // Handle redirect tokens inside test expressions as literal characters
            Some(Token::RedirectIn)
            | Some(Token::RedirectOut)
            | Some(Token::RedirectAppend)
            | Some(Token::RedirectInOut)
            | Some(Token::RedirectAll)
            | Some(Token::RedirectAllAppend)
            | Some(Token::RedirectInErr)
            | Some(Token::RedirectOutErr)
            | Some(Token::RedirectOutClobber) => {
                let text = lexer.get_raw_token_text().unwrap_or_default();
                expression_parts.push(text);
            }
            // Handle missing test operator tokens
            Some(Token::Socket) => {
                expression_parts.push("-S".to_string());
                lexer.next();
            }
            Some(Token::SymlinkH) => {
                expression_parts.push("-h".to_string());
                lexer.next();
            }
            Some(Token::PipeFile) => {
                expression_parts.push("-p".to_string());
                lexer.next();
            }
            Some(Token::Block) => {
                expression_parts.push("-b".to_string());
                lexer.next();
            }
            Some(Token::Character) => {
                expression_parts.push("-c".to_string());
                lexer.next();
            }
            Some(Token::SetGid) => {
                expression_parts.push("-g".to_string());
                lexer.next();
            }
            Some(Token::Sticky) => {
                expression_parts.push("-k".to_string());
                lexer.next();
            }
            Some(Token::SetUid) => {
                expression_parts.push("-u".to_string());
                lexer.next();
            }
            Some(Token::Owned) => {
                expression_parts.push("-O".to_string());
                lexer.next();
            }
            Some(Token::GroupOwned) => {
                expression_parts.push("-G".to_string());
                lexer.next();
            }
            Some(Token::Modified) => {
                expression_parts.push("-N".to_string());
                lexer.next();
            }
            Some(Token::NewerThan) => {
                expression_parts.push("-nt".to_string());
                lexer.next();
            }
            Some(Token::OlderThan) => {
                expression_parts.push("-ot".to_string());
                lexer.next();
            }
            Some(Token::SameFile) => {
                expression_parts.push("-ef".to_string());
                lexer.next();
            }
            Some(Token::NonZero) => {
                expression_parts.push("-n".to_string());
                lexer.next();
            }
            Some(Token::Zero) => {
                expression_parts.push("-z".to_string());
                lexer.next();
            }
            Some(Token::At) => {
                expression_parts.push("@".to_string());
                lexer.next();
            }
            None => {
                return Err(ParserError::InvalidSyntax(
                    "Unexpected end of input in test expression".to_string(),
                ));
            }
            _ => {
                return Err(ParserError::InvalidSyntax(
                    "Unexpected token in test expression".to_string(),
                ));
            }
        }
    }

    let expression = expression_parts.join(" ");

    Ok(Command::TestExpression(TestExpression {
        expression,
        modifiers: TestModifiers {
            extglob: false,
            nocasematch: false,
            globstar: false,
            nullglob: false,
            failglob: false,
            dotglob: false,
            // `[[ ]]` (this site — the double-bracket parser in
            // control_flow.rs) vs `[ ]` (commands.rs) — the A1 test Call
            // carries the style as a trailing tag arg.
            double: true,
        },
    }))
}

fn parse_assignment(parser: &mut Parser) -> Result<Command, ParserError> {
    // Parse a standalone assignment like: var=value or var=$((expr))
    let var_name = parser.lexer.get_identifier_text()?;

    // Skip whitespace before assignment operator
    parser.lexer.skip_whitespace_and_comments();

    // Consume the assignment operator
    let _operator = parser.lexer.next();

    // Skip whitespace after assignment operator
    parser.lexer.skip_whitespace_and_comments();

    // Parse the value
    let value = parse_word(&mut parser.lexer)?;

    // Create a simple command that represents the assignment
    let mut env_vars = BTreeMap::new();
    env_vars.insert(var_name.clone(), value);

    Ok(Command::Simple(SimpleCommand {
        name: Word::literal("assignment".to_string()), // Placeholder name
        args: Vec::new(),
        redirects: Vec::new(),
        env_vars,
        stdout_used: true,
        stderr_used: true,
    }))
}

/// `select NAME in WORD…; do BODY; done` — bash's menu loop, DESUGARED at
/// parse time into core AST nodes (while / if / test / printf / read /
/// assignment), so every backend gets equivalent shIR and no new node
/// type is needed. This is the shared-core route: the ESTree path never
/// sees a parsed `select` (its eval payloads reach the JS runtime as
/// verbatim text), so the desugar only lifts the non-estree backends —
/// whose Perl eval-inliner RE-PARSES the payload with this same parser
/// (parse-eval-multiline's `select select_result; do …` defined no
/// function, so `type doselect` printed nothing).
///
/// Semantics measured against bash 5 on this box:
///   * a non-empty reply sets REPLY, and NAME to the word whose NUMBER
///     matches — numeric, not string: `01` selects word 1; anything else
///     (a word, an out-of-range number) sets NAME to the empty string;
///   * an EMPTY line re-prompts WITHOUT running the body;
///   * EOF prints "\n" to stdout and ends the loop.
/// Known deviations, both deliberate:
///   * the numbered menu and the `$PS3` prompt are NOT emitted — they go
///     to stderr in bash, and this generator's stderr story is currently
///     unusable for it (measured: `printf … >&2` falls to a bash -c
///     shell-out, which the check_qx gate rejects, and `echo … >&2`
///     lands in the fd-dup arm that opens STDERR OVER STDOUT — the write
///     goes to STDOUT, corrupting program output). Nothing compares
///     stderr, so equivalence is unaffected; the menu can be added once
///     `>&2` dups correctly.
///   * after EOF termination the loop's exit STATUS is 0 here and 1 in
///     bash (the failed read's status); `break` cannot carry a status.
///
/// The no-`in` form (`select NAME; do` — the items are the positional
/// parameters) is deliberately NOT desugared: the item count is dynamic,
/// so the number→word mapping cannot be built statically — the
/// dispatcher guard leaves it on the pre-existing parse path
/// (refuse > guess).
pub fn parse_select_loop(parser: &mut Parser) -> Result<Command, ParserError> {
    let lit = |s: &str| Word::Literal(s.to_string(), None);
    let simple = |name: &str, args: Vec<Word>, redirects: Vec<Redirect>| {
        Command::Simple(SimpleCommand {
            name: lit(name),
            args,
            redirects,
            env_vars: BTreeMap::new(),
            stdout_used: true,
            stderr_used: true,
        })
    };
    // `[ … ]` conditions — the TestExpression shape the parser itself
    // produces for source brackets, which every renderer lowers NATIVELY
    // over the live variables (a `test` SimpleCommand instead routes the
    // operands through the $ENV export slots and breaks: measured
    // `$ENV{ENV}{REPLY}` mangled text and an always-empty read).
    let test_expr = |expression: &str| {
        Command::TestExpression(TestExpression {
            expression: expression.to_string(),
            modifiers: TestModifiers {
                extglob: false,
                nocasematch: false,
                globstar: false,
                nullglob: false,
                failglob: false,
                dotglob: false,
                double: false,
            },
        })
    };

    parser.lexer.consume(Token::Select)?;
    parser.lexer.skip_whitespace_and_comments();
    let name = match parser.lexer.peek() {
        Some(Token::Identifier) => parser.lexer.get_identifier_text()?,
        Some(t) => {
            return Err(ParserError::UnexpectedToken {
                token: t.clone(),
                line: 1,
                col: 1,
            })
        }
        None => return Err(ParserError::UnexpectedEOF),
    };
    parser.lexer.skip_whitespace_and_comments();
    // The dispatcher only routes the `in` form here (see its guard).
    parser.lexer.consume(Token::In)?;
    parser.lexer.skip_whitespace_and_comments();
    let items = parse_word_list(parser)?;
    // Optional separator before `do`.
    while matches!(
        parser.lexer.peek(),
        Some(Token::Space | Token::Tab | Token::Comment | Token::CarriageReturn)
    ) {
        parser.lexer.next();
    }
    if matches!(
        parser.lexer.peek(),
        Some(Token::Semicolon) | Some(Token::Newline) | Some(Token::CarriageReturn)
    ) {
        parser.lexer.next();
    }
    while matches!(
        parser.lexer.peek(),
        Some(Token::Space | Token::Tab | Token::Comment | Token::Newline | Token::CarriageReturn)
    ) {
        parser.lexer.next();
    }
    parser.lexer.consume(Token::Do)?;
    while matches!(
        parser.lexer.peek(),
        Some(Token::Space | Token::Tab | Token::Comment | Token::Newline | Token::CarriageReturn)
    ) {
        parser.lexer.next();
    }
    // Body commands until `done` (same loop shape as the for-loop parser).
    let mut body_commands = Vec::new();
    loop {
        while matches!(
            parser.lexer.peek(),
            Some(
                Token::Space
                    | Token::Tab
                    | Token::Comment
                    | Token::Newline
                    | Token::CarriageReturn
                    | Token::Semicolon
            )
        ) {
            parser.lexer.next();
        }
        if matches!(parser.lexer.peek(), Some(Token::Done) | None) {
            break;
        }
        let pre_pos = parser.lexer.current_position();
        let command = parser.parse_command()?;
        body_commands.push(command);
        if parser.lexer.current_position() == pre_pos && parser.lexer.next().is_none() {
            break;
        }
    }
    while matches!(
        parser.lexer.peek(),
        Some(
            Token::Space
                | Token::Tab
                | Token::Comment
                | Token::Newline
                | Token::CarriageReturn
                | Token::Semicolon
        )
    ) {
        parser.lexer.next();
    }
    parser.lexer.consume(Token::Done)?;

    // ── the desugar ────────────────────────────────────────────────
    // (bash's numbered menu + PS3 prompt are stderr-only and deliberately
    // not emitted — see the deviations note above.)
    //
    // The reply is read into a PRIVATE variable, not straight into REPLY:
    // REPLY is a bash reserved name, so the `read` builtin's assignment
    // renders as a plain `$REPLY = …` while every other use of the name
    // (assignments, tests, interpolations) renders the env-backed
    // `$ENV{REPLY}` — reading directly into REPLY wrote one and read the
    // other, and the loop never saw its own input. `REPLY=<temp>` uses
    // the normal assignment path, which renders the env-backed form the
    // body's `$REPLY` reads also use.
    static SELECT_N: std::sync::atomic::AtomicUsize =
        std::sync::atomic::AtomicUsize::new(0);
    let reply_tmp = format!(
        "__sh_sel_r{}",
        SELECT_N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    );

    // NAME = "" then one numeric comparison per item: `-eq` (not `=`)
    // because bash selects by NUMBER — `01` selects word 1, and a
    // non-numeric reply makes the comparison fail exactly like bash's
    // arithmetic parse of the reply. The comparisons read the private
    // reply variable (a plain, live Perl scalar).
    let mut then_commands = vec![
        Command::Assignment(Assignment {
            variable: "REPLY".to_string(),
            value: Word::Variable(reply_tmp.clone(), true, None),
            operator: AssignmentOperator::Assign,
        }),
        Command::Assignment(Assignment {
            variable: name.clone(),
            value: lit(""),
            operator: AssignmentOperator::Assign,
        }),
    ];
    for (i, w) in items.iter().enumerate() {
        then_commands.push(Command::If(IfStatement {
            condition: Box::new(test_expr(&format!("\"${reply_tmp}\" -eq {}", i + 1))),
            then_branch: Box::new(Command::Block(Block {
                commands: vec![Command::Assignment(Assignment {
                    variable: name.clone(),
                    value: w.clone(),
                    operator: AssignmentOperator::Assign,
                })],
            })),
            else_branch: None,
        }));
    }
    then_commands.extend(body_commands);

    Ok(Command::While(WhileLoop {
        condition: Box::new(simple("true", vec![], vec![])),
        body: Block {
            commands: vec![
                // read a reply; EOF ends the loop (after bash's "\n")
                Command::If(IfStatement {
                    condition: Box::new(simple(
                        "read",
                        vec![lit("-r"), lit(&reply_tmp)],
                        vec![],
                    )),
                    then_branch: Box::new(Command::If(IfStatement {
                        condition: Box::new(test_expr(&format!("-n \"${reply_tmp}\""))),
                        then_branch: Box::new(Command::Block(Block { commands: then_commands })),
                        else_branch: None,
                    })),
                    else_branch: Some(Box::new(Command::Block(Block {
                        commands: vec![
                            simple("printf", vec![lit("\\n")], vec![]),
                            Command::Break(None),
                        ],
                    }))),
                }),
            ],
        },
        is_until: false,
    }))
}
