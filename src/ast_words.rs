/// Represents parameter expansion operations like ${var:-default}
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct ParameterExpansion {
    pub variable: String,
    pub operator: ParameterExpansionOperator,
    pub is_mutable: bool,
}

impl std::fmt::Display for ParameterExpansion {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.operator {
            ParameterExpansionOperator::None => write!(f, "${{{}}}", self.variable),
            ParameterExpansionOperator::UppercaseAll => write!(f, "${{{0}^^}}", self.variable),
            ParameterExpansionOperator::LowercaseAll => write!(f, "${{{0},,}}", self.variable),
            ParameterExpansionOperator::UppercaseFirst => write!(f, "${{{0}^}}", self.variable),
            ParameterExpansionOperator::LowercaseFirst => write!(f, "${{{0},}}", self.variable),
            ParameterExpansionOperator::RemoveLongestPrefix(pattern) => {
                write!(f, "${{{0}##{1}}}", self.variable, pattern)
            }
            ParameterExpansionOperator::RemoveShortestPrefix(pattern) => {
                write!(f, "${{{0}#{1}}}", self.variable, pattern)
            }
            ParameterExpansionOperator::RemoveLongestSuffix(pattern) => {
                write!(f, "${{{0}%%{1}}}", self.variable, pattern)
            }
            ParameterExpansionOperator::RemoveShortestSuffix(pattern) => {
                write!(f, "${{{0}%{1}}}", self.variable, pattern)
            }
            ParameterExpansionOperator::SubstituteFirst(pattern, replacement) => {
                write!(f, "${{{0}/{1}/{2}}}", self.variable, pattern, replacement)
            }
            ParameterExpansionOperator::SubstituteAll(pattern, replacement) => {
                write!(f, "${{{0}//{1}/{2}}}", self.variable, pattern, replacement)
            }
            ParameterExpansionOperator::DefaultValue(default) => {
                write!(f, "${{{0}-{1}}}", self.variable, default)
            }
            ParameterExpansionOperator::DefaultValueNonEmpty(default) => {
                write!(f, "${{{0}:-{1}}}", self.variable, default)
            }
            ParameterExpansionOperator::AssignDefault(default) => {
                write!(f, "${{{0}={1}}}", self.variable, default)
            }
            ParameterExpansionOperator::AssignDefaultNonEmpty(default) => {
                write!(f, "${{{0}:={1}}}", self.variable, default)
            }
            ParameterExpansionOperator::ErrorIfUnset(error) => {
                write!(f, "${{{0}:?{1}}}", self.variable, error)
            }
            ParameterExpansionOperator::UseAlternative(word, need_nonempty) => {
                write!(
                    f,
                    "${{{0}{1}{2}}}",
                    self.variable,
                    if *need_nonempty { ":+" } else { "+" },
                    word
                )
            }
            ParameterExpansionOperator::BadSubstitution => {
                write!(f, "${{{0}}}", self.variable)
            }
            ParameterExpansionOperator::Basename => write!(f, "${{{0}##*/}}", self.variable),
            ParameterExpansionOperator::Dirname => write!(f, "${{{0}%/*}}", self.variable),
            ParameterExpansionOperator::ArraySlice(offset, length) => {
                // `${arr[@]}` is parsed as ArraySlice("@", None); slices with a
                // real offset render as `${arr[@]:off}` / `${arr[@]:off:len}`.
                if offset == "@" || offset == "*" {
                    write!(f, "${{{}[{}]}}", self.variable, offset)
                } else if let Some(length_str) = length {
                    write!(f, "${{{}[@]:{}:{}}}", self.variable, offset, length_str)
                } else {
                    write!(f, "${{{}[@]:{}}}", self.variable, offset)
                }
            }
            ParameterExpansionOperator::ZshFlags(flags, sep) => match sep {
                Some(s) => write!(f, "${{({}:{}:)}}{}", flags, s, self.variable),
                None => write!(f, "${{({})}}{}", flags, self.variable),
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub enum ParameterExpansionOperator {
    // No operator (simple variable reference)
    None,

    // Case modification
    UppercaseAll,   // ^^
    LowercaseAll,   // ,,
    UppercaseFirst, // ^
    LowercaseFirst, // ,

    // Substring removal
    RemoveLongestPrefix(String),  // ##pattern
    RemoveShortestPrefix(String), // #pattern
    RemoveLongestSuffix(String),  // %%pattern
    RemoveShortestSuffix(String), // %pattern

    // Pattern substitution
    SubstituteFirst(String, String), // /pattern/replacement (first match)
    SubstituteAll(String, String),  // //pattern/replacement

    // Default values. The bare and colon forms are DISTINCT: `${v-d}`
    // substitutes d only when v is UNSET, `${v:-d}` also when v is set to
    // the empty string. The parser used to map both to `DefaultValue`, so
    // a set-but-empty v took the default in every backend.
    DefaultValue(String),         // -default
    DefaultValueNonEmpty(String), // :-default
    AssignDefault(String),         // =default
    AssignDefaultNonEmpty(String), // :=default
    ErrorIfUnset(String),          // :?error / ?error

    // The "is it set" test, whose result is a WORD rather than the
    // variable's value: `${v+w}` substitutes `w` when `v` is SET, and
    // `${v:+w}` substitutes `w` when `v` is set AND NON-EMPTY. Both
    // substitute the EMPTY string otherwise. Distinct from
    // `DefaultValue`, which substitutes the VARIABLE when set-and-
    // non-empty — `${v:-w}` yields `v`, never `w`, so reusing that arm
    // (as the renderer did before this variant existed) printed `w` for
    // an unset `v` and inverted the test.
    //
    // The bool is the non-empty requirement: `false` for `${v+w}` (any
    // set value, including the empty string, passes), `true` for
    // `${v:+w}`.
    UseAlternative(String, bool), // +word / :+word

    // Invalid ${...} content (e.g. `${arr[1]>2}`) — bash prints "bad
    // substitution", skips the whole command (status 1), keeps going.
    BadSubstitution,

    // Path manipulation
    Basename, // ##*/
    Dirname,  // %/*

    // Array slice operations
    ArraySlice(String, Option<String>), // :offset or :start:length

    // zsh parameter-expansion flag prefix (core request
    // zsh-sh-go-20260815-000728): `${(flags)var}` / `${(flag:sep:)var}`
    // and the subscript search flags `${arr[(i)pat]}` / `[(I)]` /
    // `[(k)]` / `[(r)]`. `flags` is the raw flag-name text (e.g. "f",
    // "s", "j", "U", "t", "i" — combos like "fU" allowed); `sep` is
    // the separator (s/j prefix forms) or the subscript search pattern.
    // Real bash rejects `${(...)` ("bad substitution"), so no bash
    // shape can produce this variant. Lowers to `param("", name,
    // flags[, sep])` — the flag rides the `a`/`b` slots.
    ZshFlags(String, Option<String>),
}

/// Represents arithmetic expressions
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct ArithmeticExpression {
    pub expression: String,
    pub tokens: Vec<ArithmeticToken>,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub enum ArithmeticToken {
    Number(String),
    Variable(String),
    Operator(String),
    ParenOpen,
    ParenClose,
}

/// Represents brace expansion like {a,b,c} or {1..10}
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct BraceExpansion {
    pub prefix: Option<String>,
    pub items: Vec<BraceItem>,
    pub suffix: Option<String>,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[allow(dead_code)]
pub enum BraceItem {
    Literal(String),
    Range(BraceRange),
    Sequence(Vec<String>),
    Nested(Box<BraceExpansion>),
    Compound(Vec<BraceItem>),
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct BraceRange {
    pub start: String,
    pub end: String,
    pub step: Option<String>,
    pub format: Option<String>,
}

/// Represents string interpolation with embedded variables and expansions
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct StringInterpolation {
    pub parts: Vec<StringPart>,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[allow(dead_code)]
pub enum StringPart {
    Literal(String),
    Variable(String),
    ParameterExpansion(ParameterExpansion),
    MapAccess(String, String),                  // map_name, key
    MapKeys(String),                            // !map[@] -> get keys of associative array
    MapLength(String),                          // #arr[@] -> get length of array
    ArraySlice(String, String, Option<String>), // array_name, offset, optional_length
    Arithmetic(ArithmeticExpression),
    CommandSubstitution(Box<crate::ast::Command>),
}

/// Space-joined Display of a Word list (Word::Array elements render as
/// `name=(a b c)`).
pub fn word_list_text(elements: &[Word]) -> String {
    elements
        .iter()
        .map(|e| e.to_string())
        .collect::<Vec<_>>()
        .join(" ")
}

/// Represents a word in the shell language (literal, variable, expansion, etc.)
/// This is the AST version - pure syntax without analysis information
/// The Option<()> field is reserved for future MIR annotations
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub enum Word {
    Literal(String, Option<()>),
    Variable(String, bool, Option<()>), // variable_name, is_mutable, annotations
    ParameterExpansion(ParameterExpansion, Option<()>),
    Array(String, Vec<Word>, Option<()>), // array_name, elements, annotations
    MapAccess(String, String, Option<()>), // map_name, key, annotations
    MapKeys(String, Option<()>),          // !map[@] -> get keys of associative array, annotations
    MapLength(String, Option<()>),        // #arr[@] -> get length of array, annotations
    ArraySlice(String, String, Option<String>, Option<()>), // array_name, offset, optional_length, annotations
    Arithmetic(ArithmeticExpression, Option<()>),
    BraceExpansion(BraceExpansion, Option<()>),
    CommandSubstitution(Box<crate::ast::Command>, Option<()>),
    StringInterpolation(StringInterpolation, Option<()>),
}

impl std::fmt::Display for Word {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Word::Literal(s, _) => write!(f, "{}", s),
            Word::Variable(var, _, _) => write!(f, "${}", var),
            Word::ParameterExpansion(pe, _) => {
                // Delegate to ParameterExpansion's own Display impl which
                // produces correct shell syntax (e.g., ${0##*/} not ${0}##*/).
                write!(f, "{}", pe)
            }
            Word::Array(name, elements, _) => write!(f, "{}=({})", name, word_list_text(elements)),
            Word::MapAccess(map_name, key, _) => write!(f, "{}[{}]", map_name, key),
            Word::MapKeys(map_name, _) => write!(f, "!{}[@]", map_name),
            Word::MapLength(map_name, _) => write!(f, "#{}[@]", map_name),
            Word::ArraySlice(array_name, offset, length, _) => {
                // A face-carrying name (`a[*]` — see the StringPart arm)
                // must not get a second subscript.
                let face = if array_name.ends_with("[@]") || array_name.ends_with("[*]") {
                    ""
                } else {
                    "[@]"
                };
                if let Some(length_str) = length {
                    write!(f, "${{{array_name}}}{face}:{offset}:{length_str}")
                } else {
                    write!(f, "${{{array_name}}}{face}:{offset}")
                }
            }
            Word::Arithmetic(expr, _) => write!(f, "{}", expr.expression),
            Word::BraceExpansion(expansion, _) => {
                let mut result = String::new();
                if let Some(ref prefix) = expansion.prefix {
                    result.push_str(prefix);
                }
                for (i, item) in expansion.items.iter().enumerate() {
                    if i > 0 {
                        result.push(',');
                    }
                    match item {
                        BraceItem::Literal(s) => result.push_str(s),
                        BraceItem::Range(range) => {
                            result.push_str(&range.start);
                            result.push_str("..");
                            result.push_str(&range.end);
                            if let Some(ref step) = range.step {
                                result.push_str("..");
                                result.push_str(step);
                            }
                        }
                        BraceItem::Sequence(seq) => {
                            result.push_str(&seq.join(","));
                        }
                        BraceItem::Nested(nested) => {
                            result.push('{');
                            result.push_str(&format_brace_items(&nested.items));
                            result.push('}');
                        }
                        BraceItem::Compound(items) => {
                            result.push_str(&format_brace_items(items));
                        }
                    }
                }
                if let Some(ref suffix) = expansion.suffix {
                    result.push_str(suffix);
                }
                write!(f, "{{{}}}", result)
            }
            Word::CommandSubstitution(_, _) => write!(f, "$(...)"),
            Word::StringInterpolation(interp, _) => {
                let mut result = String::new();
                for part in &interp.parts {
                    match part {
                        StringPart::Literal(s) => result.push_str(s),
                        StringPart::Variable(var) => result.push_str(&format!("${}", var)),
                        StringPart::ParameterExpansion(pe) => match &pe.operator {
                            ParameterExpansionOperator::ZshFlags(flags, pat) => {
                                result.push_str(&format!("${{{}}}{}{}", pe.variable, flags, pat.as_deref().unwrap_or("")))
                            }
                            ParameterExpansionOperator::None => {
                                result.push_str(&format!("${{{}}}", pe.variable))
                            }
                            ParameterExpansionOperator::UppercaseAll => {
                                result.push_str(&format!("${{{}}}", pe.variable))
                            }
                            ParameterExpansionOperator::LowercaseAll => {
                                result.push_str(&format!("${{{}}}", pe.variable))
                            }
                            ParameterExpansionOperator::UppercaseFirst => {
                                result.push_str(&format!("${{{}}}", pe.variable))
                            }
                            ParameterExpansionOperator::LowercaseFirst => {
                                result.push_str(&format!("${{{}}}", pe.variable))
                            }
                            ParameterExpansionOperator::RemoveLongestPrefix(pattern) => {
                                result.push_str(&format!("${{{}}}##{}", pe.variable, pattern))
                            }
                            ParameterExpansionOperator::RemoveShortestPrefix(pattern) => {
                                result.push_str(&format!("${{{}}}#{}", pe.variable, pattern))
                            }
                            ParameterExpansionOperator::RemoveLongestSuffix(pattern) => {
                                result.push_str(&format!("${{{}}}%%{}", pe.variable, pattern))
                            }
                            ParameterExpansionOperator::RemoveShortestSuffix(pattern) => {
                                result.push_str(&format!("${{{}}}%{}", pe.variable, pattern))
                            }
                            ParameterExpansionOperator::SubstituteFirst(pattern, replacement) => {
                                result.push_str(&format!(
                                    "${{{}}}/{}/{}",
                                    pe.variable, pattern, replacement
                                ))
                            }
                            ParameterExpansionOperator::SubstituteAll(pattern, replacement) => {
                                result.push_str(&format!(
                                    "${{{}}}//{}/{}",
                                    pe.variable, pattern, replacement
                                ))
                            }
                            ParameterExpansionOperator::DefaultValue(default) => {
                                result.push_str(&format!("${{{}}}-{}", pe.variable, default))
                            }
                            ParameterExpansionOperator::DefaultValueNonEmpty(default) => {
                                result.push_str(&format!("${{{}}}:-{}", pe.variable, default))
                            }
                            ParameterExpansionOperator::AssignDefault(default) => {
                                result.push_str(&format!("${{{}}}={}", pe.variable, default))
                            }
                            ParameterExpansionOperator::AssignDefaultNonEmpty(default) => {
                                result.push_str(&format!("${{{}}}:={}", pe.variable, default))
                            }
                            ParameterExpansionOperator::ErrorIfUnset(error) => {
                                result.push_str(&format!("${{{}}}:?{}", pe.variable, error))
                            }
                            ParameterExpansionOperator::UseAlternative(word, need_nonempty) => {
                                result.push_str(&format!(
                                    "${{{}}}{}{}",
                                    pe.variable,
                                    if *need_nonempty { ":+" } else { "+" },
                                    word
                                ))
                            }
                            ParameterExpansionOperator::BadSubstitution => {
                                result.push_str(&format!("${{{}}}", pe.variable))
                            }
                            ParameterExpansionOperator::Basename => {
                                result.push_str(&format!("${{{}}}##*/", pe.variable))
                            }
                            ParameterExpansionOperator::Dirname => {
                                result.push_str(&format!("${{{}}}%/*", pe.variable))
                            }
                            ParameterExpansionOperator::ArraySlice(offset, length) => {
                                if offset == "@" || offset == "*" {
                                    result.push_str(&format!("${{{}[{}]}}", pe.variable, offset))
                                } else if let Some(length_str) = length {
                                    result.push_str(&format!(
                                        "${{{}[@]:{}:{}}}",
                                        pe.variable, offset, length_str
                                    ))
                                } else {
                                    result.push_str(&format!("${{{}[@]:{}}}", pe.variable, offset))
                                }
                            }
                            ParameterExpansionOperator::ZshFlags(flags, sep) => match sep {
                                Some(s) => result.push_str(&format!(
                                    "${{({}:{}:)}}{}",
                                    flags, s, pe.variable
                                )),
                                None => result.push_str(&format!("${{({})}}{}", flags, pe.variable)),
                            },
                        },
                        StringPart::MapAccess(map_name, key) => {
                            result.push_str(&format!("{}[{}]", map_name, key))
                        }
                        StringPart::MapKeys(map_name) => {
                            result.push_str(&format!("!{}[@]", map_name))
                        }
                        StringPart::MapLength(map_name) => {
                            result.push_str(&format!("#{}[@]", map_name))
                        }
                        StringPart::ArraySlice(array_name, offset, length) => {
                            // A name that already carries the FACE (the star
                            // slice parses as `a[*]` so the renderer can join
                            // on IFS[0]) must not be subscripted again —
                            // `${a[*][*]:1:2}`.  A bare name keeps `[@]`,
                            // which is what it has always meant.
                            let face = if array_name.ends_with("[@]")
                                || array_name.ends_with("[*]")
                            {
                                array_name.clone()
                            } else {
                                format!("{array_name}[@]")
                            };
                            if let Some(length_str) = length {
                                result.push_str(&format!(
                                    "${{{face}:{offset}:{length_str}}}"
                                ));
                            } else {
                                result.push_str(&format!("${{{face}:{offset}}}"));
                            }
                        }
                        StringPart::Arithmetic(expr) => result.push_str(&expr.expression),
                        StringPart::CommandSubstitution(_) => result.push_str("$(...)"),
                    }
                }
                write!(f, "{}", result)
            }
        }
    }
}

fn format_brace_items(items: &[BraceItem]) -> String {
    let mut result = String::new();
    for (i, item) in items.iter().enumerate() {
        if i > 0 {
            result.push(',');
        }
        match item {
            BraceItem::Literal(s) => result.push_str(s),
            BraceItem::Range(range) => {
                result.push_str(&range.start);
                result.push_str("..");
                result.push_str(&range.end);
                if let Some(ref step) = range.step {
                    result.push_str("..");
                    result.push_str(step);
                }
            }
            BraceItem::Sequence(seq) => {
                result.push_str(&seq.join(","));
            }
            BraceItem::Nested(nested) => {
                result.push('{');
                result.push_str(&format_brace_items(&nested.items));
                result.push('}');
            }
            BraceItem::Compound(items) => {
                result.push_str(&format_brace_items(items));
            }
        }
    }
    result
}

impl Word {
    /// Create a literal word
    pub fn literal(s: String) -> Self {
        Word::Literal(s, None)
    }

    /// Create a variable word
    pub fn variable(name: String) -> Self {
        Word::Variable(name, false, None)
    }

    /// Create a parameter expansion word
    pub fn parameter_expansion(pe: ParameterExpansion) -> Self {
        Word::ParameterExpansion(pe, None)
    }

    /// Create an array word
    pub fn array(name: String, elements: Vec<Word>) -> Self {
        Word::Array(name, elements, None)
    }

    /// Create a map access word
    pub fn map_access(map_name: String, key: String) -> Self {
        Word::MapAccess(map_name, key, None)
    }

    /// Create a map keys word
    pub fn map_keys(map_name: String) -> Self {
        Word::MapKeys(map_name, None)
    }

    /// Create a map length word
    pub fn map_length(map_name: String) -> Self {
        Word::MapLength(map_name, None)
    }

    /// Create an array slice word
    pub fn array_slice(array_name: String, offset: String, length: Option<String>) -> Self {
        Word::ArraySlice(array_name, offset, length, None)
    }

    /// Create an arithmetic word
    pub fn arithmetic(expr: ArithmeticExpression) -> Self {
        Word::Arithmetic(expr, None)
    }

    /// Create a brace expansion word
    pub fn brace_expansion(expansion: BraceExpansion) -> Self {
        Word::BraceExpansion(expansion, None)
    }

    /// Create a command substitution word
    pub fn command_substitution(cmd: Box<crate::ast::Command>) -> Self {
        Word::CommandSubstitution(cmd, None)
    }

    /// Create a string interpolation word
    pub fn string_interpolation(interp: StringInterpolation) -> Self {
        Word::StringInterpolation(interp, None)
    }

    /// Get a string representation of the word, suitable for display
    pub fn to_string(&self) -> String {
        match self {
            Word::Literal(s, _) => s.to_string(),
            Word::Variable(var, _, _) => format!("${}", var),
            Word::ParameterExpansion(pe, _) => match &pe.operator {
                ParameterExpansionOperator::ZshFlags(flags, pat) => {
                    format!("${{{}}}{}{}", pe.variable, flags, pat.as_deref().unwrap_or(""))
                }
                ParameterExpansionOperator::None => format!("${{{}}}", pe.variable),
                ParameterExpansionOperator::UppercaseAll => format!("${{{}}}", pe.variable),
                ParameterExpansionOperator::LowercaseAll => format!("${{{}}}", pe.variable),
                ParameterExpansionOperator::UppercaseFirst => format!("${{{}}}", pe.variable),
                ParameterExpansionOperator::LowercaseFirst => format!("${{{}}}", pe.variable),
                ParameterExpansionOperator::RemoveLongestPrefix(pattern) => {
                    format!("${{{}}}##{}", pe.variable, pattern)
                }
                ParameterExpansionOperator::RemoveShortestPrefix(pattern) => {
                    format!("${{{}}}#{}", pe.variable, pattern)
                }
                ParameterExpansionOperator::RemoveLongestSuffix(pattern) => {
                    format!("${{{}}}%%{}", pe.variable, pattern)
                }
                ParameterExpansionOperator::RemoveShortestSuffix(pattern) => {
                    format!("${{{}}}%{}", pe.variable, pattern)
                }
                ParameterExpansionOperator::SubstituteFirst(pattern, replacement) => {
                    format!("${{{}}}/{}/{}", pe.variable, pattern, replacement)
                }
                ParameterExpansionOperator::SubstituteAll(pattern, replacement) => {
                    format!("${{{}}}//{}/{}", pe.variable, pattern, replacement)
                }
                ParameterExpansionOperator::DefaultValue(default) => {
                    format!("${{{}}}-{}", pe.variable, default)
                }
                ParameterExpansionOperator::DefaultValueNonEmpty(default) => {
                    format!("${{{}}}:-{}", pe.variable, default)
                }
                ParameterExpansionOperator::AssignDefault(default) => {
                    format!("${{{}}}={}", pe.variable, default)
                }
                ParameterExpansionOperator::AssignDefaultNonEmpty(default) => {
                    format!("${{{}}}:={}", pe.variable, default)
                }
                ParameterExpansionOperator::ErrorIfUnset(error) => {
                    format!("${{{}}}:?{}", pe.variable, error)
                }
                ParameterExpansionOperator::UseAlternative(word, need_nonempty) => format!(
                    "${{{}}}{}{}",
                    pe.variable,
                    if *need_nonempty { ":+" } else { "+" },
                    word
                ),
                ParameterExpansionOperator::BadSubstitution => format!("${{{}}}", pe.variable),
                ParameterExpansionOperator::Basename => format!("${{{}}}##*/", pe.variable),
                ParameterExpansionOperator::Dirname => format!("${{{}}}%/*", pe.variable),
                ParameterExpansionOperator::ArraySlice(offset, length) => {
                    if offset == "@" || offset == "*" {
                        format!("${{{}[{}]}}", pe.variable, offset)
                    } else if let Some(length_str) = length {
                        format!("${{{}[@]:{}:{}}}", pe.variable, offset, length_str)
                    } else {
                        format!("${{{}[@]:{}}}", pe.variable, offset)
                    }
                }
                ParameterExpansionOperator::ZshFlags(flags, sep) => match sep {
                    Some(s) => format!("${{({}:{}:)}}{}", flags, s, pe.variable),
                    None => format!("${{({})}}{}", flags, pe.variable),
                },
            },
            Word::Array(name, elements, _) => format!("{}=({})", name, word_list_text(elements)),
            Word::MapAccess(map_name, key, _) => format!("{}[{}]", map_name, key),
            Word::MapKeys(map_name, _) => format!("!{}[@]", map_name),
            Word::MapLength(map_name, _) => format!("#{}[@]", map_name),
            Word::ArraySlice(array_name, offset, length, _) => {
                // A face-carrying name (`a[*]`) must not get a second subscript.
                let face = if array_name.ends_with("[@]") || array_name.ends_with("[*]") {
                    ""
                } else {
                    "[@]"
                };
                if let Some(length_str) = length {
                    format!("${{{array_name}}}{face}:{offset}:{length_str}")
                } else {
                    format!("${{{array_name}}}{face}:{offset}")
                }
            }
            Word::Arithmetic(expr, _) => expr.expression.to_string(),
            Word::BraceExpansion(expansion, _) => {
                let mut result = String::new();
                if let Some(ref prefix) = expansion.prefix {
                    result.push_str(prefix);
                }
                for (i, item) in expansion.items.iter().enumerate() {
                    if i > 0 {
                        result.push(',');
                    }
                    match item {
                        BraceItem::Literal(s) => result.push_str(s),
                        BraceItem::Range(range) => {
                            result.push_str(&range.start);
                            result.push_str("..");
                            result.push_str(&range.end);
                            if let Some(ref step) = range.step {
                                result.push_str("..");
                                result.push_str(step);
                            }
                        }
                        BraceItem::Sequence(seq) => {
                            result.push_str(&seq.join(","));
                        }
                        BraceItem::Nested(nested) => {
                            result.push('{');
                            result.push_str(&format_brace_items(&nested.items));
                            result.push('}');
                        }
                        BraceItem::Compound(items) => {
                            result.push_str(&format_brace_items(items));
                        }
                    }
                }
                if let Some(ref suffix) = expansion.suffix {
                    result.push_str(suffix);
                }
                format!("{{{}}}", result)
            }
            Word::CommandSubstitution(_, _) => "$(...)".to_string(),
            Word::StringInterpolation(interp, _) => {
                let mut result = String::new();
                for part in &interp.parts {
                    match part {
                        StringPart::Literal(s) => result.push_str(s),
                        StringPart::Variable(var) => result.push_str(&format!("${}", var)),
                        StringPart::ParameterExpansion(pe) => match &pe.operator {
                            ParameterExpansionOperator::ZshFlags(flags, pat) => {
                                result.push_str(&format!("${{{}}}{}{}", pe.variable, flags, pat.as_deref().unwrap_or("")))
                            }
                            ParameterExpansionOperator::None => {
                                result.push_str(&format!("${{{}}}", pe.variable))
                            }
                            ParameterExpansionOperator::UppercaseAll => {
                                result.push_str(&format!("${{{}}}", pe.variable))
                            }
                            ParameterExpansionOperator::LowercaseAll => {
                                result.push_str(&format!("${{{}}}", pe.variable))
                            }
                            ParameterExpansionOperator::UppercaseFirst => {
                                result.push_str(&format!("${{{}}}", pe.variable))
                            }
                            ParameterExpansionOperator::LowercaseFirst => {
                                result.push_str(&format!("${{{}}}", pe.variable))
                            }
                            ParameterExpansionOperator::RemoveLongestPrefix(pattern) => {
                                result.push_str(&format!("${{{}}}##{}", pe.variable, pattern))
                            }
                            ParameterExpansionOperator::RemoveShortestPrefix(pattern) => {
                                result.push_str(&format!("${{{}}}#{}", pe.variable, pattern))
                            }
                            ParameterExpansionOperator::RemoveLongestSuffix(pattern) => {
                                result.push_str(&format!("${{{}}}%%{}", pe.variable, pattern))
                            }
                            ParameterExpansionOperator::RemoveShortestSuffix(pattern) => {
                                result.push_str(&format!("${{{}}}%{}", pe.variable, pattern))
                            }
                            ParameterExpansionOperator::SubstituteFirst(pattern, replacement) => {
                                result.push_str(&format!(
                                    "${{{}}}/{}/{}",
                                    pe.variable, pattern, replacement
                                ))
                            }
                            ParameterExpansionOperator::SubstituteAll(pattern, replacement) => {
                                result.push_str(&format!(
                                    "${{{}}}//{}/{}",
                                    pe.variable, pattern, replacement
                                ))
                            }
                            ParameterExpansionOperator::DefaultValue(default) => {
                                result.push_str(&format!("${{{}}}-{}", pe.variable, default))
                            }
                            ParameterExpansionOperator::DefaultValueNonEmpty(default) => {
                                result.push_str(&format!("${{{}}}:-{}", pe.variable, default))
                            }
                            ParameterExpansionOperator::AssignDefault(default) => {
                                result.push_str(&format!("${{{}}}={}", pe.variable, default))
                            }
                            ParameterExpansionOperator::AssignDefaultNonEmpty(default) => {
                                result.push_str(&format!("${{{}}}:={}", pe.variable, default))
                            }
                            ParameterExpansionOperator::ErrorIfUnset(error) => {
                                result.push_str(&format!("${{{}}}:?{}", pe.variable, error))
                            }
                            ParameterExpansionOperator::UseAlternative(word, need_nonempty) => {
                                result.push_str(&format!(
                                    "${{{}}}{}{}",
                                    pe.variable,
                                    if *need_nonempty { ":+" } else { "+" },
                                    word
                                ))
                            }
                            ParameterExpansionOperator::BadSubstitution => {
                                result.push_str(&format!("${{{}}}", pe.variable))
                            }
                            ParameterExpansionOperator::Basename => {
                                result.push_str(&format!("${{{}}}##*/", pe.variable))
                            }
                            ParameterExpansionOperator::Dirname => {
                                result.push_str(&format!("${{{}}}%/*", pe.variable))
                            }
                            ParameterExpansionOperator::ArraySlice(offset, length) => {
                                if offset == "@" || offset == "*" {
                                    result.push_str(&format!("${{{}[{}]}}", pe.variable, offset))
                                } else if let Some(length_str) = length {
                                    result.push_str(&format!(
                                        "${{{}[@]:{}:{}}}",
                                        pe.variable, offset, length_str
                                    ))
                                } else {
                                    result.push_str(&format!("${{{}[@]:{}}}", pe.variable, offset))
                                }
                            }
                            ParameterExpansionOperator::ZshFlags(flags, sep) => match sep {
                                Some(s) => result.push_str(&format!(
                                    "${{({}:{}:)}}{}",
                                    flags, s, pe.variable
                                )),
                                None => result.push_str(&format!("${{({})}}{}", flags, pe.variable)),
                            },
                        },
                        StringPart::MapAccess(map_name, key) => {
                            result.push_str(&format!("${{{}}}[{}]", map_name, key))
                        }
                        StringPart::MapKeys(map_name) => {
                            result.push_str(&format!("${{!{}}}[@]", map_name))
                        }
                        StringPart::MapLength(map_name) => {
                            result.push_str(&format!("${{#{}}}[@]", map_name))
                        }
                        StringPart::ArraySlice(array_name, offset, length) => {
                            // A name that already carries the FACE (the star
                            // slice parses as `a[*]` so the renderer can join
                            // on IFS[0]) must not be subscripted again —
                            // `${a[*][*]:1:2}`.  A bare name keeps `[@]`,
                            // which is what it has always meant.
                            let face = if array_name.ends_with("[@]")
                                || array_name.ends_with("[*]")
                            {
                                array_name.clone()
                            } else {
                                format!("{array_name}[@]")
                            };
                            if let Some(length_str) = length {
                                result.push_str(&format!(
                                    "${{{face}:{offset}:{length_str}}}"
                                ));
                            } else {
                                result.push_str(&format!("${{{face}:{offset}}}"));
                            }
                        }
                        StringPart::Arithmetic(expr) => result.push_str(&expr.expression),
                        StringPart::CommandSubstitution(_) => result.push_str("$(...)"),
                    }
                }
                format!("\"{}\"", result)
            }
        }
    }

    /// Get the raw string value if this is a literal, or convert to string otherwise
    pub fn as_str(&self) -> &str {
        match self {
            Word::Literal(s, _) => s,
            _ => "",
        }
    }

    /// Get the literal value if this word is a literal, None otherwise
    pub fn as_literal(&self) -> Option<&str> {
        match self {
            Word::Literal(s, _) => Some(s),
            _ => None,
        }
    }
}

impl std::ops::Deref for Word {
    type Target = str;

    fn deref(&self) -> &Self::Target {
        match self {
            Word::Literal(s, _) => s,
            _ => "",
        }
    }
}

impl PartialEq<str> for Word {
    fn eq(&self, other: &str) -> bool {
        match self {
            Word::Literal(s, _) => s == other,
            Word::Variable(var, _, _) => var == other,
            Word::ParameterExpansion(pe, _) => pe.variable == other,
            Word::MapKeys(map_name, _) => map_name == other,
            Word::MapLength(map_name, _) => map_name == other,
            Word::Arithmetic(expr, _) => expr.expression == other,
            _ => false,
        }
    }
}

impl PartialEq<&str> for Word {
    fn eq(&self, other: &&str) -> bool {
        self == *other
    }
}

impl PartialEq<String> for Word {
    fn eq(&self, other: &String) -> bool {
        self == other.as_str()
    }
}
